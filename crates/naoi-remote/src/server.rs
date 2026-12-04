// Synchronous server: reads requests from an input stream, writes responses and
// watcher events to an output stream. Stdout must carry protocol frames only.

use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use naoi_store::{
    AppDirs, StorageMode, VersionStore, WorkspaceIndex, WorkspaceWatcher,
    atomic_write, atomic_write_str, load_cached_index, normalize_rel_path, scan_workspace,
};

use crate::local_image::save_local_image;
use crate::protocol::{
    ClientMessage, DirEntryInfo, PROTOCOL_VERSION, RemoteEvent, Request, Response, ServerMessage,
    VersionRequest, read_frame, write_frame,
};

const MAX_READ_BYTES: u64 = 32 * 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 5000;
const EVENT_POLL_INTERVAL: Duration = Duration::from_millis(30);
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico"];

struct OpenedFolder {
    root: PathBuf,
    index: WorkspaceIndex,
    versions: Option<VersionStore>,
    watcher: Option<WorkspaceWatcher>,
    ignore_patterns: Vec<String>,
}

/// Request handler holding the opened folder. Independent of the transport.
pub struct Handler {
    dirs: AppDirs,
    opened: Option<OpenedFolder>,
    hello_done: bool,
}

impl Handler {
    pub fn new(dirs: AppDirs) -> Self {
        Self {
            dirs,
            opened: None,
            hello_done: false,
        }
    }

