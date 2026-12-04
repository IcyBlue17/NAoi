use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use sha2::{Digest, Sha256};

use crate::workspace::{IgnoreMatcher, normalize_rel_path};

pub const DEFAULT_WATCH_DEBOUNCE: Duration = Duration::from_millis(150);

/// Events emitted by [`WorkspaceWatcher`] after debouncing and ignore filtering.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WorkspaceEvent {
    FilesChanged {
        rel_paths: Vec<String>,
    },
    OpenFileModifiedExternally {
        rel_path: String,
        new_disk_content: String,
    },
}

/// Tracks SHA-256 hashes of NAoi-written saves for the currently open file
/// so self-saves do not trigger external modification prompts.
#[derive(Debug, Default)]
pub struct SelfSaveTracker {
    open_rel_path: Option<String>,
    saved_hashes: HashMap<String, [u8; 32]>,
    reported_external_hashes: HashMap<String, [u8; 32]>,
}

impl SelfSaveTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the currently open article relative path and optionally records its current content hash.
    pub fn set_open_file(&mut self, rel_path: Option<&str>, current_content: Option<&str>) {
        self.open_rel_path = rel_path.map(|p| normalize_rel_path(Path::new(p)));
        if let (Some(rel), Some(content)) = (self.open_rel_path.as_ref(), current_content) {
            let hash = sha256_bytes(content.as_bytes());
            self.saved_hashes.insert(rel.clone(), hash);
            self.reported_external_hashes.remove(rel);
        }
    }

    pub fn open_file(&self) -> Option<&str> {
        self.open_rel_path.as_deref()
    }

    /// Records the hash of content NAoi is about to write (or just wrote) to `rel_path`.
    pub fn record_self_save(&mut self, rel_path: &str, content: &str) {
        let norm = normalize_rel_path(Path::new(rel_path));
        let hash = sha256_bytes(content.as_bytes());
        self.saved_hashes.insert(norm.clone(), hash);
        self.reported_external_hashes.remove(&norm);
    }

    /// Returns `true` if `disk_content` matches the last content hash saved/loaded by NAoi.
    pub fn is_self_save_or_unchanged(&self, rel_path: &str, disk_content: &str) -> bool {
        let norm = normalize_rel_path(Path::new(rel_path));
        let hash = sha256_bytes(disk_content.as_bytes());
        self.saved_hashes.get(&norm) == Some(&hash)
    }

    /// Evaluates a disk change for `rel_path`.
    /// Returns `Some(true)` if this is a newly observed external edit to the open file,
    /// `Some(false)` if it matches NAoi's own save (or an already-reported external state),
    /// or `None` if `rel_path` is not the currently open file.
    pub fn classify_open_file_disk_change(
        &mut self,
        rel_path: &str,
        disk_content: &str,
    ) -> Option<bool> {
        let norm = normalize_rel_path(Path::new(rel_path));
        if self.open_rel_path.as_deref() != Some(norm.as_str()) {
            return None;
        }
        let hash = sha256_bytes(disk_content.as_bytes());
        if self.saved_hashes.get(&norm) == Some(&hash) {
            return Some(false);
        }
        if self.reported_external_hashes.get(&norm) == Some(&hash) {
            return Some(false);
        }
        self.reported_external_hashes.insert(norm, hash);
        Some(true)
    }

    pub fn clear_file(&mut self, rel_path: &str) {
        let norm = normalize_rel_path(Path::new(rel_path));
        self.saved_hashes.remove(&norm);
        self.reported_external_hashes.remove(&norm);
    }
}

