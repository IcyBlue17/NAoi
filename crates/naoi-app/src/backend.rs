// Where the opened folder lives. `Local` calls the store crate directly on the UI thread.
// `Remote` sends requests to a naoi-server through a worker thread, so the UI thread never
// waits for the network. Results come back as `BackendEvent` values that the app polls.

use std::collections::HashMap;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, anyhow, bail};
use naoi_editor::ImageLoader;
use naoi_remote::{
    RemoteClient, RemoteEvent, Request, Response, SavedImage, VersionRequest,
};
use naoi_store::{
    AppDirs, ArticleEntry, SnapshotTrigger, StorageMode, TimelineSection, VersionStore,
    WorkspaceEvent, WorkspaceIndex, WorkspaceWatcher, group_timeline_entries,
};

const WORKER_TICK: Duration = Duration::from_millis(30);
const IMAGE_CACHE_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const RECENT_ARTICLES_FOR_SCAFFOLD: usize = 6;

/// What the app needs from a connection to a naoi-server. Implemented by the ssh client and,
/// in tests, by an in-process loopback.
pub trait RemoteTransport: Send + Sync {
    fn request(&self, req: Request) -> Result<Response>;
    fn try_recv_event(&self) -> Option<RemoteEvent>;
    fn is_connected(&self) -> bool;
    fn disconnect(&self);
}

impl RemoteTransport for RemoteClient {
    fn request(&self, req: Request) -> Result<Response> {
        RemoteClient::request(self, req)
    }

    fn try_recv_event(&self) -> Option<RemoteEvent> {
        RemoteClient::try_recv_event(self)
    }

    fn is_connected(&self) -> bool {
        RemoteClient::is_connected(self)
    }

    fn disconnect(&self) {
        RemoteClient::disconnect(self)
    }
}

/// Folder on this machine: version store and file watcher are used directly.
#[derive(Default)]
pub struct LocalBackend {
    pub versions: Option<VersionStore>,
    pub watcher: Option<WorkspaceWatcher>,
}

impl LocalBackend {
    pub fn open(folder: &Path, dirs: &AppDirs, ignore_patterns: &[String]) -> Self {
        Self {
            versions: VersionStore::open(folder, dirs).ok(),
            watcher: WorkspaceWatcher::new(folder, ignore_patterns.to_vec()).ok(),
        }
    }
}

pub enum Backend {
    Local(Box<LocalBackend>),
    Remote(RemoteBackend),
}

impl Default for Backend {
    fn default() -> Self {
        Self::Local(Box::default())
    }
}

