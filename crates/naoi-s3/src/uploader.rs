use std::io::{self, Cursor, Read};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::blocking::{Body, Client};
use rusty_s3::S3Action;
use serde::{Deserialize, Serialize};

use crate::compress::{mime_for_extension, process_image};
use crate::config::{S3Settings, normalize_extension, sha256_hex, validate_object_key};
use crate::credentials::CredentialStore;

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const DEFAULT_PRESIGN_TTL: Duration = Duration::from_secs(300);
const PROGRESS_CHUNK_BYTES: usize = 16 * 1024;

/// Lifecycle state of an S3 image upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UploadState {
    Queued,
    Uploading { percent: u8 },
    Uploaded { url: String },
    Failed { error: String },
}

/// Prepared image payload and metadata ready for upload or offline caching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedUpload {
    pub bytes: Vec<u8>,
    pub object_key: String,
    pub content_type: String,
    pub sha256_hex: String,
    pub extension: String,
    pub width: u32,
    pub height: u32,
}

/// Successful S3 upload result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadOutcome {
    pub url: String,
    pub object_key: String,
    pub sha256_hex: String,
    pub deduplicated: bool,
    pub size_bytes: usize,
}

/// S3-compatible object uploader with `HEAD` deduplication and `PUT` progress callbacks.
#[derive(Clone)]
pub struct S3Uploader {
    settings: S3Settings,
    credentials: Arc<dyn CredentialStore>,
    client: Client,
    presign_ttl: Duration,
}

impl std::fmt::Debug for S3Uploader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("S3Uploader")
            .field("settings", &self.settings)
            .field("credential_backend", &self.credentials.backend_name())
            .field("presign_ttl", &self.presign_ttl)
            .finish()
    }
}

impl S3Uploader {
    /// Creates a new `S3Uploader` with default HTTP timeouts.
    pub fn new(settings: S3Settings, credentials: Arc<dyn CredentialStore>) -> Result<Self> {
        Self::with_timeouts(
            settings,
            credentials,
            DEFAULT_CONNECT_TIMEOUT,
            DEFAULT_REQUEST_TIMEOUT,
        )
    }