    /// Handles one request. Errors are sent to the client as strings.
    pub fn handle(&mut self, req: Request) -> Result<Response> {
        if let Request::Hello {
            protocol_version,
            client_version,
        } = &req
        {
            if *protocol_version != PROTOCOL_VERSION {
                bail!(
                    "protocol version mismatch: client {protocol_version} (app {client_version}), server {PROTOCOL_VERSION} (server {})",
                    env!("CARGO_PKG_VERSION")
                );
            }
            self.hello_done = true;
            let home = dirs::home_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Ok(Response::Hello {
                server_version: env!("CARGO_PKG_VERSION").to_string(),
                protocol_version: PROTOCOL_VERSION,
                home_dir: home,
            });
        }
        if !self.hello_done {
            bail!("handshake required before other requests");
        }
        match req {
            Request::Hello { .. } => unreachable!("handled above"),
            Request::OpenFolder {
                path,
                ignore_patterns,
                use_cache,
            } => self.open_folder(&path, ignore_patterns, use_cache),
            Request::ListDir { path } => list_dir(&path),
            Request::Rescan => {
                let dirs = self.dirs.clone();
                let o = self.opened_mut()?;
                let index = scan_workspace(&o.root, &o.ignore_patterns, &dirs)?;
                o.index = index.clone();
                Ok(Response::Index(index))
            }
            Request::RescanArticle { rel } => {
                let dirs = self.dirs.clone();
                let o = self.opened_mut()?;
                check_rel(&rel)?;
                let norm = normalize_rel_path(Path::new(&rel));
                o.index.refresh_article(&norm, &o.ignore_patterns, &dirs)?;
                let entry = o.index.articles.iter().find(|a| a.rel_path == norm).cloned();
                Ok(Response::Article(entry))
            }
            Request::ReadText { rel } => {
                let abs = self.opened()?.abs(&rel)?;
                Ok(Response::Text(read_text(&abs)?))
            }
            Request::ReadTexts { rels } => {
                let o = self.opened()?;
                let mut out = Vec::with_capacity(rels.len());
                for rel in rels {
                    out.push(o.abs(&rel).ok().and_then(|p| read_text(&p).ok()));
                }
                Ok(Response::Texts(out))
            }
            Request::ReadBytes { path } => {
                let abs = self.opened()?.resolve_read_path(&path)?;
                let meta = fs::metadata(&abs)
                    .with_context(|| format!("cannot read {}", abs.display()))?;
                if meta.len() > MAX_READ_BYTES {
                    bail!("file is larger than {} MB", MAX_READ_BYTES / 1024 / 1024);
                }
                let bytes = fs::read(&abs)
                    .with_context(|| format!("cannot read {}", abs.display()))?;
                Ok(Response::Bytes(bytes))
            }
            Request::WriteText { rel, content } => {
                let o = self.opened()?;
                let abs = o.abs(&rel)?;
                if let Some(w) = &o.watcher {
                    w.record_self_save(&normalize_rel_path(Path::new(&rel)), &content);
                }
                atomic_write_str(&abs, &content)?;
                Ok(Response::Unit)
            }
            Request::FileModified { rel } => {
                let abs = self.opened()?.abs(&rel)?;
                let secs = fs::metadata(&abs)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64);
                Ok(Response::Modified(secs))
            }
            Request::SetOpenFile { rel, content } => {
                let o = self.opened()?;
                let norm = match &rel {
                    Some(r) => {
                        check_rel(r)?;
                        Some(normalize_rel_path(Path::new(r)))
                    }
                    None => None,
                };
                if let Some(w) = &o.watcher {
                    w.set_open_file(norm.as_deref(), content.as_deref());
                }
                Ok(Response::Unit)
            }
            Request::UpdateIgnorePatterns { patterns } => {
                let o = self.opened_mut()?;
                if let Some(w) = &o.watcher {
                    w.update_ignore_patterns(patterns.clone());
                }
                o.ignore_patterns = patterns;
                Ok(Response::Unit)
            }
            Request::SaveLocalImage {
                article_rel,
                dir_template,
                bytes,
                ext,
            } => {
                let abs = self.opened()?.abs(&article_rel)?;
                let saved = save_local_image(&abs, &dir_template, &bytes, &ext)?;
                Ok(Response::SavedImage(saved))
            }
            Request::Version(v) => self.handle_version(v),
        }
    }

    /// Next pending watcher event, if any.
    pub fn poll_event(&mut self) -> Option<RemoteEvent> {
        let o = self.opened.as_ref()?;
        o.watcher
            .as_ref()?
            .try_recv()
            .map(RemoteEvent::Workspace)
    }

    /// Writes pending edit snapshots. Called when the connection ends.
    pub fn finish(&mut self) {
        if let Some(o) = self.opened.as_mut()
            && let Some(v) = o.versions.as_mut()
        {
            let _ = v.flush_all_pending();
        }
    }

    fn opened(&self) -> Result<&OpenedFolder> {
        self.opened.as_ref().ok_or_else(|| anyhow!("no folder is open"))
    }

    fn opened_mut(&mut self) -> Result<&mut OpenedFolder> {
        self.opened.as_mut().ok_or_else(|| anyhow!("no folder is open"))
    }

    fn open_folder(
        &mut self,
        path: &str,
        ignore_patterns: Vec<String>,
        use_cache: bool,
    ) -> Result<Response> {
        self.finish();
        self.opened = None;

        let expanded = expand_path(path)?;
        if !expanded.is_dir() {
            bail!("folder does not exist: {}", expanded.display());
        }
        let root = fs::canonicalize(&expanded).unwrap_or(expanded);
        let cached = if use_cache {
            load_cached_index(&root, &self.dirs).ok().flatten()
        } else {
            None
        };
        let index = match cached {
            Some(idx) => idx,
            None => scan_workspace(&root, &ignore_patterns, &self.dirs)?,
        };
        let versions = match VersionStore::open(&root, &self.dirs) {
            Ok(v) => Some(v),
            Err(err) => {
                eprintln!("naoi-server: version store unavailable: {err:#}");
                None
            }
        };
        let watcher = match WorkspaceWatcher::new(&root, ignore_patterns.clone()) {
            Ok(w) => Some(w),
            Err(err) => {
                eprintln!("naoi-server: file watcher unavailable: {err:#}");
                None
            }
        };
        let storage_mode = versions
            .as_ref()
            .map(|v| v.storage_mode())
            .unwrap_or(StorageMode::BareAppData);
        let response = Response::Opened {
            root: root.to_string_lossy().replace('\\', "/"),
            index: index.clone(),
            storage_mode,
        };
        self.opened = Some(OpenedFolder {
            root,
            index,
            versions,
            watcher,
            ignore_patterns,
        });
        Ok(response)
    }

    fn handle_version(&mut self, req: VersionRequest) -> Result<Response> {
        let o = self.opened_mut()?;
        let root = o.root.clone();
        let watcher_save = |o: &OpenedFolder, rel: &str, content: &str| {
            if let Some(w) = &o.watcher {
                w.record_self_save(&normalize_rel_path(Path::new(rel)), content);
            }
        };
        if let VersionRequest::RestoreVersion {
            rel,
            version_id,
            current_content,
            write_to_disk,
        } = &req
        {
            check_rel(rel)?;
            let restored = o
                .versions
                .as_mut()
                .ok_or_else(version_unavailable)?
                .restore_version(rel, version_id, current_content, false)?;
            if *write_to_disk {
                watcher_save(o, rel, &restored);
                atomic_write(&root.join(rel_to_path(rel)), restored.as_bytes())?;
            }
            return Ok(Response::Text(restored));
        }
        let v = o.versions.as_mut().ok_or_else(version_unavailable)?;
        Ok(match req {
            VersionRequest::StorageMode => Response::StorageMode(v.storage_mode()),
            VersionRequest::ListLocalBranches => Response::Strings(v.list_local_branches()?),
            VersionRequest::RecordEditActivity { rel, content } => {
                check_rel(&rel)?;
                Response::OptEntry(v.record_edit_activity(&rel, &content)?)
            }
            VersionRequest::HasPendingEdit { rel } => {
                check_rel(&rel)?;
                Response::Bool(v.has_pending_edit(&rel))
            }
            VersionRequest::FlushIdleSnapshots => Response::Entries(v.flush_idle_snapshots()?),
            VersionRequest::FlushSnapshotNow {
                rel,
                content,
                trigger,
            } => {
                check_rel(&rel)?;
                Response::OptEntry(v.flush_snapshot_now(&rel, &content, trigger)?)
            }
            VersionRequest::FlushAllPending => Response::Entries(v.flush_all_pending()?),
            VersionRequest::TagVersion {
                rel,
                content,
                tag_name,
            } => {
                check_rel(&rel)?;
                Response::Entry(v.tag_version(&rel, &content, &tag_name)?)
            }
            VersionRequest::ArticleTimeline { rel } => {
                check_rel(&rel)?;
                Response::Entries(v.article_timeline(&rel)?)
            }
            VersionRequest::ReadVersionContent { version_id, rel } => {
                check_rel(&rel)?;
                Response::Text(v.read_version_content(&version_id, &rel)?)
            }
            VersionRequest::RestoreVersion { .. } => unreachable!("handled above"),
            VersionRequest::LatestTaggedContent { rel } => {
                check_rel(&rel)?;
                Response::OptText(v.latest_tagged_content(&rel)?)
            }
            VersionRequest::PruneSnapshots => Response::Count(v.prune_snapshots()?),
            VersionRequest::RecordRename { old_rel, new_rel } => {
                check_rel(&old_rel)?;
                check_rel(&new_rel)?;
                v.record_rename(&old_rel, &new_rel)?;
                Response::Unit
            }
            VersionRequest::CommitArticleToGit { rel, message } => {
                check_rel(&rel)?;
                Response::Entry(v.commit_article_to_git(&rel, message.as_deref())?)
            }
        })
    }
}