impl Backend {
    pub fn is_remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }

    pub fn remote(&self) -> Option<&RemoteBackend> {
        match self {
            Self::Remote(r) => Some(r),
            Self::Local(_) => None,
        }
    }

    pub fn local_mut(&mut self) -> Option<&mut LocalBackend> {
        match self {
            Self::Local(l) => Some(&mut **l),
            Self::Remote(_) => None,
        }
    }

    pub fn storage_mode(&self) -> Option<StorageMode> {
        match self {
            Self::Local(l) => l.versions.as_ref().map(|v| v.storage_mode()),
            Self::Remote(r) => r.storage_mode(),
        }
    }

    pub fn set_open_file(&self, rel: Option<&str>, content: Option<&str>) {
        match self {
            Self::Local(l) => {
                if let Some(w) = &l.watcher {
                    w.set_open_file(rel, content);
                }
            }
            Self::Remote(r) => r.set_open_file(rel, content),
        }
    }

    /// Local only. The server records self saves itself when it writes a file.
    pub fn record_self_save(&self, rel: &str, content: &str) {
        if let Self::Local(l) = self
            && let Some(w) = &l.watcher
        {
            w.record_self_save(rel, content);
        }
    }

    pub fn update_ignore_patterns(&self, patterns: Vec<String>) {
        match self {
            Self::Local(l) => {
                if let Some(w) = &l.watcher {
                    w.update_ignore_patterns(patterns);
                }
            }
            Self::Remote(r) => r.update_ignore_patterns(patterns),
        }
    }

    pub fn record_edit_activity(&mut self, rel: &str, content: &str) {
        match self {
            Self::Local(l) => {
                if let Some(v) = l.versions.as_mut() {
                    let _ = v.record_edit_activity(rel, content);
                }
            }
            Self::Remote(r) => r.record_edit_activity(rel, content),
        }
    }

    pub fn flush_snapshot_now(&mut self, rel: &str, content: &str, trigger: SnapshotTrigger) {
        match self {
            Self::Local(l) => {
                if let Some(v) = l.versions.as_mut() {
                    let _ = v.flush_snapshot_now(rel, content, trigger);
                }
            }
            Self::Remote(r) => r.flush_snapshot_now(rel, content, trigger),
        }
    }

    pub fn flush_all_pending(&mut self) {
        match self {
            Self::Local(l) => {
                if let Some(v) = l.versions.as_mut() {
                    let _ = v.flush_all_pending();
                }
            }
            Self::Remote(r) => r.flush_all_pending(),
        }
    }

    /// Events the local watcher has queued. Remote events arrive as `RemoteMsg::Workspace`.
    pub fn drain_local_events(&self) -> Vec<WorkspaceEvent> {
        match self {
            Self::Local(l) => l
                .watcher
                .as_ref()
                .map(|w| std::iter::from_fn(|| w.try_recv()).collect())
                .unwrap_or_default(),
            Self::Remote(_) => Vec::new(),
        }
    }
}

/// Answer of a background job, tagged with the backend generation that started it.
pub enum BackendEvent {
    Connected {
        attempt: u64,
        result: Result<ConnectedRemote>,
    },
    Remote {
        generation: u64,
        msg: RemoteMsg,
    },
}

pub struct ConnectedRemote {
    pub transport: Arc<dyn RemoteTransport>,
    pub root: String,
    pub index: WorkspaceIndex,
    pub storage_mode: StorageMode,
}

pub struct LoadedArticle {
    pub text: String,
    pub diff_base: Option<String>,
}

pub enum RemoteMsg {
    Workspace(WorkspaceEvent),
    ArticleLoaded {
        rel: String,
        result: std::result::Result<LoadedArticle, String>,
    },
    SaveFailed {
        rel: String,
        error: String,
    },
    /// The write reached the remote disk. `entry` is set when the index entry was refreshed.
    Saved {
        rel: String,
        content: String,
        entry: Option<Option<ArticleEntry>>,
    },
    DiskText {
        rel: String,
        result: std::result::Result<String, String>,
    },
    ArticleRescanned {
        rel: String,
        entry: Option<ArticleEntry>,
    },
    IndexReplaced(WorkspaceIndex),
    Timeline {
        rel: String,
        sections: Vec<TimelineSection>,
    },
    Tagged {
        content: String,
        result: std::result::Result<(), String>,
    },
    Committed {
        result: std::result::Result<(), String>,
    },
    VersionContent {
        version_id: String,
        rel: String,
        result: std::result::Result<String, String>,
    },
    Restored {
        rel: String,
        result: std::result::Result<(String, Option<ArticleEntry>), String>,
    },
    Created {
        result: std::result::Result<(String, Option<ArticleEntry>), String>,
    },
    SnapshotsChanged,
    /// A job panicked; the text is shown as a status notice.
    JobFailed(String),
    ImageSaved {
        article_rel: String,
        offset: usize,
        result: std::result::Result<SavedImage, String>,
    },
    ImageFetched,
}

/// Opens `folder` on an already connected transport.
pub fn open_remote_folder(
    transport: Arc<dyn RemoteTransport>,
    folder: &str,
    ignore_patterns: Vec<String>,
    use_cache: bool,
) -> Result<ConnectedRemote> {
    let resp = transport.request(Request::OpenFolder {
        path: folder.to_string(),
        ignore_patterns,
        use_cache,
    })?;
    match resp {
        Response::Opened {
            root,
            index,
            storage_mode,
        } => Ok(ConnectedRemote {
            transport,
            root,
            index,
            storage_mode,
        }),
        _ => bail!("远程服务端返回了意外的应答"),
    }
}

