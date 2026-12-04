use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::config::{normalize_extension, sha256_hex, validate_object_key};
use crate::local::atomic_write;
use crate::uploader::{PreparedUpload, S3Uploader, UploadOutcome, UploadState};

const QUEUE_FILE_NAME: &str = "queue.json";
const BLOBS_DIR_NAME: &str = "blobs";

static ID_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Exponential backoff settings for the offline upload queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffConfig {
    pub initial_delay: Duration,
    pub max_delay: Duration,
}

impl Default for BackoffConfig {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(300),
        }
    }
}

impl BackoffConfig {
    /// Calculates the retry delay for a given failure `attempt` count (1-based).
    pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
        if attempt == 0 {
            return Duration::ZERO;
        }
        let shift = (attempt - 1).min(16);
        let factor = 1u32.checked_shl(shift).unwrap_or(u32::MAX);
        self.initial_delay.saturating_mul(factor).min(self.max_delay)
    }
}

/// Persistent offline queue record stored on disk under `<data_dir>/naoi/upload_queue/`.
///
/// Secrets are never stored here; retries pull credentials from `CredentialStore` dynamically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingUpload {
    pub id: String,
    pub article_path: PathBuf,
    pub placeholder_token: String,
    pub object_key: String,
    pub cached_file_path: PathBuf,
    pub content_type: String,
    pub sha256_hex: String,
    pub attempts: u32,
    pub last_error: Option<String>,
    pub created_epoch_millis: i64,
    pub next_retry_epoch_millis: i64,
}

/// Outcome of `upload_or_enqueue`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadOrQueued {
    Uploaded(UploadOutcome),
    Queued {
        item: PendingUpload,
        error: String,
    },
}

/// Result for a single item processed during `retry_all_pending` or `retry_due_pending`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetryItemReport {
    pub id: String,
    pub article_path: PathBuf,
    pub placeholder_token: String,
    pub result: std::result::Result<UploadOutcome, String>,
}

/// Events emitted by the background retry worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueWorkerEvent {
    ItemState {
        id: String,
        article_path: PathBuf,
        placeholder_token: String,
        state: UploadState,
    },
    ItemUploaded {
        item: PendingUpload,
        outcome: UploadOutcome,
    },
    ItemRetryFailed {
        item: PendingUpload,
        error: String,
    },
}

/// Persistent disk-backed offline upload queue.
#[derive(Debug)]
pub struct UploadQueue {
    queue_dir: PathBuf,
    blobs_dir: PathBuf,
    manifest_path: PathBuf,
    lock: Mutex<()>,
    backoff: BackoffConfig,
}

impl UploadQueue {
    /// Opens or creates the upload queue in `<system_data_dir>/naoi/upload_queue/`.
    pub fn new() -> Result<Self> {
        let data_dir = dirs::data_dir()
            .ok_or_else(|| anyhow::anyhow!("unable to resolve system data directory"))?;
        Self::with_data_dir(data_dir)
    }

    /// Opens or creates the upload queue in `<data_dir>/naoi/upload_queue/`.
    pub fn with_data_dir(data_dir: impl AsRef<Path>) -> Result<Self> {
        let queue_dir = data_dir.as_ref().join("naoi").join("upload_queue");
        Self::in_queue_dir(queue_dir)
    }

    /// Opens or creates the upload queue directly in `queue_dir`.
    pub fn in_queue_dir(queue_dir: impl AsRef<Path>) -> Result<Self> {
        let queue_dir = queue_dir.as_ref().to_path_buf();
        let blobs_dir = queue_dir.join(BLOBS_DIR_NAME);
        let manifest_path = queue_dir.join(QUEUE_FILE_NAME);
        fs::create_dir_all(&blobs_dir).with_context(|| {
            format!(
                "failed to create upload queue directory: {}",
                blobs_dir.display()
            )
        })?;
        Ok(Self {
            queue_dir,
            blobs_dir,
            manifest_path,
            lock: Mutex::new(()),
            backoff: BackoffConfig::default(),
        })
    }

    /// Overrides the exponential backoff configuration.
    pub fn with_backoff(mut self, backoff: BackoffConfig) -> Self {
        self.backoff = backoff;
        self
    }

    /// Returns the path of the upload queue directory.
    pub fn queue_dir(&self) -> &Path {
        &self.queue_dir
    }

    /// Returns the configured backoff parameters.
    pub fn backoff(&self) -> BackoffConfig {
        self.backoff
    }