impl OpenedFolder {
    fn abs(&self, rel: &str) -> Result<PathBuf> {
        check_rel(rel)?;
        Ok(self.root.join(rel_to_path(rel)))
    }

    fn resolve_read_path(&self, path: &str) -> Result<PathBuf> {
        let candidate = Path::new(path);
        if !candidate.is_absolute() {
            return self.abs(path);
        }
        let canonical = fs::canonicalize(candidate)
            .with_context(|| format!("cannot read {path}"))?;
        if canonical.starts_with(&self.root) {
            return Ok(canonical);
        }
        let is_image = canonical
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
        if is_image {
            Ok(canonical)
        } else {
            bail!("path is outside the opened folder: {path}")
        }
    }
}

fn version_unavailable() -> anyhow::Error {
    anyhow!("version store is not available for this folder")
}

fn rel_to_path(rel: &str) -> PathBuf {
    rel.split('/').filter(|s| !s.is_empty() && *s != ".").collect()
}

/// Rejects empty, absolute and parent directory relative paths.
pub fn check_rel(rel: &str) -> Result<()> {
    if rel.is_empty() {
        bail!("empty path");
    }
    if rel.starts_with('/') || rel.starts_with('\\') || rel.contains('\0') {
        bail!("absolute paths are not allowed: {rel}");
    }
    if rel.as_bytes().get(1) == Some(&b':') && rel.as_bytes()[0].is_ascii_alphabetic() {
        bail!("absolute paths are not allowed: {rel}");
    }
    for part in rel.split(['/', '\\']) {
        if part == ".." {
            bail!("path leaves the folder: {rel}");
        }
    }
    for comp in Path::new(rel).components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => bail!("path leaves the folder: {rel}"),
        }
    }
    Ok(())
}