/// Runs `connect` and opens `folder` on a new thread and reports through `tx`.
pub fn spawn_connect(
    attempt: u64,
    tx: Sender<BackendEvent>,
    folder: String,
    ignore_patterns: Vec<String>,
    use_cache: bool,
    connect: impl FnOnce() -> Result<Arc<dyn RemoteTransport>> + Send + 'static,
) {
    let spawned = thread::Builder::new().name("naoi-connect".into()).spawn(move || {
        let result = connect()
            .and_then(|t| open_remote_folder(t, &folder, ignore_patterns, use_cache));
        let _ = tx.send(BackendEvent::Connected { attempt, result });
    });
    if let Err(err) = spawned {
        log_spawn_failure("naoi-connect", &err);
    }
}

fn log_spawn_failure(name: &str, err: &std::io::Error) {
    eprintln!("failed to start thread {name}: {err}");
}

type Job = Box<dyn FnOnce(&dyn RemoteTransport) -> Option<RemoteMsg> + Send>;

enum ImageSlot {
    Pending,
    Ready(Arc<Vec<u8>>),
    Failed,
}

struct RemoteCore {
    transport: Arc<dyn RemoteTransport>,
    jobs: Sender<Job>,
    root: String,
    host: String,
    target: String,
    folder_text: String,
    storage_mode: Option<StorageMode>,
    images: Mutex<HashMap<String, ImageSlot>>,
    image_bytes: AtomicUsize,
}