    /// Lists all pending uploads currently persisted on disk.
    pub fn list_pending(&self) -> Result<Vec<PendingUpload>> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("upload queue lock poisoned"))?;
        self.read_manifest_locked()
    }

    /// Returns the count of pending uploads on disk.
    pub fn pending_count(&self) -> Result<usize> {
        Ok(self.list_pending()?.len())
    }

    /// Returns a single pending upload by ID if it exists.
    pub fn get_item(&self, id: &str) -> Result<Option<PendingUpload>> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("upload queue lock poisoned"))?;
        let items = self.read_manifest_locked()?;
        Ok(items.into_iter().find(|item| item.id == id))
    }

    /// Persists a failed upload to the queue directory on disk.
    pub fn enqueue(
        &self,
        article_path: impl AsRef<Path>,
        placeholder_token: impl Into<String>,
        object_key: impl Into<String>,
        bytes: &[u8],
        content_type: impl Into<String>,
        last_error: Option<String>,
    ) -> Result<PendingUpload> {
        let clean_key = validate_object_key(&object_key.into())?;
        let hash = sha256_hex(bytes);
        let ext = clean_key
            .rsplit('.')
            .next()
            .map(normalize_extension)
            .unwrap_or_else(|| "bin".to_string());
        self.enqueue_internal(
            article_path.as_ref(),
            placeholder_token.into(),
            clean_key,
            bytes,
            content_type.into(),
            hash,
            ext,
            last_error,
        )
    }

    /// Attempts to upload an image immediately; persists it to disk in the offline queue
    /// if the upload fails due to network, timeout, or server errors.
    pub fn upload_or_enqueue<F>(
        &self,
        uploader: &S3Uploader,
        article_path: impl AsRef<Path>,
        placeholder_token: impl Into<String>,
        raw_bytes: &[u8],
        original_ext: &str,
        mut on_state: F,
    ) -> Result<UploadOrQueued>
    where
        F: FnMut(UploadState),
    {
        let token = placeholder_token.into();
        let prepared = match uploader.prepare_image(raw_bytes, original_ext) {
            Ok(p) => p,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        match uploader.upload_prepared(&prepared, &mut on_state) {
            Ok(outcome) => Ok(UploadOrQueued::Uploaded(outcome)),
            Err(err) => {
                let error_msg = err.to_string();
                let item = self.enqueue_prepared(
                    article_path.as_ref(),
                    token,
                    &prepared,
                    Some(error_msg.clone()),
                )?;
                Ok(UploadOrQueued::Queued {
                    item,
                    error: error_msg,
                })
            }
        }
    }

    /// Persists an already-prepared upload payload into the offline queue.
    pub fn enqueue_prepared(
        &self,
        article_path: impl AsRef<Path>,
        placeholder_token: impl Into<String>,
        prepared: &PreparedUpload,
        last_error: Option<String>,
    ) -> Result<PendingUpload> {
        self.enqueue_internal(
            article_path.as_ref(),
            placeholder_token.into(),
            prepared.object_key.clone(),
            &prepared.bytes,
            prepared.content_type.clone(),
            prepared.sha256_hex.clone(),
            prepared.extension.clone(),
            last_error,
        )
    }

    /// Retries a single pending item by `id`.
    ///
    /// On success, removes the item and its cached blob file from disk.
    /// On failure, increments `attempts`, records `last_error`, and schedules exponential backoff.
    pub fn retry_item<F>(
        &self,
        id: &str,
        uploader: &S3Uploader,
        mut on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let item = self
            .get_item(id)?
            .ok_or_else(|| anyhow::anyhow!("pending upload not found: {id}"))?;

        let bytes = match fs::read(&item.cached_file_path) {
            Ok(data) => data,
            Err(err) => {
                let msg = format!(
                    "failed to read cached upload file {}: {err}",
                    item.cached_file_path.display()
                );
                on_state(UploadState::Failed { error: msg.clone() });
                self.record_retry_failure(id, &msg)?;
                bail!("{msg}");
            }
        };

        let hash = if item.sha256_hex.is_empty() {
            sha256_hex(&bytes)
        } else {
            item.sha256_hex.clone()
        };

        match uploader.upload_object_with_hash(
            &item.object_key,
            &bytes,
            &item.content_type,
            &hash,
            on_state,
        ) {
            Ok(outcome) => {
                let _ = self.remove_item(id)?;
                Ok(outcome)
            }
            Err(err) => {
                self.record_retry_failure(id, &err.to_string())?;
                Err(err)
            }
        }
    }

    /// Retries every pending upload in the queue immediately.
    pub fn retry_all_pending<F>(
        &self,
        uploader: &S3Uploader,
        mut on_progress: F,
    ) -> Result<Vec<RetryItemReport>>
    where
        F: FnMut(&PendingUpload, UploadState),
    {
        let pending = self.list_pending()?;
        self.retry_slice(&pending, uploader, &mut on_progress)
    }

    /// Retries pending uploads whose backoff timestamp has elapsed.
    pub fn retry_due_pending<F>(
        &self,
        uploader: &S3Uploader,
        mut on_progress: F,
    ) -> Result<Vec<RetryItemReport>>
    where
        F: FnMut(&PendingUpload, UploadState),
    {
        let now = now_epoch_millis();
        let pending: Vec<PendingUpload> = self
            .list_pending()?
            .into_iter()
            .filter(|item| item.next_retry_epoch_millis <= now)
            .collect();
        self.retry_slice(&pending, uploader, &mut on_progress)
    }

    /// Removes a pending item from the queue manifest and deletes its cached blob file.
    pub fn remove_item(&self, id: &str) -> Result<bool> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("upload queue lock poisoned"))?;
        let mut items = self.read_manifest_locked()?;
        let mut removed_path = None;
        let orig_len = items.len();
        items.retain(|item| {
            if item.id == id {
                removed_path = Some(item.cached_file_path.clone());
                false
            } else {
                true
            }
        });
        if items.len() == orig_len {
            return Ok(false);
        }
        self.write_manifest_locked(&items)?;
        if let Some(blob_path) = removed_path
            && let Err(err) = fs::remove_file(&blob_path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            return Err(err).with_context(|| {
                format!("failed to remove cached upload file {}", blob_path.display())
            });
        }
        Ok(true)
    }

    /// Removes all pending items and cached blob files from the queue.
    pub fn clear(&self) -> Result<()> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("upload queue lock poisoned"))?;
        let items = self.read_manifest_locked()?;
        for item in items {
            let _ = fs::remove_file(&item.cached_file_path);
        }
        self.write_manifest_locked(&[])?;
        Ok(())
    }

    fn retry_slice<F>(
        &self,
        items: &[PendingUpload],
        uploader: &S3Uploader,
        on_progress: &mut F,
    ) -> Result<Vec<RetryItemReport>>
    where
        F: FnMut(&PendingUpload, UploadState),
    {
        let mut reports = Vec::with_capacity(items.len());
        for item in items {
            let res = self.retry_item(&item.id, uploader, |state| on_progress(item, state));
            reports.push(RetryItemReport {
                id: item.id.clone(),
                article_path: item.article_path.clone(),
                placeholder_token: item.placeholder_token.clone(),
                result: res.map_err(|err| err.to_string()),
            });
        }
        Ok(reports)
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_internal(
        &self,
        article_path: &Path,
        placeholder_token: String,
        object_key: String,
        bytes: &[u8],
        content_type: String,
        sha256_hex: String,
        ext: String,
        last_error: Option<String>,
    ) -> Result<PendingUpload> {
        let now = now_epoch_millis();
        let seq = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
        let short_hash: String = sha256_hex.chars().take(8).collect();
        let id = format!("{now}-{seq}-{short_hash}");
        let clean_ext = normalize_extension(&ext);
        let blob_path = self.blobs_dir.join(format!("{id}.{clean_ext}"));

        let _guard = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("upload queue lock poisoned"))?;

        atomic_write(&blob_path, bytes)?;

        let initial_backoff_ms = self
            .backoff
            .delay_for_attempt(1)
            .as_millis()
            .min(i64::MAX as u128) as i64;

        let item = PendingUpload {
            id,
            article_path: article_path.to_path_buf(),
            placeholder_token,
            object_key,
            cached_file_path: blob_path,
            content_type,
            sha256_hex,
            attempts: 1,
            last_error,
            created_epoch_millis: now,
            next_retry_epoch_millis: now.saturating_add(initial_backoff_ms),
        };

        let mut items = self.read_manifest_locked()?;
        items.push(item.clone());
        self.write_manifest_locked(&items)?;
        Ok(item)
    }

    fn record_retry_failure(&self, id: &str, error_msg: &str) -> Result<()> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| anyhow::anyhow!("upload queue lock poisoned"))?;
        let mut items = self.read_manifest_locked()?;
        let now = now_epoch_millis();
        let mut changed = false;
        for item in &mut items {
            if item.id == id {
                item.attempts = item.attempts.saturating_add(1);
                item.last_error = Some(error_msg.to_string());
                let delay_ms = self
                    .backoff
                    .delay_for_attempt(item.attempts)
                    .as_millis()
                    .min(i64::MAX as u128) as i64;
                item.next_retry_epoch_millis = now.saturating_add(delay_ms);
                changed = true;
                break;
            }
        }
        if changed {
            self.write_manifest_locked(&items)?;
        }
        Ok(())
    }

    fn read_manifest_locked(&self) -> Result<Vec<PendingUpload>> {
        if !self.manifest_path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read(&self.manifest_path).with_context(|| {
            format!(
                "failed to read upload queue manifest: {}",
                self.manifest_path.display()
            )
        })?;
        if raw.is_empty() {
            return Ok(Vec::new());
        }
        let items: Vec<PendingUpload> = serde_json::from_slice(&raw).with_context(|| {
            format!(
                "failed to parse upload queue manifest: {}",
                self.manifest_path.display()
            )
        })?;
        Ok(items)
    }

    fn write_manifest_locked(&self, items: &[PendingUpload]) -> Result<()> {
        let json = serde_json::to_vec_pretty(items)
            .context("failed to serialize upload queue manifest")?;
        atomic_write(&self.manifest_path, &json)
    }
}