fn read_text(abs: &Path) -> Result<String> {
    fs::read_to_string(abs).with_context(|| format!("cannot read {}", abs.display()))
}

fn expand_path(path: &str) -> Result<PathBuf> {
    let home = || dirs::home_dir().ok_or_else(|| anyhow!("home directory is unknown"));
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return home();
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        return Ok(home()?.join(rest));
    }
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        Ok(p)
    } else {
        Ok(home()?.join(p))
    }
}

fn list_dir(path: &str) -> Result<Response> {
    let dir = expand_path(path)?;
    let mut out = Vec::new();
    for entry in fs::read_dir(&dir).with_context(|| format!("cannot list {}", dir.display()))? {
        let Ok(entry) = entry else { continue };
        let is_dir = entry.path().is_dir();
        out.push(DirEntryInfo {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir,
        });
        if out.len() >= MAX_LIST_ENTRIES {
            break;
        }
    }
    out.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
    Ok(Response::DirListing(out))
}

/// Runs the server loop until the input ends. `dirs` locate the index cache and version data.
pub fn serve<R, W>(mut input: R, output: W, dirs: AppDirs) -> Result<()>
where
    R: Read,
    W: Write + Send + 'static,
{
    let handler = Arc::new(Mutex::new(Handler::new(dirs)));
    let out = Arc::new(Mutex::new(output));
    let stop = Arc::new(AtomicBool::new(false));

    let forwarder = {
        let handler = Arc::clone(&handler);
        let out = Arc::clone(&out);
        let stop = Arc::clone(&stop);
        thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                let event = handler.lock().ok().and_then(|mut h| h.poll_event());
                match event {
                    Some(ev) => {
                        let Ok(mut w) = out.lock() else { break };
                        if write_frame(&mut *w, &ServerMessage::Event(ev)).is_err() {
                            break;
                        }
                    }
                    None => thread::sleep(EVENT_POLL_INTERVAL),
                }
            }
        })
    };

    let result = (|| -> Result<()> {
        while let Some(msg) = read_frame::<_, ClientMessage>(&mut input)? {
            let ClientMessage::Request { id, req } = msg;
            let result = {
                let mut h = handler.lock().map_err(|_| anyhow!("handler lock poisoned"))?;
                h.handle(req).map_err(|e| format!("{e:#}"))
            };
            let mut w = out.lock().map_err(|_| anyhow!("output lock poisoned"))?;
            write_frame(&mut *w, &ServerMessage::Response { id, result })?;
        }
        Ok(())
    })();

    stop.store(true, Ordering::Release);
    let _ = forwarder.join();
    if let Ok(mut h) = handler.lock() {
        h.finish();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_rel_rules() {
        assert!(check_rel("a/b.md").is_ok());
        assert!(check_rel("./a.md").is_ok());
        assert!(check_rel("").is_err());
        assert!(check_rel("/etc/passwd").is_err());
        assert!(check_rel("../x").is_err());
        assert!(check_rel("a/../../x").is_err());
        assert!(check_rel("a\\..\\x").is_err());
        assert!(check_rel("C:/x").is_err());
    }
}