/// Folder on a remote host. Every method returns at once; work happens on a worker thread
/// that handles jobs in the order they were submitted.
pub struct RemoteBackend {
    core: Arc<RemoteCore>,
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

fn err_text(err: anyhow::Error) -> String {
    format!("{err:#}")
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn ver(t: &dyn RemoteTransport, v: VersionRequest) -> Result<Response> {
    t.request(Request::Version(v))
}

fn unexpected<T>() -> Result<T> {
    Err(anyhow!("远程服务端返回了意外的应答"))
}

fn rescan_one(t: &dyn RemoteTransport, rel: &str) -> Option<ArticleEntry> {
    match t.request(Request::RescanArticle {
        rel: rel.to_string(),
    }) {
        Ok(Response::Article(entry)) => entry,
        _ => None,
    }
}

impl RemoteCore {
    fn submit(&self, job: impl FnOnce(&dyn RemoteTransport) -> Option<RemoteMsg> + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    fn image_bytes(self: &Arc<Self>, path: &Path) -> Option<Vec<u8>> {
        let key = path_text(path);
        {
            let mut map = self.images.lock().ok()?;
            match map.get(&key) {
                Some(ImageSlot::Ready(bytes)) => return Some(bytes.as_ref().clone()),
                Some(ImageSlot::Pending) | Some(ImageSlot::Failed) => return None,
                None => {
                    map.insert(key.clone(), ImageSlot::Pending);
                }
            }
        }
        let core = Arc::clone(self);
        self.submit(move |t| {
            let slot = match t.request(Request::ReadBytes { path: key.clone() }) {
                Ok(Response::Bytes(bytes)) => {
                    let total = core.image_bytes.fetch_add(bytes.len(), Ordering::Relaxed)
                        + bytes.len();
                    if let Ok(mut map) = core.images.lock() {
                        if total > IMAGE_CACHE_LIMIT_BYTES {
                            map.retain(|_, s| !matches!(s, ImageSlot::Ready(_)));
                            core.image_bytes.store(bytes.len(), Ordering::Relaxed);
                        }
                        map.insert(key, ImageSlot::Ready(Arc::new(bytes)));
                    }
                    return Some(RemoteMsg::ImageFetched);
                }
                _ => ImageSlot::Failed,
            };
            if let Ok(mut map) = core.images.lock() {
                map.insert(key, slot);
            }
            Some(RemoteMsg::ImageFetched)
        });
        None
    }
}

impl RemoteBackend {
    pub fn new(
        transport: Arc<dyn RemoteTransport>,
        connected: &ConnectedRemote,
        target: &str,
        folder_text: &str,
        host: &str,
        generation: u64,
        events: Sender<BackendEvent>,
    ) -> Self {
        let (jobs, rx) = mpsc::channel::<Job>();
        let worker_transport = Arc::clone(&transport);
        if let Err(err) = thread::Builder::new()
            .name("naoi-remote-worker".into())
            .spawn(move || worker(worker_transport, rx, events, generation))
        {
            log_spawn_failure("naoi-remote-worker", &err);
        }
        Self {
            core: Arc::new(RemoteCore {
                transport,
                jobs,
                root: connected.root.clone(),
                host: host.to_string(),
                target: target.to_string(),
                folder_text: folder_text.to_string(),
                storage_mode: Some(connected.storage_mode),
                images: Mutex::new(HashMap::new()),
                image_bytes: AtomicUsize::new(0),
            }),
        }
    }

    /// Canonical folder on the remote host.
    pub fn root(&self) -> &str {
        &self.core.root
    }

    /// Host name shown in the title bar.
    pub fn host(&self) -> &str {
        &self.core.host
    }

    /// Target text as typed by the user, used to match settings and recent entries.
    pub fn target(&self) -> &str {
        &self.core.target
    }

    /// Folder as typed by the user, for example `~/blog`.
    pub fn folder_text(&self) -> &str {
        &self.core.folder_text
    }

    pub fn storage_mode(&self) -> Option<StorageMode> {
        self.core.storage_mode
    }

    pub fn is_connected(&self) -> bool {
        self.core.transport.is_connected()
    }

    /// Closes the connection after the queued jobs have run.
    pub fn disconnect(&self) {
        self.core.submit(|t| {
            t.disconnect();
            None
        });
    }

    /// Editor image hook: files below the remote folder come from the server, anything else
    /// (previews of pending uploads) from the local disk.
    pub fn image_loader(&self) -> ImageLoader {
        let core = Arc::clone(&self.core);
        let prefix = format!("{}/", core.root.trim_end_matches('/'));
        Arc::new(move |path: &Path| {
            if path_text(path).starts_with(&prefix) {
                core.image_bytes(path)
            } else {
                std::fs::read(path).ok()
            }
        })
    }

    /// Forgets cached image bytes, for example after the folder was rescanned.
    pub fn clear_image_cache(&self) {
        if let Ok(mut map) = self.core.images.lock() {
            map.clear();
        }
        self.core.image_bytes.store(0, Ordering::Relaxed);
    }

    fn fire(&self, req: Request) {
        self.core.submit(move |t| {
            let _ = t.request(req);
            None
        });
    }

    pub fn set_open_file(&self, rel: Option<&str>, content: Option<&str>) {
        self.fire(Request::SetOpenFile {
            rel: rel.map(str::to_string),
            content: content.map(str::to_string),
        });
    }

    pub fn update_ignore_patterns(&self, patterns: Vec<String>) {
        self.fire(Request::UpdateIgnorePatterns { patterns });
    }

    pub fn record_edit_activity(&self, rel: &str, content: &str) {
        self.fire(Request::Version(VersionRequest::RecordEditActivity {
            rel: rel.to_string(),
            content: content.to_string(),
        }));
    }

    pub fn flush_snapshot_now(&self, rel: &str, content: &str, trigger: SnapshotTrigger) {
        self.fire(Request::Version(VersionRequest::FlushSnapshotNow {
            rel: rel.to_string(),
            content: content.to_string(),
            trigger,
        }));
    }

    pub fn flush_all_pending(&self) {
        self.fire(Request::Version(VersionRequest::FlushAllPending));
    }

    pub fn rescan_all(&self) {
        self.core.submit(|t| match t.request(Request::Rescan) {
            Ok(Response::Index(index)) => Some(RemoteMsg::IndexReplaced(index)),
            _ => None,
        });
    }

    pub fn rescan_article(&self, rel: &str) {
        let rel = rel.to_string();
        self.core.submit(move |t| {
            let entry = rescan_one(t, &rel);
            Some(RemoteMsg::ArticleRescanned { rel, entry })
        });
    }

    /// Reads the article, its diff base and tells the server it is the open file.
    pub fn load_article(&self, rel: &str) {
        let rel = rel.to_string();
        self.core.submit(move |t| {
            let result = (|| -> Result<LoadedArticle> {
                let Response::Text(text) = t.request(Request::ReadText { rel: rel.clone() })?
                else {
                    return unexpected();
                };
                let diff_base = match ver(
                    t,
                    VersionRequest::LatestTaggedContent { rel: rel.clone() },
                ) {
                    Ok(Response::OptText(text)) => text,
                    _ => None,
                };
                let _ = t.request(Request::SetOpenFile {
                    rel: Some(rel.clone()),
                    content: Some(text.clone()),
                });
                Ok(LoadedArticle { text, diff_base })
            })();
            Some(RemoteMsg::ArticleLoaded {
                rel,
                result: result.map_err(err_text),
            })
        });
    }

    /// Writes the article. With `rescan` the index entry is refreshed afterwards.
    pub fn save_article(&self, rel: &str, content: &str, rescan: bool) {
        let rel = rel.to_string();
        let content = content.to_string();
        self.core.submit(move |t| {
            if let Err(err) = t.request(Request::WriteText {
                rel: rel.clone(),
                content: content.clone(),
            }) {
                return Some(RemoteMsg::SaveFailed {
                    rel,
                    error: err_text(err),
                });
            }
            let _ = ver(
                t,
                VersionRequest::RecordEditActivity {
                    rel: rel.clone(),
                    content: content.clone(),
                },
            );
            let entry = rescan.then(|| rescan_one(t, &rel));
            Some(RemoteMsg::Saved { rel, content, entry })
        });
    }

    /// Reads the current text of an article from the remote disk.
    pub fn read_text(&self, rel: &str) {
        let rel = rel.to_string();
        self.core.submit(move |t| {
            let result = match t.request(Request::ReadText { rel: rel.clone() }) {
                Ok(Response::Text(text)) => Ok(text),
                Ok(_) => Err("远程服务端返回了意外的应答".to_string()),
                Err(err) => Err(err_text(err)),
            };
            Some(RemoteMsg::DiskText { rel, result })
        });
    }

    pub fn load_timeline(&self, rel: &str) {
        let rel = rel.to_string();
        self.core.submit(move |t| {
            match ver(t, VersionRequest::ArticleTimeline { rel: rel.clone() }) {
                Ok(Response::Entries(entries)) => Some(RemoteMsg::Timeline {
                    rel,
                    sections: group_timeline_entries(&entries, now_secs()),
                }),
                _ => None,
            }
        });
    }

    pub fn tag_version(&self, rel: &str, content: &str, tag_name: &str) {
        let (rel, content, tag_name) = (rel.to_string(), content.to_string(), tag_name.to_string());
        self.core.submit(move |t| {
            let result = ver(
                t,
                VersionRequest::TagVersion {
                    rel,
                    content: content.clone(),
                    tag_name,
                },
            )
            .map(|_| ())
            .map_err(err_text);
            Some(RemoteMsg::Tagged { content, result })
        });
    }

    pub fn commit_to_git(&self, rel: &str, message: Option<&str>) {
        let (rel, message) = (rel.to_string(), message.map(str::to_string));
        self.core.submit(move |t| {
            let result = ver(t, VersionRequest::CommitArticleToGit { rel, message })
                .map(|_| ())
                .map_err(err_text);
            Some(RemoteMsg::Committed { result })
        });
    }

    pub fn read_version(&self, version_id: &str, rel: &str) {
        let (version_id, rel) = (version_id.to_string(), rel.to_string());
        self.core.submit(move |t| {
            let result = match ver(
                t,
                VersionRequest::ReadVersionContent {
                    version_id: version_id.clone(),
                    rel: rel.clone(),
                },
            ) {
                Ok(Response::Text(text)) => Ok(text),
                Ok(_) => Err("远程服务端返回了意外的应答".to_string()),
                Err(err) => Err(err_text(err)),
            };
            Some(RemoteMsg::VersionContent {
                version_id,
                rel,
                result,
            })
        });
    }

    /// Restores a version on disk, then points the watcher at the restored text.
    pub fn restore_version(&self, rel: &str, version_id: &str, current: &str) {
        let (rel, version_id, current) =
            (rel.to_string(), version_id.to_string(), current.to_string());
        self.core.submit(move |t| {
            let result = (|| -> Result<(String, Option<ArticleEntry>)> {
                let Response::Text(restored) = ver(
                    t,
                    VersionRequest::RestoreVersion {
                        rel: rel.clone(),
                        version_id,
                        current_content: current,
                        write_to_disk: true,
                    },
                )?
                else {
                    return unexpected();
                };
                let _ = t.request(Request::SetOpenFile {
                    rel: Some(rel.clone()),
                    content: Some(restored.clone()),
                });
                let entry = rescan_one(t, &rel);
                Ok((restored, entry))
            })();
            Some(RemoteMsg::Restored {
                rel,
                result: result.map_err(err_text),
            })
        });
    }

    /// Creates a new article in the folder root. `recent_rels` are the articles whose text
    /// and file names decide the front matter format and the file name convention.
    pub fn create_article(&self, title: &str, recent_rels: Vec<String>) {
        let title = title.to_string();
        self.core.submit(move |t| {
            let result = (|| -> Result<(String, Option<ArticleEntry>)> {
                let mut recent: Vec<(String, Option<String>)> = Vec::new();
                for rel in recent_rels.iter().take(RECENT_ARTICLES_FOR_SCAFFOLD) {
                    if let Ok(Response::Text(text)) =
                        t.request(Request::ReadText { rel: rel.clone() })
                    {
                        let name = rel.rsplit('/').next().map(str::to_string);
                        recent.push((text, name));
                    }
                }
                let draft = crate::workspace::build_new_article_draft(&recent, &title);
                let exists = |rel: &str| {
                    matches!(
                        t.request(Request::FileModified {
                            rel: rel.to_string()
                        }),
                        Ok(Response::Modified(Some(_)))
                    )
                };
                let filename = crate::workspace::unique_name_by(&draft.filename, exists);
                t.request(Request::WriteText {
                    rel: filename.clone(),
                    content: draft.content,
                })?;
                let entry = rescan_one(t, &filename);
                Ok((filename, entry))
            })();
            Some(RemoteMsg::Created {
                result: result.map_err(err_text),
            })
        });
    }

    pub fn flush_idle_snapshots(&self) {
        self.core.submit(|t| match ver(t, VersionRequest::FlushIdleSnapshots) {
            Ok(Response::Entries(e)) if !e.is_empty() => Some(RemoteMsg::SnapshotsChanged),
            _ => None,
        });
    }

    pub fn prune_snapshots(&self) {
        self.core.submit(|t| match ver(t, VersionRequest::PruneSnapshots) {
            Ok(Response::Count(n)) if n > 0 => Some(RemoteMsg::SnapshotsChanged),
            _ => None,
        });
    }

    pub fn save_local_image(
        &self,
        article_rel: &str,
        dir_template: &str,
        bytes: Vec<u8>,
        ext: &str,
        offset: usize,
    ) {
        let (article_rel, dir_template, ext) = (
            article_rel.to_string(),
            dir_template.to_string(),
            ext.to_string(),
        );
        self.core.submit(move |t| {
            let result = match t.request(Request::SaveLocalImage {
                article_rel: article_rel.clone(),
                dir_template,
                bytes,
                ext,
            }) {
                Ok(Response::SavedImage(saved)) => Ok(saved),
                Ok(_) => Err("远程服务端返回了意外的应答".to_string()),
                Err(err) => Err(err_text(err)),
            };
            Some(RemoteMsg::ImageSaved {
                article_rel,
                offset,
                result,
            })
        });
    }

    /// Replaces `token` by `url` in an article that is not open in the editor.
    pub fn replace_in_article(&self, rel: &str, token: &str, url: &str) {
        let (rel, token, url) = (rel.to_string(), token.to_string(), url.to_string());
        self.core.submit(move |t| {
            if let Ok(Response::Text(text)) = t.request(Request::ReadText { rel: rel.clone() })
                && text.contains(&token)
            {
                let _ = t.request(Request::WriteText {
                    rel,
                    content: text.replace(&token, &url),
                });
            }
            None
        });
    }
}

fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "内部错误".to_string()
    }
}

fn worker(
    transport: Arc<dyn RemoteTransport>,
    jobs: Receiver<Job>,
    events: Sender<BackendEvent>,
    generation: u64,
) {
    loop {
        match jobs.recv_timeout(WORKER_TICK) {
            Ok(job) => {
                // A panicking job must not take the app down (or stop later jobs): report it
                // and keep serving the queue.
                let msg = match panic::catch_unwind(AssertUnwindSafe(|| job(&*transport))) {
                    Ok(msg) => msg,
                    Err(payload) => Some(RemoteMsg::JobFailed(format!(
                        "远程操作出错：{}",
                        panic_text(payload.as_ref())
                    ))),
                };
                if let Some(msg) = msg
                    && events.send(BackendEvent::Remote { generation, msg }).is_err()
                {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        while let Some(RemoteEvent::Workspace(ev)) = transport.try_recv_event() {
            let msg = RemoteMsg::Workspace(ev);
            if events.send(BackendEvent::Remote { generation, msg }).is_err() {
                return;
            }
        }
    }
}

#[cfg(test)]
pub mod loopback {
    // In-process transport: requests go straight to the server logic of naoi-remote.

    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use anyhow::{Result, anyhow};
    use naoi_remote::server::Handler;
    use naoi_remote::{PROTOCOL_VERSION, RemoteEvent, Request, Response};
    use naoi_store::AppDirs;

    use super::RemoteTransport;

    pub struct LoopbackTransport {
        handler: Mutex<Handler>,
        connected: AtomicBool,
    }

    impl LoopbackTransport {
        /// `dirs` play the role of the remote machine's data directories.
        pub fn new(dirs: AppDirs) -> Result<Arc<Self>> {
            let mut handler = Handler::new(dirs);
            handler.handle(Request::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_version: "test".to_string(),
            })?;
            Ok(Arc::new(Self {
                handler: Mutex::new(handler),
                connected: AtomicBool::new(true),
            }))
        }

        /// Simulates a dropped connection.
        pub fn cut(&self) {
            self.connected.store(false, Ordering::Release);
        }
    }

    impl RemoteTransport for LoopbackTransport {
        fn request(&self, req: Request) -> Result<Response> {
            if !self.connected.load(Ordering::Acquire) {
                return Err(anyhow!("连接已断开"));
            }
            self.handler
                .lock()
                .map_err(|_| anyhow!("handler lock poisoned"))?
                .handle(req)
        }

        fn try_recv_event(&self) -> Option<RemoteEvent> {
            if !self.connected.load(Ordering::Acquire) {
                return None;
            }
            self.handler.lock().ok()?.poll_event()
        }

        fn is_connected(&self) -> bool {
            self.connected.load(Ordering::Acquire)
        }

        fn disconnect(&self) {
            self.connected.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::loopback::LoopbackTransport;
    use super::*;
    use std::fs;

    fn open_backend(
        blog: &Path,
        remote_data: &Path,
    ) -> (RemoteBackend, Receiver<BackendEvent>) {
        let transport = LoopbackTransport::new(AppDirs::from_base(remote_data)).unwrap();
        let transport: Arc<dyn RemoteTransport> = transport;
        let connected = open_remote_folder(
            Arc::clone(&transport),
            &blog.to_string_lossy(),
            Vec::new(),
            false,
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let backend = RemoteBackend::new(transport, &connected, "me@h", "~/blog", "h", 1, tx);
        (backend, rx)
    }

    #[test]
    fn image_loader_fetches_in_background_and_caches() {
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        let local = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "# a\n").unwrap();
        fs::write(blog.path().join("pic.png"), b"png-bytes").unwrap();
        fs::write(local.path().join("preview.png"), b"local-bytes").unwrap();
        let (backend, rx) = open_backend(blog.path(), remote_data.path());
        let root = std::path::PathBuf::from(backend.root());

        let loader = backend.image_loader();
        assert_eq!(loader(&root.join("pic.png")), None, "first call only starts the fetch");
        loop {
            if let BackendEvent::Remote {
                msg: RemoteMsg::ImageFetched,
                ..
            } = rx.recv_timeout(Duration::from_secs(10)).unwrap()
            {
                break;
            }
        }
        assert_eq!(loader(&root.join("pic.png")), Some(b"png-bytes".to_vec()));
        // Files outside the remote folder are read from this machine.
        assert_eq!(
            loader(&local.path().join("preview.png")),
            Some(b"local-bytes".to_vec())
        );
        // A missing file is remembered as failed and not requested again.
        assert_eq!(loader(&root.join("missing.png")), None);
        let ev = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(matches!(
            ev,
            BackendEvent::Remote {
                msg: RemoteMsg::ImageFetched,
                ..
            }
        ));
        assert_eq!(loader(&root.join("missing.png")), None);
    }

    #[test]
    fn jobs_run_in_submission_order() {
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "# a\n").unwrap();
        let (backend, rx) = open_backend(blog.path(), remote_data.path());
        backend.save_article("a.md", "one\n", false);
        backend.save_article("a.md", "two\n", false);
        backend.load_article("a.md");
        loop {
            if let BackendEvent::Remote {
                msg: RemoteMsg::ArticleLoaded { result, .. },
                ..
            } = rx.recv_timeout(Duration::from_secs(10)).unwrap()
            {
                assert_eq!(result.ok().map(|l| l.text), Some("two\n".to_string()));
                break;
            }
        }
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;

    struct NullTransport;

    impl RemoteTransport for NullTransport {
        fn request(&self, _req: Request) -> Result<Response> {
            Err(anyhow!("offline"))
        }
        fn try_recv_event(&self) -> Option<RemoteEvent> {
            None
        }
        fn is_connected(&self) -> bool {
            true
        }
        fn disconnect(&self) {}
    }

    #[test]
    fn panicking_job_is_reported_and_worker_keeps_running() {
        let (jobs_tx, jobs_rx) = mpsc::channel::<Job>();
        let (events_tx, events_rx) = mpsc::channel::<BackendEvent>();
        let handle = thread::spawn(move || worker(Arc::new(NullTransport), jobs_rx, events_tx, 7));

        jobs_tx
            .send(Box::new(|_| -> Option<RemoteMsg> { panic!("boom") }))
            .unwrap();
        jobs_tx
            .send(Box::new(|_| Some(RemoteMsg::SnapshotsChanged)))
            .unwrap();

        let first = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        match first {
            BackendEvent::Remote {
                generation: 7,
                msg: RemoteMsg::JobFailed(text),
            } => assert!(text.contains("boom"), "{text}"),
            _ => panic!("expected JobFailed"),
        }
        let second = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(
            second,
            BackendEvent::Remote {
                msg: RemoteMsg::SnapshotsChanged,
                ..
            }
        ));

        drop(jobs_tx);
        handle.join().unwrap();
    }
}
