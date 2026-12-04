use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use gix::bstr::ByteSlice;
use gix::date::parse::TimeBuf;
use gix::object::tree::EntryKind;
use gix::refs::FullName;
use gix::refs::transaction::{Change, LogChange, PreviousValue, RefEdit, RefLog};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use naoi_md::{ExtractContext, extract_meta};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::AppDirs;
use crate::workspace::{atomic_write, current_epoch_secs, folder_hash, normalize_rel_path};

pub const IDLE_SNAPSHOT_SECS: i64 = 300;
pub const SNAPSHOT_REF: &str = "refs/naoi/snapshots";
pub const TAG_REF_PREFIX: &str = "refs/tags/naoi/";
const VERSION_INDEX_SCHEMA_VERSION: u32 = 1;
const SECONDS_PER_HOUR: i64 = 3600;
const SECONDS_PER_DAY: i64 = 86_400;
const SEVEN_DAYS_SECS: i64 = 7 * SECONDS_PER_DAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StorageMode {
    GitRepo,
    BareAppData,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SnapshotTrigger {
    Idle,
    ArticleSwitch,
    AppClose,
    Tag,
    PreRestore,
    Restore,
    Manual,
}

impl SnapshotTrigger {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::ArticleSwitch => "switch",
            Self::AppClose => "close",
            Self::Tag => "tag",
            Self::PreRestore => "pre-restore",
            Self::Restore => "restore",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VersionKind {
    Auto,
    Tagged,
    Commit,
}

impl VersionKind {
    /// Returns the approved Chinese display label for this record type.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Auto => "自动",
            Self::Tagged => "标记",
            Self::Commit => "提交",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimelineGroup {
    Today,
    Yesterday,
    Earlier,
}

impl TimelineGroup {
    /// Returns the approved Chinese group header label.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Today => "今天",
            Self::Yesterday => "昨天",
            Self::Earlier => "更早",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionEntry {
    pub version_id: String,
    pub kind: VersionKind,
    pub timestamp_secs: i64,
    pub rel_path: String,
    pub tree_rel_path: String,
    pub tag_name: Option<String>,
    pub message: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineSection {
    pub group: TimelineGroup,
    pub label: &'static str,
    pub entries: Vec<VersionEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct IndexedVersion {
    version_id: String,
    kind: VersionKind,
    timestamp_secs: i64,
    tree_rel_path: String,
    tree_repo_path: String,
    tag_name: Option<String>,
    tag_ref_name: Option<String>,
    message: String,
    author: String,
}

impl IndexedVersion {
    fn to_entry(&self, current_rel_path: &str) -> VersionEntry {
        VersionEntry {
            version_id: self.version_id.clone(),
            kind: self.kind,
            timestamp_secs: self.timestamp_secs,
            rel_path: current_rel_path.to_string(),
            tree_rel_path: self.tree_rel_path.clone(),
            tag_name: self.tag_name.clone(),
            message: self.message.clone(),
            author: self.author.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct VersionIndex {
    version: u32,
    folder: PathBuf,
    folder_hash: String,
    articles: HashMap<String, Vec<IndexedVersion>>,
    rename_history: HashMap<String, Vec<String>>,
    path_redirects: HashMap<String, String>,
    oid_aliases: HashMap<String, String>,
    last_indexed_head: Option<String>,
    git_commits: HashMap<String, Vec<IndexedVersion>>,
}

#[derive(Debug, Clone)]
struct PendingEdit {
    content: String,
    last_edit_at: i64,
}

/// Pure-Rust `gix` per-article version manager supporting both existing git
/// repositories (`refs/naoi/snapshots`) and non-git folders (bare repo under app data dir).
pub struct VersionStore {
    folder: PathBuf,
    folder_hash: String,
    dirs: AppDirs,
    storage_mode: StorageMode,
    repo_dir: PathBuf,
    repo_prefix: PathBuf,
    ts_repo: gix::ThreadSafeRepository,
    index: VersionIndex,
    pending: HashMap<String, PendingEdit>,
}

impl VersionStore {
    /// Opens or initializes the version repository and local per-article index for `folder`.
    pub fn open(folder: &Path, dirs: &AppDirs) -> Result<Self> {
        if !folder.is_dir() {
            bail!("workspace folder does not exist: {}", folder.display());
        }
        let canonical_folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
        let hash = folder_hash(&canonical_folder);

        let (storage_mode, repo_dir, repo_prefix, ts_repo) =
            open_or_init_backing_repo(&canonical_folder, &hash, dirs)?;

        let mut store = Self {
            folder: canonical_folder.clone(),
            folder_hash: hash.clone(),
            dirs: dirs.clone(),
            storage_mode,
            repo_dir,
            repo_prefix,
            ts_repo,
            index: VersionIndex {
                version: VERSION_INDEX_SCHEMA_VERSION,
                folder: canonical_folder,
                folder_hash: hash,
                ..Default::default()
            },
            pending: HashMap::new(),
        };

        if !store.try_load_index()? {
            store.rebuild_snapshot_index_from_repo()?;
        }
        store.sync_git_commits()?;
        Ok(store)
    }

    pub fn storage_mode(&self) -> StorageMode {
        self.storage_mode
    }

    pub fn repo_dir(&self) -> &Path {
        &self.repo_dir
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Lists local branch names under `refs/heads/` using pure Rust `gix`.
    pub fn list_local_branches(&self) -> Result<Vec<String>> {
        let repo = self.ts_repo.to_thread_local();
        let mut out = Vec::new();
        for item in repo.references()?.local_branches()? {
            let reference = item.map_err(|err| anyhow!("{err}"))?;
            out.push(reference.name().shorten().to_string());
        }
        out.sort();
        Ok(out)
    }

    /// Records active editing for `rel_path`, coalescing changes within the active session.
    /// If the previous pending edit has already been idle for at least `IDLE_SNAPSHOT_SECS`,
    /// that previous edit is finalized before recording the new activity.
    pub fn record_edit_activity(
        &mut self,
        rel_path: &str,
        content: &str,
    ) -> Result<Option<VersionEntry>> {
        self.record_edit_activity_at(rel_path, content, current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::record_edit_activity`].
    pub fn record_edit_activity_at(
        &mut self,
        rel_path: &str,
        content: &str,
        now_secs: i64,
    ) -> Result<Option<VersionEntry>> {
        let norm_rel = self.resolve_current_rel_path(rel_path);
        let mut finalized = None;
        if let Some(existing) = self.pending.get(&norm_rel)
            && now_secs.saturating_sub(existing.last_edit_at) >= IDLE_SNAPSHOT_SECS
        {
            let prev = self.pending.remove(&norm_rel).expect("checked above");
            finalized = self.create_snapshot_at(
                &norm_rel,
                &prev.content,
                SnapshotTrigger::Idle,
                prev.last_edit_at,
            )?;
        }

        self.pending.insert(
            norm_rel,
            PendingEdit {
                content: content.to_string(),
                last_edit_at: now_secs,
            },
        );
        Ok(finalized)
    }

    pub fn has_pending_edit(&self, rel_path: &str) -> bool {
        let norm_rel = self.resolve_current_rel_path(rel_path);
        self.pending.contains_key(&norm_rel)
    }

    /// Finalizes all pending edits that have been idle for at least `IDLE_SNAPSHOT_SECS`.
    pub fn flush_idle_snapshots(&mut self) -> Result<Vec<VersionEntry>> {
        self.flush_idle_snapshots_at(current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::flush_idle_snapshots`].
    pub fn flush_idle_snapshots_at(&mut self, now_secs: i64) -> Result<Vec<VersionEntry>> {
        let due_paths: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, edit)| now_secs.saturating_sub(edit.last_edit_at) >= IDLE_SNAPSHOT_SECS)
            .map(|(path, _)| path.clone())
            .collect();

        let mut created = Vec::new();
        for path in due_paths {
            if let Some(edit) = self.pending.remove(&path)
                && let Some(entry) = self.create_snapshot_at(
                    &path,
                    &edit.content,
                    SnapshotTrigger::Idle,
                    now_secs,
                )?
            {
                created.push(entry);
            }
        }
        Ok(created)
    }

    /// Immediately creates a snapshot for `rel_path` (e.g. on article switch, app close, or tag).
    pub fn flush_snapshot_now(
        &mut self,
        rel_path: &str,
        content: &str,
        trigger: SnapshotTrigger,
    ) -> Result<Option<VersionEntry>> {
        self.flush_snapshot_now_at(rel_path, content, trigger, current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::flush_snapshot_now`].
    pub fn flush_snapshot_now_at(
        &mut self,
        rel_path: &str,
        content: &str,
        trigger: SnapshotTrigger,
        now_secs: i64,
    ) -> Result<Option<VersionEntry>> {
        let norm_rel = self.resolve_current_rel_path(rel_path);
        self.pending.remove(&norm_rel);
        self.create_snapshot_at(&norm_rel, content, trigger, now_secs)
    }

    /// Flushes all pending edits across the workspace (used on app close).
    pub fn flush_all_pending(&mut self) -> Result<Vec<VersionEntry>> {
        self.flush_all_pending_at(current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::flush_all_pending`].
    pub fn flush_all_pending_at(&mut self, now_secs: i64) -> Result<Vec<VersionEntry>> {
        let drained: Vec<(String, PendingEdit)> = self.pending.drain().collect();
        let mut created = Vec::new();
        for (path, edit) in drained {
            if let Some(entry) = self.create_snapshot_at(
                &path,
                &edit.content,
                SnapshotTrigger::AppClose,
                now_secs,
            )? {
                created.push(entry);
            }
        }
        Ok(created)
    }

    /// Creates a snapshot if needed and attaches a git tag at
    /// `refs/tags/naoi/<sanitized_rel_path>/<tag_name>`.
    pub fn tag_version(
        &mut self,
        rel_path: &str,
        content: &str,
        tag_name: &str,
    ) -> Result<VersionEntry> {
        self.tag_version_at(rel_path, content, tag_name, current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::tag_version`].
    pub fn tag_version_at(
        &mut self,
        rel_path: &str,
        content: &str,
        tag_name: &str,
        now_secs: i64,
    ) -> Result<VersionEntry> {
        let valid_tag = validate_tag_name(tag_name)?;
        let norm_rel = self.resolve_current_rel_path(rel_path);
        self.pending.remove(&norm_rel);

        let sanitized_id = sanitize_article_tag_id(&norm_rel);
        let full_ref_name = format!("{TAG_REF_PREFIX}{sanitized_id}/{valid_tag}");
        let parsed_ref = FullName::try_from(full_ref_name.as_str())
            .with_context(|| format!("invalid tag reference path {full_ref_name}"))?;

        let repo = self.ts_repo.to_thread_local();
        if repo.try_find_reference(&full_ref_name)?.is_some() {
            bail!("tag already exists for this article: {valid_tag}");
        }

        // Reuse latest snapshot if its tree blob already matches `content`,
        // otherwise create a new snapshot commit first.
        let target_entry = self.ensure_snapshot_for_tag(&norm_rel, content, now_secs)?;
        let commit_oid = gix::ObjectId::from_hex(target_entry.version_id.as_bytes())
            .context("invalid snapshot commit id")?;

        let sig = default_signature(now_secs);
        let mut tbuf = TimeBuf::default();
        let sig_ref = sig.to_ref(&mut tbuf);

        repo.edit_references_as(
            Some(RefEdit {
                change: Change::Update {
                    log: LogChange {
                        mode: RefLog::AndReference,
                        force_create_reflog: false,
                        message: format!("tag {valid_tag}").into(),
                    },
                    expected: PreviousValue::MustNotExist,
                    new: gix::refs::Target::Object(commit_oid),
                },
                name: parsed_ref,
                deref: false,
            }),
            Some(sig_ref),
        )?;

        let tree_repo_path = self.to_repo_rel_path(&norm_rel);
        let entries = self.index.articles.entry(norm_rel.clone()).or_default();
        if let Some(existing) = entries
            .iter_mut()
            .find(|item| item.version_id == target_entry.version_id && item.tag_name.is_none())
        {
            existing.kind = VersionKind::Tagged;
            existing.tag_name = Some(valid_tag.clone());
            existing.tag_ref_name = Some(full_ref_name);
            existing.message = valid_tag;
            let result = existing.to_entry(&norm_rel);
            self.save_index()?;
            return Ok(result);
        }

        let tagged_record = IndexedVersion {
            version_id: target_entry.version_id.clone(),
            kind: VersionKind::Tagged,
            timestamp_secs: now_secs,
            tree_rel_path: target_entry.tree_rel_path,
            tree_repo_path,
            tag_name: Some(valid_tag.clone()),
            tag_ref_name: Some(full_ref_name),
            message: valid_tag,
            author: sig.name.to_string(),
        };
        entries.push(tagged_record.clone());
        self.save_index()?;
        Ok(tagged_record.to_entry(&norm_rel))
    }

    /// Returns the combined per-article timeline (Auto snapshots, Tagged versions, and git Commits),
    /// sorted newest-first.
    pub fn article_timeline(&mut self, rel_path: &str) -> Result<Vec<VersionEntry>> {
        self.sync_git_commits()?;
        let norm_rel = self.resolve_current_rel_path(rel_path);
        let mut combined = Vec::new();
        let mut seen_ids = HashSet::new();

        if let Some(list) = self.index.articles.get(&norm_rel) {
            for item in list {
                seen_ids.insert((item.version_id.clone(), item.tag_name.clone()));
                combined.push(item.to_entry(&norm_rel));
            }
        }

        if let Some(commits) = self.index.git_commits.get(&norm_rel) {
            for item in commits {
                if seen_ids.insert((item.version_id.clone(), item.tag_name.clone())) {
                    combined.push(item.to_entry(&norm_rel));
                }
            }
        }

        combined.sort_by(|a, b| {
            b.timestamp_secs
                .cmp(&a.timestamp_secs)
                .then_with(|| version_kind_rank(b.kind).cmp(&version_kind_rank(a.kind)))
                .then_with(|| b.version_id.cmp(&a.version_id))
        });

        Ok(combined)
    }

    /// Returns the article timeline grouped into `今天`, `昨天`, and `更早`.
    pub fn article_timeline_grouped(&mut self, rel_path: &str) -> Result<Vec<TimelineSection>> {
        self.article_timeline_grouped_at(rel_path, current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::article_timeline_grouped`].
    pub fn article_timeline_grouped_at(
        &mut self,
        rel_path: &str,
        now_secs: i64,
    ) -> Result<Vec<TimelineSection>> {
        let entries = self.article_timeline(rel_path)?;
        Ok(group_timeline_entries(&entries, now_secs))
    }

    /// Reads the UTF-8 article content from the commit tree of `version_id`.
    pub fn read_version_content(&self, version_id: &str, rel_path: &str) -> Result<String> {
        let norm_rel = self.resolve_current_rel_path(rel_path);
        let resolved_id = self.resolve_alias_oid(version_id);
        let oid = gix::ObjectId::from_hex(resolved_id.as_bytes())
            .with_context(|| format!("invalid version id: {version_id}"))?;

        let repo = self.ts_repo.to_thread_local();
        let commit = repo
            .find_commit(oid)
            .with_context(|| format!("version commit not found: {resolved_id}"))?;
        let tree = commit.tree()?;

        let mut candidate_paths = Vec::new();
        if let Some(found) = self.find_indexed_repo_path(&norm_rel, version_id, resolved_id) {
            candidate_paths.push(found);
        }
        candidate_paths.push(self.to_repo_rel_path(&norm_rel));
        let input_norm = normalize_rel_path(Path::new(rel_path));
        if input_norm != norm_rel {
            candidate_paths.push(self.to_repo_rel_path(&input_norm));
        }
        if let Some(prevs) = self.index.rename_history.get(&norm_rel) {
            for prev in prevs.iter().rev() {
                candidate_paths.push(self.to_repo_rel_path(prev));
            }
        }

        for candidate in candidate_paths {
            if let Some(entry) = tree.lookup_entry_by_path(&candidate)? {
                let blob = entry.object()?.try_into_blob()?;
                let text = String::from_utf8(blob.data.clone()).with_context(|| {
                    format!("article blob at {candidate} in {resolved_id} is not valid UTF-8")
                })?;
                return Ok(text);
            }
        }

        bail!("article {norm_rel} was not found in version {version_id}")
    }

    /// Restores `rel_path` to `version_id`.
    /// First snapshots `current_content` so the restore can be undone, then reads
    /// the target version content, records a restore snapshot, and optionally writes atomically to disk.
    pub fn restore_version(
        &mut self,
        rel_path: &str,
        version_id: &str,
        current_content: &str,
        write_to_disk: bool,
    ) -> Result<String> {
        self.restore_version_at(
            rel_path,
            version_id,
            current_content,
            write_to_disk,
            current_epoch_secs(),
        )
    }

    /// Deterministic timestamp variant of [`Self::restore_version`].
    pub fn restore_version_at(
        &mut self,
        rel_path: &str,
        version_id: &str,
        current_content: &str,
        write_to_disk: bool,
        now_secs: i64,
    ) -> Result<String> {
        let norm_rel = self.resolve_current_rel_path(rel_path);
        self.pending.remove(&norm_rel);

        self.create_snapshot_at(
            &norm_rel,
            current_content,
            SnapshotTrigger::PreRestore,
            now_secs,
        )?;

        let restored = self.read_version_content(version_id, &norm_rel)?;

        self.create_snapshot_at(
            &norm_rel,
            &restored,
            SnapshotTrigger::Restore,
            now_secs,
        )?;

        if write_to_disk {
            let abs_path = self.folder.join(&norm_rel);
            atomic_write(&abs_path, restored.as_bytes())?;
        }

        Ok(restored)
    }

    /// Returns the UTF-8 content of the most recent `Tagged` version of `rel_path`, if any.
    pub fn latest_tagged_content(&mut self, rel_path: &str) -> Result<Option<String>> {
        let norm_rel = self.resolve_current_rel_path(rel_path);
        let timeline = self.article_timeline(&norm_rel)?;
        let Some(latest_tag) = timeline.into_iter().find(|v| v.kind == VersionKind::Tagged) else {
            return Ok(None);
        };
        let content = self.read_version_content(&latest_tag.version_id, &norm_rel)?;
        Ok(Some(content))
    }

    /// Prunes old auto-snapshots according to the retention policy:
    /// - Keep all snapshots within the last 24 hours
    /// - Keep 1 snapshot per hour within 7 days
    /// - Keep 1 snapshot per day older than 7 days
    /// - Keep all tagged versions forever
    pub fn prune_snapshots(&mut self) -> Result<usize> {
        self.prune_snapshots_at(current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::prune_snapshots`].
    pub fn prune_snapshots_at(&mut self, now_secs: i64) -> Result<usize> {
        let mut kept_oids: HashSet<String> = HashSet::new();
        let mut pruned_count = 0usize;
        let mut retained_by_article: HashMap<String, Vec<IndexedVersion>> = HashMap::new();

        for (rel_path, list) in &self.index.articles {
            let mut sorted = list.clone();
            sorted.sort_by(|a, b| {
                b.timestamp_secs
                    .cmp(&a.timestamp_secs)
                    .then_with(|| version_kind_rank(b.kind).cmp(&version_kind_rank(a.kind)))
            });

            let mut kept_for_article = Vec::new();
            let mut seen_hours: HashSet<i64> = HashSet::new();
            let mut seen_days: HashSet<i64> = HashSet::new();

            for item in sorted {
                if item.kind == VersionKind::Tagged || item.tag_name.is_some() {
                    kept_oids.insert(item.version_id.clone());
                    kept_for_article.push(item);
                    continue;
                }

                let age = now_secs.saturating_sub(item.timestamp_secs);
                let keep = if age < SECONDS_PER_DAY {
                    true
                } else if age < SEVEN_DAYS_SECS {
                    let hour_bucket = item.timestamp_secs.div_euclid(SECONDS_PER_HOUR);
                    seen_hours.insert(hour_bucket)
                } else {
                    let day_bucket = item.timestamp_secs.div_euclid(SECONDS_PER_DAY);
                    seen_days.insert(day_bucket)
                };

                if keep {
                    kept_oids.insert(item.version_id.clone());
                    kept_for_article.push(item);
                } else {
                    pruned_count += 1;
                }
            }

            retained_by_article.insert(rel_path.clone(), kept_for_article);
        }

        if pruned_count == 0 {
            return Ok(0);
        }

        self.index.articles = retained_by_article;
        self.rewrite_snapshot_chain(&kept_oids, now_secs)?;
        self.save_index()?;
        Ok(pruned_count)
    }

    /// Updates the local version index when an article is renamed or moved from
    /// `old_rel_path` to `new_rel_path` without writing any IDs into the file.
    pub fn record_rename(&mut self, old_rel_path: &str, new_rel_path: &str) -> Result<()> {
        let old_norm = normalize_rel_path(Path::new(old_rel_path));
        let new_norm = normalize_rel_path(Path::new(new_rel_path));
        if old_norm == new_norm || old_norm.is_empty() || new_norm.is_empty() {
            return Ok(());
        }

        if let Some(old_entries) = self.index.articles.remove(&old_norm) {
            let target = self.index.articles.entry(new_norm.clone()).or_default();
            target.extend(old_entries);
        }
        if let Some(old_commits) = self.index.git_commits.remove(&old_norm) {
            let target = self.index.git_commits.entry(new_norm.clone()).or_default();
            target.extend(old_commits);
        }
        if let Some(pending) = self.pending.remove(&old_norm) {
            self.pending.entry(new_norm.clone()).or_insert(pending);
        }

        let mut prevs = self
            .index
            .rename_history
            .remove(&old_norm)
            .unwrap_or_default();
        if !prevs.contains(&old_norm) {
            prevs.push(old_norm.clone());
        }
        let target_prevs = self
            .index
            .rename_history
            .entry(new_norm.clone())
            .or_default();
        for p in prevs {
            if !target_prevs.contains(&p) {
                target_prevs.push(p);
            }
        }

        for val in self.index.path_redirects.values_mut() {
            if *val == old_norm {
                *val = new_norm.clone();
            }
        }
        self.index.path_redirects.insert(old_norm, new_norm);
        self.save_index()
    }

    /// When the opened folder is inside a git repository, stages ONLY `rel_path`
    /// and creates a normal commit on the current HEAD branch.
    /// Defaults to `"更新：<title>"` when `message_opt` is `None` or empty.
    pub fn commit_article_to_git(
        &mut self,
        rel_path: &str,
        message_opt: Option<&str>,
    ) -> Result<VersionEntry> {
        self.commit_article_to_git_at(rel_path, message_opt, current_epoch_secs())
    }

    /// Deterministic timestamp variant of [`Self::commit_article_to_git`].
    pub fn commit_article_to_git_at(
        &mut self,
        rel_path: &str,
        message_opt: Option<&str>,
        now_secs: i64,
    ) -> Result<VersionEntry> {
        if self.storage_mode != StorageMode::GitRepo {
            bail!("opened folder is not a git repository");
        }

        let norm_rel = self.resolve_current_rel_path(rel_path);
        let abs_path = self.folder.join(&norm_rel);
        if !abs_path.is_file() {
            bail!("article file does not exist: {}", abs_path.display());
        }

        let bytes = fs::read(&abs_path)
            .with_context(|| format!("failed to read article {}", abs_path.display()))?;
        let text = String::from_utf8_lossy(&bytes);
        let message = match message_opt.map(str::trim).filter(|m| !m.is_empty()) {
            Some(custom) => custom.to_string(),
            None => {
                let file_name = abs_path.file_name().and_then(|s| s.to_str());
                let meta = extract_meta(
                    &text,
                    &ExtractContext {
                        file_name,
                        modified_time: None,
                    },
                );
                let title = meta.title.unwrap_or_else(|| {
                    abs_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&norm_rel)
                        .to_string()
                });
                format!("更新：{title}")
            }
        };

        let repo_rel = self.to_repo_rel_path(&norm_rel);
        let repo = self.ts_repo.to_thread_local();
        let blob_id = repo.write_blob(&bytes)?.detach();

        let mut head = repo.head()?;
        let (base_tree_id, parents): (gix::ObjectId, Vec<gix::ObjectId>) = if head.is_unborn() {
            (repo.empty_tree().id, Vec::new())
        } else {
            let head_commit = head.peel_to_commit()?;
            (
                head_commit.tree_id()?.detach(),
                vec![head_commit.id],
            )
        };

        let mut editor = repo.edit_tree(base_tree_id)?;
        editor.upsert(repo_rel.as_str(), EntryKind::Blob, blob_id)?;
        let new_tree_id = editor.write()?.detach();

        let (author_sig, committer_sig) = resolve_repo_signatures(&repo, now_secs);
        let mut a_buf = TimeBuf::default();
        let mut c_buf = TimeBuf::default();
        let author_ref = author_sig.to_ref(&mut a_buf);
        let committer_ref = committer_sig.to_ref(&mut c_buf);

        let commit_id = repo
            .commit_as(
                committer_ref,
                author_ref,
                "HEAD",
                &message,
                new_tree_id,
                parents,
            )?
            .detach();

        // Update only `repo_rel` in the git index so other working-tree files stay untouched.
        let mut index = repo.index_or_load_from_head_or_empty()?.into_owned();
        let fs_meta = gix::index::fs::Metadata::from_path_no_follow(&abs_path)
            .with_context(|| format!("failed to stat {}", abs_path.display()))?;
        let stat = gix::index::entry::Stat::from_fs(&fs_meta)
            .unwrap_or_default();

        if let Some(idx) = index.entry_index_by_path_and_stage(
            repo_rel.as_str().into(),
            gix::index::entry::Stage::Unconflicted,
        ) {
            let entry = &mut index.entries_mut()[idx];
            entry.id = blob_id;
            entry.stat = stat;
            entry.mode = gix::index::entry::Mode::FILE;
            entry.flags.remove(gix::index::entry::Flags::ASSUME_VALID);
        } else {
            index.dangerously_push_entry(
                stat,
                blob_id,
                gix::index::entry::Flags::empty(),
                gix::index::entry::Mode::FILE,
                repo_rel.as_str().into(),
            );
            index.sort_entries();
        }
        index.write(
            gix::index::write::Options::default(),
            Default::default(),
        )?;

        self.sync_git_commits()?;

        Ok(VersionEntry {
            version_id: commit_id.to_string(),
            kind: VersionKind::Commit,
            timestamp_secs: now_secs,
            rel_path: norm_rel.clone(),
            tree_rel_path: norm_rel,
            tag_name: None,
            message,
            author: author_sig.name.to_string(),
        })
    }

    fn resolve_current_rel_path(&self, rel_path: &str) -> String {
        let norm = normalize_rel_path(Path::new(rel_path));
        self.index
            .path_redirects
            .get(&norm)
            .cloned()
            .unwrap_or(norm)
    }

    fn to_repo_rel_path(&self, norm_rel: &str) -> String {
        if self.repo_prefix.as_os_str().is_empty() {
            norm_rel.to_string()
        } else {
            normalize_rel_path(&self.repo_prefix.join(norm_rel))
        }
    }

    fn repo_path_to_folder_rel(&self, repo_path: &str) -> Option<String> {
        if self.repo_prefix.as_os_str().is_empty() {
            return Some(repo_path.to_string());
        }
        let prefix = normalize_rel_path(&self.repo_prefix);
        if prefix.is_empty() {
            return Some(repo_path.to_string());
        }
        let with_slash = format!("{prefix}/");
        repo_path.strip_prefix(&with_slash).map(ToOwned::to_owned)
    }

    fn resolve_alias_oid<'a>(&'a self, version_id: &'a str) -> &'a str {
        let mut cur = version_id;
        let mut hops = 0;
        while let Some(next) = self.index.oid_aliases.get(cur) {
            cur = next.as_str();
            hops += 1;
            if hops > 32 {
                break;
            }
        }
        cur
    }

    fn find_indexed_repo_path(
        &self,
        norm_rel: &str,
        version_id: &str,
        resolved_id: &str,
    ) -> Option<String> {
        if let Some(list) = self.index.articles.get(norm_rel) {
            for item in list {
                if item.version_id == version_id || item.version_id == resolved_id {
                    return Some(item.tree_repo_path.clone());
                }
            }
        }
        if let Some(list) = self.index.git_commits.get(norm_rel) {
            for item in list {
                if item.version_id == version_id || item.version_id == resolved_id {
                    return Some(item.tree_repo_path.clone());
                }
            }
        }
        None
    }

    fn create_snapshot_at(
        &mut self,
        norm_rel: &str,
        content: &str,
        trigger: SnapshotTrigger,
        now_secs: i64,
    ) -> Result<Option<VersionEntry>> {
        let repo = self.ts_repo.to_thread_local();
        let repo_rel = self.to_repo_rel_path(norm_rel);
        let blob_id = repo.write_blob(content.as_bytes())?.detach();

        let (parent_id, base_tree_id) = match repo.try_find_reference(SNAPSHOT_REF)? {
            Some(mut reference) => {
                let parent_commit = reference.peel_to_commit()?;
                (
                    Some(parent_commit.id),
                    parent_commit.tree_id()?.detach(),
                )
            }
            None => (None, repo.empty_tree().id),
        };

        // Skip creating a redundant snapshot if this article already matches `base_tree_id`
        // and already has an entry in the article's snapshot index.
        let base_tree = repo.find_tree(base_tree_id)?;
        if let Some(existing_entry) = base_tree.lookup_entry_by_path(&repo_rel)?
            && existing_entry.oid() == blob_id
            && let Some(latest) = self
                .index
                .articles
                .get(norm_rel)
                .and_then(|list| list.iter().max_by_key(|v| v.timestamp_secs))
        {
            return Ok(Some(latest.to_entry(norm_rel)));
        }

        let mut editor = repo.edit_tree(base_tree_id)?;
        editor.upsert(repo_rel.as_str(), EntryKind::Blob, blob_id)?;
        let new_tree_id = editor.write()?.detach();

        let sig = default_signature(now_secs);
        let mut tbuf = TimeBuf::default();
        let sig_ref = sig.to_ref(&mut tbuf);

        let title_msg = format!(
            "快照：{norm_rel}\n\nnaoi-path: {norm_rel}\nnaoi-trigger: {}",
            trigger.as_str()
        );
        let parents: Vec<gix::ObjectId> = parent_id.into_iter().collect();
        let commit_id = repo
            .commit_as(
                sig_ref,
                sig_ref,
                SNAPSHOT_REF,
                &title_msg,
                new_tree_id,
                parents,
            )?
            .detach();

        let display_msg = match trigger {
            SnapshotTrigger::PreRestore => "恢复前备份".to_string(),
            SnapshotTrigger::Restore => "恢复版本".to_string(),
            _ => "自动快照".to_string(),
        };

        let record = IndexedVersion {
            version_id: commit_id.to_string(),
            kind: VersionKind::Auto,
            timestamp_secs: now_secs,
            tree_rel_path: norm_rel.to_string(),
            tree_repo_path: repo_rel,
            tag_name: None,
            tag_ref_name: None,
            message: display_msg,
            author: sig.name.to_string(),
        };

        self.index
            .articles
            .entry(norm_rel.to_string())
            .or_default()
            .push(record.clone());
        self.save_index()?;

        Ok(Some(record.to_entry(norm_rel)))
    }

    fn ensure_snapshot_for_tag(
        &mut self,
        norm_rel: &str,
        content: &str,
        now_secs: i64,
    ) -> Result<VersionEntry> {
        if let Some(entry) =
            self.create_snapshot_at(norm_rel, content, SnapshotTrigger::Tag, now_secs)?
        {
            return Ok(entry);
        }
        bail!("failed to create snapshot for tagging {norm_rel}")
    }

    fn rewrite_snapshot_chain(
        &mut self,
        kept_oids: &HashSet<String>,
        now_secs: i64,
    ) -> Result<()> {
        let repo = self.ts_repo.to_thread_local();
        let Some(mut snap_ref) = repo.try_find_reference(SNAPSHOT_REF)? else {
            return Ok(());
        };
        let tip_commit = snap_ref.peel_to_commit()?;

        // Collect all commits along `refs/naoi/snapshots` from newest to oldest, then reverse.
        let mut chain = Vec::new();
        let mut cursor = Some(tip_commit);
        let mut visited = HashSet::new();
        while let Some(commit) = cursor {
            let oid = commit.id;
            if !visited.insert(oid) {
                break;
            }
            let parent = commit.parent_ids().next().map(|id| id.object()).transpose()?;
            chain.push(commit);
            cursor = parent.map(|obj| obj.into_commit());
        }
        chain.reverse();

        // Map commit OID -> target tree_repo_paths kept in that commit.
        let mut paths_per_oid: HashMap<String, Vec<String>> = HashMap::new();
        for list in self.index.articles.values() {
            for item in list {
                paths_per_oid
                    .entry(item.version_id.clone())
                    .or_default()
                    .push(item.tree_repo_path.clone());
            }
        }

        let mut running_parent: Option<gix::ObjectId> = None;
        let mut running_tree_id = repo.empty_tree().id;
        let mut oid_map: HashMap<String, String> = HashMap::new();

        for old_commit in chain {
            let old_oid_str = old_commit.id.to_string();
            if !kept_oids.contains(&old_oid_str) {
                continue;
            }

            let old_tree = old_commit.tree()?;
            let mut editor = repo.edit_tree(running_tree_id)?;
            if let Some(target_paths) = paths_per_oid.get(&old_oid_str) {
                for repo_path in target_paths {
                    if let Some(entry) = old_tree.lookup_entry_by_path(repo_path)? {
                        editor.upsert(
                            repo_path.as_str(),
                            EntryKind::Blob,
                            entry.object_id(),
                        )?;
                    }
                }
            }
            let new_tree_id = editor.write()?.detach();

            let decoded = old_commit.decode()?;
            let author_sig = decoded.author()?.to_owned()?;
            let committer_sig = decoded.committer()?.to_owned()?;
            let msg = decoded.message.to_str_lossy().into_owned();
            let mut a_buf = TimeBuf::default();
            let mut c_buf = TimeBuf::default();
            let new_oid = repo
                .new_commit_as(
                    committer_sig.to_ref(&mut c_buf),
                    author_sig.to_ref(&mut a_buf),
                    &msg,
                    new_tree_id,
                    running_parent,
                )?
                .id;

            oid_map.insert(old_oid_str.clone(), new_oid.to_string());
            running_parent = Some(new_oid);
            running_tree_id = new_tree_id;
        }

        // Update existing aliases and insert new mappings.
        for val in self.index.oid_aliases.values_mut() {
            if let Some(remapped) = oid_map.get(val.as_str()) {
                *val = remapped.clone();
            }
        }
        for (old_id, new_id) in &oid_map {
            self.index.oid_aliases.insert(old_id.clone(), new_id.clone());
        }

        // Update index entries and tag refs to point to the rewritten commits.
        let sig = default_signature(now_secs);
        let mut tbuf = TimeBuf::default();
        let sig_ref = sig.to_ref(&mut tbuf);

        for list in self.index.articles.values_mut() {
            for item in list.iter_mut() {
                if let Some(new_id_str) = oid_map.get(&item.version_id) {
                    item.version_id = new_id_str.clone();
                    if let Some(tag_ref_name) = &item.tag_ref_name
                        && let Ok(parsed_tag) = FullName::try_from(tag_ref_name.as_str())
                        && let Ok(new_oid) = gix::ObjectId::from_hex(new_id_str.as_bytes())
                    {
                        let _ = repo.edit_references_as(
                            Some(RefEdit {
                                change: Change::Update {
                                    log: LogChange {
                                        mode: RefLog::AndReference,
                                        force_create_reflog: false,
                                        message: "naoi prune".into(),
                                    },
                                    expected: PreviousValue::Any,
                                    new: gix::refs::Target::Object(new_oid),
                                },
                                name: parsed_tag,
                                deref: false,
                            }),
                            Some(sig_ref),
                        );
                    }
                }
            }
        }

        let snap_full = FullName::try_from(SNAPSHOT_REF)?;
        match running_parent {
            Some(new_tip) => {
                repo.edit_references_as(
                    Some(RefEdit {
                        change: Change::Update {
                            log: LogChange {
                                mode: RefLog::AndReference,
                                force_create_reflog: false,
                                message: "naoi prune".into(),
                            },
                            expected: PreviousValue::Any,
                            new: gix::refs::Target::Object(new_tip),
                        },
                        name: snap_full,
                        deref: false,
                    }),
                    Some(sig_ref),
                )?;
            }
            None => {
                if let Some(r) = repo.try_find_reference(SNAPSHOT_REF)? {
                    r.delete()?;
                }
            }
        }

        Ok(())
    }

    fn try_load_index(&mut self) -> Result<bool> {
        let path = self.dirs.versions_file(&self.folder_hash);
        if !path.is_file() {
            return Ok(false);
        }
        let raw = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(_) => return Ok(false),
        };
        let parsed: VersionIndex = match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(_) => return Ok(false),
        };
        if parsed.version != VERSION_INDEX_SCHEMA_VERSION || parsed.folder_hash != self.folder_hash
        {
            return Ok(false);
        }
        self.index = parsed;
        Ok(true)
    }

    fn save_index(&self) -> Result<()> {
        let path = self.dirs.versions_file(&self.folder_hash);
        let json = serde_json::to_vec_pretty(&self.index)
            .context("failed to serialize per-article version index")?;
        atomic_write(&path, &json)
    }

    fn rebuild_snapshot_index_from_repo(&mut self) -> Result<()> {
        let repo = self.ts_repo.to_thread_local();
        self.index.articles.clear();

        // Map peeled commit OID -> (tag_name, tag_ref_name)
        let mut tags_by_oid: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for item in repo.references()?.prefixed(TAG_REF_PREFIX)? {
            let mut reference = item.map_err(|err| anyhow!("{err}"))?;
            let ref_name = reference.name().as_bstr().to_string();
            let tag_name = ref_name
                .rsplit('/')
                .next()
                .unwrap_or(&ref_name)
                .to_string();
            if let Ok(target_id) = reference.peel_to_id() {
                tags_by_oid
                    .entry(target_id.to_string())
                    .or_default()
                    .push((tag_name, ref_name));
            }
        }

        if let Some(mut snap_ref) = repo.try_find_reference(SNAPSHOT_REF)? {
            let tip_commit = snap_ref.peel_to_commit()?;
            let mut cursor = Some(tip_commit);
            let mut visited = HashSet::new();

            while let Some(commit) = cursor {
                let oid = commit.id;
                if !visited.insert(oid) {
                    break;
                }
                let oid_str = oid.to_string();
                let msg_raw = commit.message_raw_sloppy().to_str_lossy().into_owned();
                let timestamp_secs = commit.time().map(|t| t.seconds).unwrap_or(0);
                let author = commit
                    .author()
                    .map(|a| a.name.to_str_lossy().into_owned())
                    .unwrap_or_else(|_| "NAoi".to_string());

                let parent = commit.parent_ids().next().map(|id| id.object()).transpose()?;

                if let Some(norm_rel) = parse_naoi_path_from_message(&msg_raw) {
                    let repo_rel = self.to_repo_rel_path(&norm_rel);
                    if let Some(tag_list) = tags_by_oid.get(&oid_str) {
                        for (tag_name, tag_ref_name) in tag_list {
                            self.index
                                .articles
                                .entry(norm_rel.clone())
                                .or_default()
                                .push(IndexedVersion {
                                    version_id: oid_str.clone(),
                                    kind: VersionKind::Tagged,
                                    timestamp_secs,
                                    tree_rel_path: norm_rel.clone(),
                                    tree_repo_path: repo_rel.clone(),
                                    tag_name: Some(tag_name.clone()),
                                    tag_ref_name: Some(tag_ref_name.clone()),
                                    message: tag_name.clone(),
                                    author: author.clone(),
                                });
                        }
                    } else {
                        self.index
                            .articles
                            .entry(norm_rel.clone())
                            .or_default()
                            .push(IndexedVersion {
                                version_id: oid_str,
                                kind: VersionKind::Auto,
                                timestamp_secs,
                                tree_rel_path: norm_rel.clone(),
                                tree_repo_path: repo_rel,
                                tag_name: None,
                                tag_ref_name: None,
                                message: "自动快照".to_string(),
                                author,
                            });
                    }
                }

                cursor = parent.map(|obj| obj.into_commit());
            }
        }

        self.save_index()
    }

    fn sync_git_commits(&mut self) -> Result<()> {
        if self.storage_mode != StorageMode::GitRepo {
            return Ok(());
        }

        let repo = self.ts_repo.to_thread_local();
        let head = repo.head()?;
        let Some(head_id) = head.id() else {
            if self.index.last_indexed_head.is_some() || !self.index.git_commits.is_empty() {
                self.index.last_indexed_head = None;
                self.index.git_commits.clear();
                self.save_index()?;
            }
            return Ok(());
        };
        let head_oid = head_id.detach();
        let head_hex = head_oid.to_string();
        if self.index.last_indexed_head.as_deref() == Some(head_hex.as_str()) {
            return Ok(());
        }

        let mut git_commits: HashMap<String, Vec<IndexedVersion>> = HashMap::new();
        let mut active_aliases: HashMap<String, String> = HashMap::new();
        let mut detected_renames: Vec<(String, String)> = Vec::new();
        let mut resource_cache = repo.diff_resource_cache_for_tree_diff()?;
        let empty_tree = repo.empty_tree();

        // Walk first-parent history newest -> oldest so renames map backward cleanly.
        let mut cursor = Some(repo.find_commit(head_oid)?);
        let mut visited = HashSet::new();

        while let Some(commit) = cursor {
            let oid = commit.id;
            if !visited.insert(oid) {
                break;
            }
            let commit_tree = commit.tree()?;
            let parent_commit = commit
                .parent_ids()
                .next()
                .map(|id| id.object())
                .transpose()?
                .map(|obj| obj.into_commit());
            let parent_tree = match &parent_commit {
                Some(p) => p.tree()?,
                None => empty_tree.clone(),
            };

            let timestamp_secs = commit.time().map(|t| t.seconds).unwrap_or(0);
            let summary = commit
                .message()
                .map(|m| m.title.to_str_lossy().into_owned())
                .unwrap_or_default();
            let author = commit
                .author()
                .map(|a| a.name.to_str_lossy().into_owned())
                .unwrap_or_default();
            let oid_str = oid.to_string();

            let mut platform = parent_tree.changes()?;
            platform.options(|opts| {
                opts.track_path();
                opts.track_rewrites(Some(gix::diff::Rewrites::default()));
            });

            platform.for_each_to_obtain_tree_with_cache(
                &commit_tree,
                &mut resource_cache,
                |change| -> Result<gix::object::tree::diff::Action, gix::Error> {
                    use gix::object::tree::diff::Change as TreeChange;
                    match change {
                        TreeChange::Addition { location, .. }
                        | TreeChange::Modification { location, .. } => {
                            let repo_loc = location.to_str_lossy().into_owned();
                            if is_markdown_rel_str(&repo_loc) {
                                let current_repo = active_aliases
                                    .get(&repo_loc)
                                    .cloned()
                                    .unwrap_or_else(|| repo_loc.clone());
                                if let Some(curr_folder_rel) =
                                    self.repo_path_to_folder_rel(&current_repo)
                                {
                                    let tree_folder_rel = self
                                        .repo_path_to_folder_rel(&repo_loc)
                                        .unwrap_or_else(|| repo_loc.clone());
                                    git_commits.entry(curr_folder_rel).or_default().push(
                                        IndexedVersion {
                                            version_id: oid_str.clone(),
                                            kind: VersionKind::Commit,
                                            timestamp_secs,
                                            tree_rel_path: tree_folder_rel,
                                            tree_repo_path: repo_loc,
                                            tag_name: None,
                                            tag_ref_name: None,
                                            message: summary.clone(),
                                            author: author.clone(),
                                        },
                                    );
                                }
                            }
                        }
                        TreeChange::Rewrite {
                            source_location,
                            location,
                            copy,
                            ..
                        } => {
                            let old_repo = source_location.to_str_lossy().into_owned();
                            let new_repo = location.to_str_lossy().into_owned();
                            if is_markdown_rel_str(&new_repo) || is_markdown_rel_str(&old_repo) {
                                let current_repo = active_aliases
                                    .get(&new_repo)
                                    .cloned()
                                    .unwrap_or_else(|| new_repo.clone());
                                if let Some(curr_folder_rel) =
                                    self.repo_path_to_folder_rel(&current_repo)
                                {
                                    let tree_folder_rel = self
                                        .repo_path_to_folder_rel(&new_repo)
                                        .unwrap_or_else(|| new_repo.clone());
                                    git_commits.entry(curr_folder_rel.clone()).or_default().push(
                                        IndexedVersion {
                                            version_id: oid_str.clone(),
                                            kind: VersionKind::Commit,
                                            timestamp_secs,
                                            tree_rel_path: tree_folder_rel,
                                            tree_repo_path: new_repo.clone(),
                                            tag_name: None,
                                            tag_ref_name: None,
                                            message: summary.clone(),
                                            author: author.clone(),
                                        },
                                    );
                                    if !copy
                                        && let Some(old_folder_rel) =
                                            self.repo_path_to_folder_rel(&old_repo)
                                    {
                                        detected_renames
                                            .push((old_folder_rel, curr_folder_rel));
                                    }
                                }
                                if !copy {
                                    active_aliases.insert(old_repo, current_repo);
                                }
                            }
                        }
                        TreeChange::Deletion { .. } => {}
                    }
                    Ok(std::ops::ControlFlow::Continue(()))
                },
            )?;
            resource_cache.clear_resource_cache_keep_allocation();
            cursor = parent_commit;
        }

        self.index.git_commits = git_commits;
        self.index.last_indexed_head = Some(head_hex);

        for (old_rel, new_rel) in detected_renames {
            if self.index.articles.contains_key(&old_rel) {
                if let Some(old_entries) = self.index.articles.remove(&old_rel) {
                    self.index
                        .articles
                        .entry(new_rel.clone())
                        .or_default()
                        .extend(old_entries);
                }
                let prevs = self
                    .index
                    .rename_history
                    .entry(new_rel.clone())
                    .or_default();
                if !prevs.contains(&old_rel) {
                    prevs.push(old_rel.clone());
                }
                self.index.path_redirects.insert(old_rel, new_rel);
            }
        }

        self.save_index()
    }
}

/// Computes a safe, deterministic short identifier from a relative article path
/// for use in `refs/tags/naoi/<sanitized_rel_path>/<tag_name>`.
pub fn sanitize_article_tag_id(rel_path: &str) -> String {
    let norm = normalize_rel_path(Path::new(rel_path));
    let no_ext = norm
        .strip_suffix(".md")
        .or_else(|| norm.strip_suffix(".MD"))
        .unwrap_or(&norm);

    let mut slug = String::new();
    let mut last_dash = false;
    for ch in no_ext.chars() {
        let safe = !ch.is_ascii_control()
            && !ch.is_whitespace()
            && !matches!(
                ch,
                '/' | '\\' | '~' | '^' | ':' | '?' | '*' | '[' | '.' | '@' | '{' | '}'
            );
        if safe {
            slug.push(ch);
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-');
    let mut short_slug = String::new();
    for ch in trimmed.chars() {
        if short_slug.len() + ch.len_utf8() > 36 {
            break;
        }
        short_slug.push(ch);
    }
    let short_slug = short_slug.trim_matches('-');

    let mut hasher = Sha256::new();
    hasher.update(norm.as_bytes());
    let digest = hasher.finalize();
    let hash6 = hex::encode(&digest[..3]);

    if short_slug.is_empty() {
        hash6
    } else {
        format!("{short_slug}-{hash6}")
    }
}

/// Validates a user-provided version tag name for safe inclusion in a git tag ref.
pub fn validate_tag_name(tag_name: &str) -> Result<String> {
    let trimmed = tag_name.trim();
    if trimmed.is_empty() {
        bail!("tag name cannot be empty");
    }
    if trimmed == "@"
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || trimmed.ends_with(".lock")
        || trimmed.contains("..")
        || trimmed.contains("@{")
    {
        bail!("invalid tag name: {trimmed}");
    }
    if trimmed.chars().any(|ch| {
        ch.is_ascii_control()
            || ch.is_whitespace()
            || matches!(ch, '/' | '\\' | '~' | '^' | ':' | '?' | '*' | '[')
    }) {
        bail!("tag name contains unsupported characters: {trimmed}");
    }

    let test_ref = format!("{TAG_REF_PREFIX}article/{trimmed}");
    FullName::try_from(test_ref.as_str())
        .with_context(|| format!("tag name is not a valid git reference component: {trimmed}"))?;

    Ok(trimmed.to_string())
}

/// Groups timeline entries into `今天`, `昨天`, and `更早` relative to `now_secs`.
pub fn group_timeline_entries(entries: &[VersionEntry], now_secs: i64) -> Vec<TimelineSection> {
    let tz = TimeZone::system();
    let today = Timestamp::from_second(now_secs)
        .map(|ts| ts.to_zoned_datetime(tz.clone()).date())
        .ok();
    let yesterday = today.and_then(|d| d.yesterday().ok());

    let mut buckets: BTreeMap<u8, Vec<VersionEntry>> = BTreeMap::new();
    for entry in entries {
        let entry_date = Timestamp::from_second(entry.timestamp_secs)
            .map(|ts| ts.to_zoned_datetime(tz.clone()).date())
            .ok();
        let group_idx = match (today, yesterday, entry_date) {
            (Some(t), _, Some(d)) if d >= t => 0,
            (_, Some(y), Some(d)) if d == y => 1,
            _ => 2,
        };
        buckets.entry(group_idx).or_default().push(entry.clone());
    }

    let mut sections = Vec::new();
    for (idx, group) in [
        (0u8, TimelineGroup::Today),
        (1u8, TimelineGroup::Yesterday),
        (2u8, TimelineGroup::Earlier),
    ] {
        if let Some(items) = buckets.remove(&idx) {
            sections.push(TimelineSection {
                group,
                label: group.label(),
                entries: items,
            });
        }
    }
    sections
}

fn open_or_init_backing_repo(
    canonical_folder: &Path,
    folder_hash: &str,
    dirs: &AppDirs,
) -> Result<(StorageMode, PathBuf, PathBuf, gix::ThreadSafeRepository)> {
    if let Ok(ts_repo) = gix::ThreadSafeRepository::discover(canonical_folder)
        && let Some(workdir) = ts_repo.work_dir().map(Path::to_path_buf)
    {
        let canonical_workdir = fs::canonicalize(&workdir).unwrap_or(workdir);
        if let Ok(prefix) = canonical_folder.strip_prefix(&canonical_workdir) {
            let repo_dir = ts_repo.git_dir().to_path_buf();
            return Ok((
                StorageMode::GitRepo,
                repo_dir,
                prefix.to_path_buf(),
                ts_repo,
            ));
        }
    }

    let bare_dir = dirs.repo_dir(folder_hash);
    let ts_repo = if bare_dir.join("HEAD").is_file() {
        gix::ThreadSafeRepository::open_opts(
            &bare_dir,
            gix::open::Options::default().open_path_as_is(true),
        )
        .with_context(|| format!("failed to open bare version repo at {}", bare_dir.display()))?
    } else {
        fs::create_dir_all(&bare_dir).with_context(|| {
            format!(
                "failed to create bare version repo directory {}",
                bare_dir.display()
            )
        })?;
        gix::init_bare(&bare_dir)
            .with_context(|| {
                format!(
                    "failed to initialize bare version repo at {}",
                    bare_dir.display()
                )
            })?
            .into_sync()
    };

    Ok((
        StorageMode::BareAppData,
        bare_dir,
        PathBuf::new(),
        ts_repo,
    ))
}

fn default_signature(now_secs: i64) -> gix::actor::Signature {
    let offset = Timestamp::from_second(now_secs)
        .map(|ts| ts.to_zoned_datetime(TimeZone::system()).offset().seconds())
        .unwrap_or(0);
    gix::actor::Signature {
        name: "NAoi".into(),
        email: "naoi@local".into(),
        time: gix::date::Time {
            seconds: now_secs,
            offset,
        },
    }
}

fn resolve_repo_signatures(
    repo: &gix::Repository,
    now_secs: i64,
) -> (gix::actor::Signature, gix::actor::Signature) {
    let fallback = default_signature(now_secs);
    let offset = fallback.time.offset;

    let author = repo
        .author()
        .and_then(|res| res.ok())
        .map(|sig| gix::actor::Signature {
            name: sig.name.to_owned(),
            email: sig.email.to_owned(),
            time: gix::date::Time {
                seconds: now_secs,
                offset,
            },
        })
        .unwrap_or_else(|| fallback.clone());

    let committer = repo
        .committer()
        .and_then(|res| res.ok())
        .map(|sig| gix::actor::Signature {
            name: sig.name.to_owned(),
            email: sig.email.to_owned(),
            time: gix::date::Time {
                seconds: now_secs,
                offset,
            },
        })
        .unwrap_or(fallback);

    (author, committer)
}

fn parse_naoi_path_from_message(msg: &str) -> Option<String> {
    for line in msg.lines() {
        if let Some(rest) = line.strip_prefix("naoi-path:") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn is_markdown_rel_str(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn version_kind_rank(kind: VersionKind) -> u8 {
    match kind {
        VersionKind::Tagged => 3,
        VersionKind::Commit => 2,
        VersionKind::Auto => 1,
    }
}