    /// Creates a new `S3Uploader` with explicit HTTP connect and request timeouts.
    pub fn with_timeouts(
        settings: S3Settings,
        credentials: Arc<dyn CredentialStore>,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self> {
        let mut builder = Client::builder()
            .connect_timeout(connect_timeout)
            .timeout(request_timeout);

        if is_loopback_endpoint(&settings.endpoint) {
            builder = builder.no_proxy();
        }

        let client = builder
            .build()
            .context("failed to build S3 HTTP client")?;

        Ok(Self {
            settings,
            credentials,
            client,
            presign_ttl: DEFAULT_PRESIGN_TTL,
        })
    }

    /// Sets the presigned URL validity duration.
    pub fn with_presign_ttl(mut self, ttl: Duration) -> Self {
        self.presign_ttl = ttl;
        self
    }

    /// Returns the non-secret S3 settings.
    pub fn settings(&self) -> &S3Settings {
        &self.settings
    }

    /// Returns the credential store used to sign requests.
    pub fn credential_store(&self) -> &Arc<dyn CredentialStore> {
        &self.credentials
    }

    /// Processes `raw_bytes` (resize and optional WebP conversion) and formats the S3 object key.
    pub fn prepare_image(&self, raw_bytes: &[u8], original_ext: &str) -> Result<PreparedUpload> {
        let processed = process_image(
            raw_bytes,
            original_ext,
            &self.settings.image_process_options(),
        )?;
        let hash = sha256_hex(&processed.bytes);
        let object_key = self
            .settings
            .format_object_key(&processed.bytes, &processed.extension)?;

        Ok(PreparedUpload {
            bytes: processed.bytes,
            object_key,
            content_type: processed.content_type,
            sha256_hex: hash,
            extension: processed.extension,
            width: processed.width,
            height: processed.height,
        })
    }

    /// Processes and uploads an image to S3, deduplicating via `HEAD` before `PUT`.
    pub fn upload_image<F>(
        &self,
        raw_bytes: &[u8],
        original_ext: &str,
        mut on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let prepared = match self.prepare_image(raw_bytes, original_ext) {
            Ok(p) => p,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };
        self.upload_prepared(&prepared, on_state)
    }

    /// Uploads a previously prepared payload, deduplicating via `HEAD` before `PUT`.
    pub fn upload_prepared<F>(
        &self,
        prepared: &PreparedUpload,
        on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        self.upload_object_inner(
            &prepared.object_key,
            &prepared.bytes,
            &prepared.content_type,
            &prepared.sha256_hex,
            on_state,
        )
    }

    /// Uploads raw bytes directly to `object_key`, deduplicating via `HEAD` before `PUT`.
    pub fn upload_object<F>(
        &self,
        object_key: &str,
        bytes: &[u8],
        content_type: &str,
        mut on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let hash = sha256_hex(bytes);
        let ct = if content_type.trim().is_empty() {
            let ext = object_key
                .rsplit('.')
                .next()
                .map(normalize_extension)
                .unwrap_or_default();
            mime_for_extension(&ext)
        } else {
            content_type
        };
        if let Err(err) = validate_object_key(object_key) {
            on_state(UploadState::Failed {
                error: err.to_string(),
            });
            return Err(err);
        }
        self.upload_object_inner(object_key, bytes, ct, &hash, on_state)
    }

    pub(crate) fn upload_object_with_hash<F>(
        &self,
        object_key: &str,
        bytes: &[u8],
        content_type: &str,
        sha256_hex: &str,
        on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        self.upload_object_inner(object_key, bytes, content_type, sha256_hex, on_state)
    }

    fn upload_object_inner<F>(
        &self,
        object_key: &str,
        bytes: &[u8],
        content_type: &str,
        sha256_hex: &str,
        mut on_state: F,
    ) -> Result<UploadOutcome>
    where
        F: FnMut(UploadState),
    {
        let clean_key = match validate_object_key(object_key) {
            Ok(k) => k,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        let bucket = match self.settings.bucket() {
            Ok(b) => b,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        let public_url = match self.settings.public_url(&clean_key) {
            Ok(u) => u,
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        let s3_creds = match self.credentials.load() {
            Ok(Some(c)) if !c.is_empty() => c.to_rusty_s3(),
            Ok(_) => {
                let err = anyhow::anyhow!("S3 credentials are not configured in keyring");
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
            Err(err) => {
                on_state(UploadState::Failed {
                    error: err.to_string(),
                });
                return Err(err);
            }
        };

        on_state(UploadState::Queued);

        // Deduplication check via signed HEAD request.
        let head_action = bucket.head_object(Some(&s3_creds), &clean_key);
        let head_url = head_action.sign(self.presign_ttl);
        let head_resp = match self.client.head(head_url).send() {
            Ok(resp) => resp,
            Err(err) => {
                let msg = format!("S3 HEAD request failed: {err}");
                on_state(UploadState::Failed { error: msg.clone() });
                bail!("{msg}");
            }
        };

        let head_status = head_resp.status();
        if head_status.is_success() {
            on_state(UploadState::Uploaded {
                url: public_url.clone(),
            });
            return Ok(UploadOutcome {
                url: public_url,
                object_key: clean_key,
                sha256_hex: sha256_hex.to_string(),
                deduplicated: true,
                size_bytes: bytes.len(),
            });
        }

        if head_status != StatusCode::NOT_FOUND && head_status != StatusCode::FORBIDDEN {
            let msg = format!("S3 HEAD returned unexpected status: {head_status}");
            on_state(UploadState::Failed { error: msg.clone() });
            bail!("{msg}");
        }

        // Signed PUT with streaming upload progress.
        on_state(UploadState::Uploading { percent: 0 });

        let mut put_action = bucket.put_object(Some(&s3_creds), &clean_key);
        put_action.headers_mut().insert("content-type", content_type);
        let put_url = put_action.sign(self.presign_ttl);

        let size_bytes = bytes.len();
        let owned_bytes = bytes.to_vec();
        let (tx, rx) = mpsc::channel::<StreamMsg>();

        let put_result = std::thread::scope(|scope| {
            let client = &self.client;
            let sender_tx = tx.clone();
            let handle = scope.spawn(move || {
                let reader = ProgressReader::new(owned_bytes, tx);
                let mut req = client
                    .put(put_url)
                    .header(reqwest::header::CONTENT_TYPE, content_type);
                if size_bytes == 0 {
                    req = req.header(reqwest::header::CONTENT_LENGTH, 0);
                } else {
                    req = req.body(Body::sized(reader, size_bytes as u64));
                }
                let res = req.send();
                let _ = sender_tx.send(StreamMsg::Done(res));
            });

            let mut final_resp = None;
            while let Ok(msg) = rx.recv() {
                match msg {
                    StreamMsg::Progress(percent) => {
                        on_state(UploadState::Uploading { percent });
                    }
                    StreamMsg::Done(res) => {
                        final_resp = Some(res);
                        break;
                    }
                }
            }

            let _ = handle.join();
            final_resp
        });

        let put_resp = match put_result {
            Some(Ok(resp)) => resp,
            Some(Err(err)) => {
                let msg = format!("S3 PUT request failed: {err}");
                on_state(UploadState::Failed { error: msg.clone() });
                bail!("{msg}");
            }
            None => {
                let msg = "S3 PUT worker exited without a response".to_string();
                on_state(UploadState::Failed { error: msg.clone() });
                bail!("{msg}");
            }
        };

        let put_status = put_resp.status();
        if !put_status.is_success() {
            let body_snippet = put_resp.text().unwrap_or_default();
            let snippet_trimmed = body_snippet.trim();
            let msg = if snippet_trimmed.is_empty() {
                format!("S3 PUT returned HTTP {put_status}")
            } else {
                let truncated: String = snippet_trimmed.chars().take(200).collect();
                format!("S3 PUT returned HTTP {put_status}: {truncated}")
            };
            on_state(UploadState::Failed { error: msg.clone() });
            bail!("{msg}");
        }

        on_state(UploadState::Uploading { percent: 100 });
        on_state(UploadState::Uploaded {
            url: public_url.clone(),
        });

        Ok(UploadOutcome {
            url: public_url,
            object_key: clean_key,
            sha256_hex: sha256_hex.to_string(),
            deduplicated: false,
            size_bytes,
        })
    }
}

enum StreamMsg {
    Progress(u8),
    Done(reqwest::Result<reqwest::blocking::Response>),
}

struct ProgressReader {
    cursor: Cursor<Vec<u8>>,
    total: u64,
    sent: u64,
    last_percent: u8,
    tx: mpsc::Sender<StreamMsg>,
}

impl ProgressReader {
    fn new(bytes: Vec<u8>, tx: mpsc::Sender<StreamMsg>) -> Self {
        let total = bytes.len() as u64;
        Self {
            cursor: Cursor::new(bytes),
            total,
            sent: 0,
            last_percent: 0,
            tx,
        }
    }
}

impl Read for ProgressReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let max_len = buf.len().min(PROGRESS_CHUNK_BYTES);
        let n = self.cursor.read(&mut buf[..max_len])?;
        if n > 0 && self.total > 0 {
            self.sent = self.sent.saturating_add(n as u64);
            let pct = ((self.sent.saturating_mul(100)) / self.total).min(99) as u8;
            if pct > self.last_percent {
                self.last_percent = pct;
                let _ = self.tx.send(StreamMsg::Progress(pct));
            }
        }
        Ok(n)
    }
}

fn is_loopback_endpoint(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint.trim()) else {
        return false;
    };
    matches!(
        url.host_str(),
        Some("127.0.0.1" | "::1" | "[::1]" | "localhost")
    )
}