/// Handle to the background retry worker thread.
///
/// Dropping this handle signals shutdown and joins the worker thread cleanly.
pub struct UploadQueueWorker {
    shutdown: Arc<AtomicBool>,
    signal: Arc<(Mutex<u64>, Condvar)>,
    handle: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for UploadQueueWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadQueueWorker")
            .field("running", &self.handle.is_some())
            .finish()
    }
}

impl UploadQueueWorker {
    /// Spawns a background retry worker that polls due pending uploads with backoff.
    pub fn spawn<F>(
        queue: Arc<UploadQueue>,
        uploader: S3Uploader,
        poll_interval: Duration,
        on_event: F,
    ) -> Self
    where
        F: Fn(QueueWorkerEvent) + Send + Sync + 'static,
    {
        let shutdown = Arc::new(AtomicBool::new(false));
        let signal = Arc::new((Mutex::new(0u64), Condvar::new()));

        let worker_shutdown = Arc::clone(&shutdown);
        let worker_signal = Arc::clone(&signal);
        let effective_interval = if poll_interval.is_zero() {
            Duration::from_millis(50)
        } else {
            poll_interval
        };

        let handle = thread::Builder::new()
            .name("naoi-s3-queue-worker".to_string())
            .spawn(move || {
                let (lock, cvar) = &*worker_signal;
                let mut seen_seq = 0u64;

                while !worker_shutdown.load(Ordering::Acquire) {
                    if let Ok(due) = queue.list_pending() {
                        let now = now_epoch_millis();
                        for item in due {
                            if worker_shutdown.load(Ordering::Acquire) {
                                break;
                            }
                            if item.next_retry_epoch_millis > now {
                                continue;
                            }
                            let item_id = item.id.clone();
                            let article_path = item.article_path.clone();
                            let token = item.placeholder_token.clone();
                            let result = queue.retry_item(&item.id, &uploader, |state| {
                                on_event(QueueWorkerEvent::ItemState {
                                    id: item_id.clone(),
                                    article_path: article_path.clone(),
                                    placeholder_token: token.clone(),
                                    state,
                                });
                            });
                            match result {
                                Ok(outcome) => {
                                    on_event(QueueWorkerEvent::ItemUploaded { item, outcome });
                                }
                                Err(err) => {
                                    let updated = queue
                                        .get_item(&item.id)
                                        .ok()
                                        .flatten()
                                        .unwrap_or(item);
                                    on_event(QueueWorkerEvent::ItemRetryFailed {
                                        item: updated,
                                        error: err.to_string(),
                                    });
                                }
                            }
                        }
                    }

                    if worker_shutdown.load(Ordering::Acquire) {
                        break;
                    }

                    if let Ok(guard) = lock.lock() {
                        if *guard == seen_seq && !worker_shutdown.load(Ordering::Acquire) {
                            let (guard, _) = cvar
                                .wait_timeout(guard, effective_interval)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            seen_seq = *guard;
                        } else {
                            seen_seq = *guard;
                        }
                    }
                }
            })
            .expect("failed to spawn naoi-s3 queue worker thread");

        Self {
            shutdown,
            signal,
            handle: Some(handle),
        }
    }

    /// Wakes the background worker immediately to inspect due items.
    pub fn wake(&self) {
        let (lock, cvar) = &*self.signal;
        if let Ok(mut seq) = lock.lock() {
            *seq = seq.saturating_add(1);
            cvar.notify_all();
        }
    }

    /// Signals the background worker to stop and waits for it to finish.
    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.wake();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for UploadQueueWorker {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

fn now_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}