/// Watches a workspace folder recursively and emits debounced [`WorkspaceEvent`] notifications.
pub struct WorkspaceWatcher {
    watcher: Option<RecommendedWatcher>,
    events_rx: Receiver<WorkspaceEvent>,
    tracker: Arc<Mutex<SelfSaveTracker>>,
    matcher: Arc<Mutex<IgnoreMatcher>>,
    custom_patterns: Arc<Mutex<Vec<String>>>,
    root: PathBuf,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl WorkspaceWatcher {
    /// Starts watching `root` with the default 150ms debounce interval.
    pub fn new(root: impl AsRef<Path>, custom_ignore_patterns: Vec<String>) -> Result<Self> {
        Self::start(root, custom_ignore_patterns, DEFAULT_WATCH_DEBOUNCE)
    }

    /// Starts watching `root` with a custom debounce interval.
    pub fn start(
        root: impl AsRef<Path>,
        custom_ignore_patterns: Vec<String>,
        debounce: Duration,
    ) -> Result<Self> {
        let root_path =
            fs::canonicalize(root.as_ref()).unwrap_or_else(|_| root.as_ref().to_path_buf());
        let raw_root = root.as_ref().to_path_buf();
        let initial_matcher = IgnoreMatcher::from_folder(&root_path, &custom_ignore_patterns);

        let tracker = Arc::new(Mutex::new(SelfSaveTracker::new()));
        let matcher = Arc::new(Mutex::new(initial_matcher));
        let custom_patterns_arc = Arc::new(Mutex::new(custom_ignore_patterns));
        let stop = Arc::new(AtomicBool::new(false));

        let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<notify::Event>>();
        let (events_tx, events_rx) = mpsc::channel::<WorkspaceEvent>();

        let mut watcher = notify::recommended_watcher(raw_tx)
            .with_context(|| format!("failed to initialize watcher for {}", root_path.display()))?;
        watcher
            .watch(&root_path, RecursiveMode::Recursive)
            .with_context(|| format!("failed to watch folder {}", root_path.display()))?;

        let worker = {
            let tracker = Arc::clone(&tracker);
            let matcher = Arc::clone(&matcher);
            let custom_patterns_arc = Arc::clone(&custom_patterns_arc);
            let stop = Arc::clone(&stop);
            let canonical_root = root_path.clone();
            let raw_root = raw_root.clone();

            thread::Builder::new().name("naoi-watcher".into()).spawn(move || {
                let mut pending_paths: BTreeSet<String> = BTreeSet::new();
                let mut last_event_at: Option<Instant> = None;
                let poll_interval = Duration::from_millis(25).min(debounce.max(Duration::from_millis(5)));

                while !stop.load(Ordering::Acquire) {
                    let timeout = match last_event_at {
                        Some(last) => debounce.saturating_sub(last.elapsed()).min(poll_interval),
                        None => poll_interval,
                    };

                    match raw_rx.recv_timeout(timeout) {
                        Ok(Ok(event)) => {
                            if matches!(event.kind, EventKind::Access(_)) {
                                continue;
                            }
                            let mut changed_any = false;
                            for path in &event.paths {
                                let Some(rel_str) =
                                    relative_event_path(path, &canonical_root, &raw_root)
                                else {
                                    continue;
                                };
                                if rel_str.is_empty() {
                                    continue;
                                }

                                if rel_str == ".naoiignore" {
                                    let pats = custom_patterns_arc
                                        .lock()
                                        .map(|g| g.clone())
                                        .unwrap_or_default();
                                    let refreshed =
                                        IgnoreMatcher::from_folder(&canonical_root, &pats);
                                    if let Ok(mut guard) = matcher.lock() {
                                        *guard = refreshed;
                                    }
                                    pending_paths.insert(rel_str);
                                    changed_any = true;
                                    continue;
                                }

                                let is_dir = path.is_dir();
                                let ignored = matcher
                                    .lock()
                                    .map(|m| m.is_ignored(&rel_str, is_dir))
                                    .unwrap_or(false);
                                if ignored {
                                    continue;
                                }

                                if is_dir || is_markdown_or_dir_like(path, &event.kind) {
                                    pending_paths.insert(rel_str);
                                    changed_any = true;
                                }
                            }
                            if changed_any {
                                last_event_at = Some(Instant::now());
                            }
                        }
                        Ok(Err(_)) => {}
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }

                    if let Some(last) = last_event_at
                        && last.elapsed() >= debounce
                        && !pending_paths.is_empty()
                    {
                        flush_pending_events(
                            &canonical_root,
                            &mut pending_paths,
                            &tracker,
                            &events_tx,
                        );
                        last_event_at = None;
                    }
                }
            })
            .context("failed to start the folder watcher thread")?
        };

        Ok(Self {
            watcher: Some(watcher),
            events_rx,
            tracker,
            matcher,
            custom_patterns: custom_patterns_arc,
            root: root_path,
            stop,
            worker: Some(worker),
        })
    }

    pub fn events(&self) -> &Receiver<WorkspaceEvent> {
        &self.events_rx
    }

    pub fn try_recv(&self) -> Option<WorkspaceEvent> {
        self.events_rx.try_recv().ok()
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<WorkspaceEvent> {
        self.events_rx.recv_timeout(timeout).ok()
    }

    pub fn set_open_file(&self, rel_path: Option<&str>, current_content: Option<&str>) {
        if let Ok(mut guard) = self.tracker.lock() {
            guard.set_open_file(rel_path, current_content);
        }
    }

    pub fn record_self_save(&self, rel_path: &str, content: &str) {
        if let Ok(mut guard) = self.tracker.lock() {
            guard.record_self_save(rel_path, content);
        }
    }

    pub fn update_ignore_patterns(&self, custom_patterns: Vec<String>) {
        if let Ok(mut pats) = self.custom_patterns.lock() {
            *pats = custom_patterns.clone();
        }
        let refreshed = IgnoreMatcher::from_folder(&self.root, &custom_patterns);
        if let Ok(mut guard) = self.matcher.lock() {
            *guard = refreshed;
        }
    }

    pub fn tracker(&self) -> Arc<Mutex<SelfSaveTracker>> {
        Arc::clone(&self.tracker)
    }
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        drop(self.watcher.take());
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

fn flush_pending_events(
    root: &Path,
    pending_paths: &mut BTreeSet<String>,
    tracker: &Arc<Mutex<SelfSaveTracker>>,
    events_tx: &mpsc::Sender<WorkspaceEvent>,
) {
    let paths: Vec<String> = std::mem::take(pending_paths).into_iter().collect();
    let open_rel = tracker
        .lock()
        .ok()
        .and_then(|g| g.open_file().map(ToOwned::to_owned));

    let mut files_changed_paths = Vec::new();
    let mut external_edit_event = None;

    for rel in paths {
        if open_rel.as_deref() == Some(rel.as_str()) {
            let abs = root.join(&rel);
            if abs.is_file() {
                if let Ok(content) = fs::read_to_string(&abs) {
                    let is_external = tracker
                        .lock()
                        .ok()
                        .and_then(|mut g| g.classify_open_file_disk_change(&rel, &content))
                        .unwrap_or(false);
                    if is_external {
                        external_edit_event = Some(WorkspaceEvent::OpenFileModifiedExternally {
                            rel_path: rel.clone(),
                            new_disk_content: content,
                        });
                    }
                }
            } else {
                files_changed_paths.push(rel);
            }
        } else {
            files_changed_paths.push(rel);
        }
    }

    if !files_changed_paths.is_empty() {
        let _ = events_tx.send(WorkspaceEvent::FilesChanged {
            rel_paths: files_changed_paths,
        });
    }
    if let Some(ev) = external_edit_event {
        let _ = events_tx.send(ev);
    }
}

fn relative_event_path(path: &Path, canonical_root: &Path, raw_root: &Path) -> Option<String> {
    if let Ok(rel) = path.strip_prefix(canonical_root) {
        return Some(normalize_rel_path(rel));
    }
    if let Ok(rel) = path.strip_prefix(raw_root) {
        return Some(normalize_rel_path(rel));
    }
    if let Ok(canon) = fs::canonicalize(path)
        && let Ok(rel) = canon.strip_prefix(canonical_root)
    {
        return Some(normalize_rel_path(rel));
    }
    None
}

fn is_markdown_or_dir_like(path: &Path, kind: &EventKind) -> bool {
    if path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        return true;
    }
    matches!(kind, EventKind::Remove(_) | EventKind::Create(_)) && path.extension().is_none()
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}
