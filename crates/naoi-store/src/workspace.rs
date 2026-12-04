use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Component, Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;
use naoi_md::{DateSource, ExtractContext, TitleSource, extract_meta};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::AppDirs;

const INDEX_SCHEMA_VERSION: u32 = 1;
const MAX_FRONT_MATTER_BYTES: usize = 256 * 1024;
const MAX_HEADING_SCAN_BYTES: usize = 16 * 1024;
const MAX_HEADING_SCAN_LINES: usize = 200;

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(1);

const DEFAULT_IGNORED_DIR_NAMES: &[&str] = &["node_modules", "target", "public", "dist"];

struct TempFileGuard(Option<PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}

/// Atomically writes `bytes` to `path` by writing a temporary file in the same
/// directory, flushing it, and renaming it into place.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create parent directory for {}", path.display()))?;

    let pid = std::process::id();
    let (mut file, tmp_path) = loop {
        let seq = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".naoi-tmp-{pid}-{seq}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (file, candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("failed to create temporary file {}", candidate.display())
                });
            }
        }
    };

    let mut guard = TempFileGuard(Some(tmp_path.clone()));
    file.write_all(bytes)
        .with_context(|| format!("failed to write temporary file {}", tmp_path.display()))?;
    file.flush()
        .with_context(|| format!("failed to flush temporary file {}", tmp_path.display()))?;
    drop(file);

    fs::rename(&tmp_path, path).with_context(|| {
        format!(
            "failed to rename temporary file {} to {}",
            tmp_path.display(),
            path.display()
        )
    })?;
    guard.0 = None;
    Ok(())
}

/// Atomically writes a UTF-8 string to `path`.
pub fn atomic_write_str(path: &Path, content: &str) -> Result<()> {
    atomic_write(path, content.as_bytes())
}

/// Computes a stable 32-char lowercase hex hash for a workspace folder path.
pub fn folder_hash(folder: &Path) -> String {
    let canonical = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let mut hasher = Sha256::new();
    hasher.update(canonical.to_string_lossy().as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..16])
}

/// Normalizes a relative path to forward-slash separators without leading `./` or `/`.
pub fn normalize_rel_path(path: &Path) -> String {
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(seg) => parts.push(seg.to_string_lossy().into_owned()),
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
            Component::ParentDir => {
                parts.pop();
            }
        }
    }
    parts.join("/")
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IgnoreRule {
    anchored: bool,
    dir_only: bool,
    has_slash: bool,
    pattern: String,
}

impl IgnoreRule {
    fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return None;
        }
        let dir_only = trimmed.ends_with('/');
        let mut pat = trimmed.trim_end_matches('/').replace('\\', "/");
        let anchored = pat.starts_with('/');
        while pat.starts_with('/') {
            pat.remove(0);
        }
        if pat.is_empty() {
            return None;
        }
        let has_slash = pat.contains('/');
        Some(Self {
            anchored,
            dir_only,
            has_slash,
            pattern: pat,
        })
    }

    fn matches(&self, rel_path: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        let norm = rel_path.trim_matches('/');
        if norm.is_empty() {
            return false;
        }

        if self.anchored || self.has_slash {
            if glob_match(&self.pattern, norm) {
                return true;
            }
            if is_dir || !self.dir_only {
                let prefix_pat = format!("{}/**", self.pattern.trim_end_matches('/'));
                if glob_match(&prefix_pat, norm) {
                    return true;
                }
            }
            false
        } else {
            let segments: Vec<&str> = norm.split('/').collect();
            for (idx, seg) in segments.iter().enumerate() {
                let seg_is_dir = idx + 1 < segments.len() || is_dir;
                if self.dir_only && !seg_is_dir {
                    continue;
                }
                if glob_match(&self.pattern, seg) {
                    return true;
                }
            }
            false
        }
    }
}

/// Evaluates default ignores, custom ignore rules, and root `.naoiignore` patterns.
#[derive(Debug, Clone, Default)]
pub struct IgnoreMatcher {
    rules: Vec<IgnoreRule>,
}

impl IgnoreMatcher {
    /// Builds an ignore matcher for `folder`, combining `custom_patterns` and `<folder>/.naoiignore`.
    pub fn from_folder(folder: &Path, custom_patterns: &[String]) -> Self {
        let mut rules = Vec::new();
        for pat in custom_patterns {
            if let Some(rule) = IgnoreRule::parse(pat) {
                rules.push(rule);
            }
        }
        let naoiignore_path = folder.join(".naoiignore");
        if let Ok(content) = fs::read_to_string(naoiignore_path) {
            for line in content.lines() {
                if let Some(rule) = IgnoreRule::parse(line) {
                    rules.push(rule);
                }
            }
        }
        Self { rules }
    }

    /// Returns `true` if `rel_path` (relative to workspace root) should be skipped.
    pub fn is_ignored(&self, rel_path: &str, is_dir: bool) -> bool {
        let norm = rel_path.trim_matches('/');
        if norm.is_empty() {
            return false;
        }
        let segments: Vec<&str> = norm.split('/').collect();
        for (idx, seg) in segments.iter().enumerate() {
            if seg.starts_with('.') {
                return true;
            }
            let seg_is_dir = idx + 1 < segments.len() || is_dir;
            if seg_is_dir && DEFAULT_IGNORED_DIR_NAMES.contains(seg) {
                return true;
            }
        }
        self.rules.iter().any(|rule| rule.matches(norm, is_dir))
    }
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let p_segs: Vec<&str> = pattern.split('/').collect();
    let t_segs: Vec<&str> = text.split('/').collect();
    glob_match_segments(&p_segs, &t_segs)
}

fn glob_match_segments(pat: &[&str], txt: &[&str]) -> bool {
    if pat.is_empty() {
        return txt.is_empty();
    }
    if pat[0] == "**" {
        if glob_match_segments(&pat[1..], txt) {
            return true;
        }
        if !txt.is_empty() && glob_match_segments(pat, &txt[1..]) {
            return true;
        }
        return false;
    }
    if txt.is_empty() {
        return false;
    }
    segment_glob_match(pat[0].as_bytes(), txt[0].as_bytes())
        && glob_match_segments(&pat[1..], &txt[1..])
}

fn segment_glob_match(pat: &[u8], txt: &[u8]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let (mut star_p, mut star_t) = (None, 0usize);
    while t < txt.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == txt[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star_p = Some(p);
            star_t = t;
            p += 1;
        } else if let Some(sp) = star_p {
            p = sp + 1;
            star_t += 1;
            t = star_t;
        } else {
            return false;
        }
    }
    while p < pat.len() && pat[p] == b'*' {
        p += 1;
    }
    p == pat.len()
}

/// Metadata extracted for a single Markdown article in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArticleEntry {
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub title: String,
    pub title_source: TitleSource,
    pub publish_time: Option<i64>,
    pub publish_date_display: Option<String>,
    pub publish_year: i32,
    pub publish_month: u8,
    pub date_source: DateSource,
    pub updated_time: Option<i64>,
    pub updated_time_raw: Option<String>,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    pub draft: bool,
    pub modified_epoch_secs: i64,
    pub content_size: u64,
}

impl ArticleEntry {
    /// Returns the month group label formatted as `YYYY 年 MM 月`.
    pub fn month_group_label(&self) -> String {
        format!("{:04} 年 {:02} 月", self.publish_year, self.publish_month)
    }

    /// Returns `true` if the publish time came from filename or file mtime rather than Front Matter.
    pub fn has_inferred_date(&self) -> bool {
        self.date_source != DateSource::FrontMatter
    }
}

/// Draft status filter for listing articles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum DraftFilter {
    #[default]
    All,
    Published,
    Draft,
}

/// Query criteria for filtering and searching articles.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArticleQuery {
    pub status: DraftFilter,
    pub tag: Option<String>,
    pub category: Option<String>,
    pub search: String,
}

/// Group of articles sharing a `YYYY 年 MM 月` header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleMonthGroup {
    pub label: String,
    pub year: i32,
    pub month: u8,
    pub articles: Vec<ArticleEntry>,
}

/// Persisted workspace index cache under `<data_dir>/naoi/cache/<folder_hash>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceIndex {
    pub version: u32,
    pub folder: PathBuf,
    pub folder_hash: String,
    pub scanned_at_epoch_secs: i64,
    pub articles: Vec<ArticleEntry>,
}

impl WorkspaceIndex {
    /// Refreshes or removes a single relative path in the cached index and saves the updated cache.
    pub fn refresh_article(
        &mut self,
        rel_path: &str,
        custom_ignore_patterns: &[String],
        dirs: &AppDirs,
    ) -> Result<bool> {
        let norm_rel = normalize_rel_path(Path::new(rel_path));
        let matcher = IgnoreMatcher::from_folder(&self.folder, custom_ignore_patterns);
        let abs_path = self.folder.join(&norm_rel);

        self.articles.retain(|item| item.rel_path != norm_rel);

        let updated = if abs_path.is_file()
            && is_markdown_file(&abs_path)
            && !matcher.is_ignored(&norm_rel, false)
        {
            let entry = scan_single_article(&self.folder, &abs_path, &norm_rel)?;
            self.articles.push(entry);
            true
        } else {
            false
        };

        sort_articles(&mut self.articles);
        self.scanned_at_epoch_secs = current_epoch_secs();
        save_index(self, dirs)?;
        Ok(updated)
    }
}

/// Scans `folder` recursively for `.md` files, builds the sorted index, and persists it to cache.
pub fn scan_workspace(
    folder: &Path,
    custom_ignore_patterns: &[String],
    dirs: &AppDirs,
) -> Result<WorkspaceIndex> {
    if !folder.is_dir() {
        bail!("workspace folder does not exist: {}", folder.display());
    }
    let canonical_folder = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let matcher = IgnoreMatcher::from_folder(&canonical_folder, custom_ignore_patterns);
    let mut articles = Vec::new();
    collect_markdown_articles(
        &canonical_folder,
        &canonical_folder,
        &matcher,
        &mut articles,
    )?;
    sort_articles(&mut articles);

    let hash = folder_hash(&canonical_folder);
    let index = WorkspaceIndex {
        version: INDEX_SCHEMA_VERSION,
        folder: canonical_folder,
        folder_hash: hash,
        scanned_at_epoch_secs: current_epoch_secs(),
        articles,
    };
    save_index(&index, dirs)?;
    Ok(index)
}

/// Loads a cached workspace index if available and compatible with the current schema.
pub fn load_cached_index(folder: &Path, dirs: &AppDirs) -> Result<Option<WorkspaceIndex>> {
    let hash = folder_hash(folder);
    let cache_path = dirs.cache_file(&hash);
    if !cache_path.is_file() {
        return Ok(None);
    }
    let raw = match fs::read_to_string(&cache_path) {
        Ok(s) => s,
        Err(_) => return Ok(None),
    };
    let parsed: WorkspaceIndex = match serde_json::from_str(&raw) {
        Ok(idx) => idx,
        Err(_) => return Ok(None),
    };
    if parsed.version != INDEX_SCHEMA_VERSION || parsed.folder_hash != hash {
        return Ok(None);
    }
    Ok(Some(parsed))
}

/// Loads the cached index if present, otherwise scans the workspace folder and saves the cache.
pub fn load_or_scan_workspace(
    folder: &Path,
    custom_ignore_patterns: &[String],
    dirs: &AppDirs,
) -> Result<WorkspaceIndex> {
    if let Some(cached) = load_cached_index(folder, dirs)? {
        return Ok(cached);
    }
    scan_workspace(folder, custom_ignore_patterns, dirs)
}

/// Persists `index` atomically to `<data_dir>/naoi/cache/<folder_hash>.json`.
pub fn save_index(index: &WorkspaceIndex, dirs: &AppDirs) -> Result<()> {
    let cache_path = dirs.cache_file(&index.folder_hash);
    let json = serde_json::to_vec_pretty(index).context("failed to serialize workspace index")?;
    atomic_write(&cache_path, &json)
}

fn collect_markdown_articles(
    root: &Path,
    dir: &Path,
    matcher: &IgnoreMatcher,
    out: &mut Vec<ArticleEntry>,
) -> Result<()> {
    let entries = fs::read_dir(dir)
        .with_context(|| format!("failed to read directory {}", dir.display()))?;
    for item in entries {
        let item = item?;
        let path = item.path();
        let file_type = item.file_type()?;
        let rel = path.strip_prefix(root).unwrap_or(&path);
        let rel_str = normalize_rel_path(rel);
        if rel_str.is_empty() {
            continue;
        }
        if file_type.is_dir() {
            if !matcher.is_ignored(&rel_str, true) {
                collect_markdown_articles(root, &path, matcher, out)?;
            }
        } else if file_type.is_file()
            && is_markdown_file(&path)
            && !matcher.is_ignored(&rel_str, false)
        {
            let entry = scan_single_article(root, &path, &rel_str)?;
            out.push(entry);
        }
    }
    Ok(())
}

fn is_markdown_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// Scans a single `.md` file by reading only its Front Matter and head up to the first heading.
pub fn scan_single_article(root: &Path, abs_path: &Path, rel_path: &str) -> Result<ArticleEntry> {
    let _ = root;
    let metadata = fs::metadata(abs_path)
        .with_context(|| format!("failed to read metadata for {}", abs_path.display()))?;
    let content_size = metadata.len();
    let modified_epoch_secs = metadata
        .modified()
        .ok()
        .map(system_time_to_epoch_secs)
        .unwrap_or_else(current_epoch_secs);

    let (prefix, _bytes_read) = read_article_prefix(abs_path)?;
    let file_name = abs_path.file_name().and_then(|s| s.to_str());
    let modified_str = format_epoch_datetime(modified_epoch_secs);
    let meta = extract_meta(
        &prefix,
        &ExtractContext {
            file_name,
            modified_time: Some(&modified_str),
        },
    );

    let title = meta.title.clone().unwrap_or_else(|| {
        abs_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(rel_path)
            .to_string()
    });
    let title_source = meta.title_source.unwrap_or(TitleSource::Filename);
    let date_source = meta.date_source.unwrap_or(DateSource::ModifiedTime);

    let (publish_time, publish_year, publish_month) = match meta.date.as_deref() {
        Some(raw_date) => match parse_date_parts(raw_date) {
            Some(parts) => (Some(parts.epoch_secs), parts.year, parts.month),
            None => {
                let (y, m) = epoch_to_year_month(modified_epoch_secs);
                (Some(modified_epoch_secs), y, m)
            }
        },
        None => {
            let (y, m) = epoch_to_year_month(modified_epoch_secs);
            (Some(modified_epoch_secs), y, m)
        }
    };

    let updated_time = meta
        .updated
        .as_deref()
        .and_then(parse_date_parts)
        .map(|p| p.epoch_secs);

    Ok(ArticleEntry {
        rel_path: rel_path.to_string(),
        abs_path: abs_path.to_path_buf(),
        title,
        title_source,
        publish_time,
        publish_date_display: meta.date,
        publish_year,
        publish_month,
        date_source,
        updated_time,
        updated_time_raw: meta.updated,
        tags: meta.tags,
        categories: meta.categories,
        draft: meta.draft,
        modified_epoch_secs,
        content_size,
    })
}

/// Reads only the head of `path`: up to Front Matter end, and if no `title` was found
/// in Front Matter, up to the first H1 heading (bounded by `MAX_HEADING_SCAN_BYTES`).
/// Returns `(prefix_text, bytes_read_from_disk)`.
pub fn read_article_prefix(path: &Path) -> Result<(String, usize)> {
    let file =
        File::open(path).with_context(|| format!("failed to open article {}", path.display()))?;
    let mut reader = BufReader::with_capacity(8 * 1024, file);
    let mut text = String::new();
    let mut bytes_read = 0usize;
    let mut raw_line = Vec::new();

    // Read first line to determine Front Matter style.
    let n = read_line_bytes(&mut reader, &mut raw_line)?;
    if n == 0 {
        return Ok((text, 0));
    }
    bytes_read += n;
    append_lossy_line(&mut text, &raw_line);
    let first_trimmed = text.trim_end_matches(['\r', '\n', ' ', '\t']);
    let first_trimmed_bom = first_trimmed.trim_start_matches('\u{FEFF}');

    let mut fm_end_offset = None;

    if first_trimmed_bom == "---" && text.contains('\n') {
        while bytes_read < MAX_FRONT_MATTER_BYTES {
            let n = read_line_bytes(&mut reader, &mut raw_line)?;
            if n == 0 {
                break;
            }
            bytes_read += n;
            let start = text.len();
            append_lossy_line(&mut text, &raw_line);
            let line = text[start..].trim_end_matches(['\r', '\n', ' ', '\t']);
            if line == "---" || line == "..." {
                fm_end_offset = Some(text.len());
                break;
            }
        }
    } else if first_trimmed_bom == "+++" && text.contains('\n') {
        while bytes_read < MAX_FRONT_MATTER_BYTES {
            let n = read_line_bytes(&mut reader, &mut raw_line)?;
            if n == 0 {
                break;
            }
            bytes_read += n;
            let start = text.len();
            append_lossy_line(&mut text, &raw_line);
            let line = text[start..].trim_end_matches(['\r', '\n', ' ', '\t']);
            if line == "+++" {
                fm_end_offset = Some(text.len());
                break;
            }
        }
    } else if first_trimmed_bom.starts_with('{') {
        let mut depth = 0usize;
        let mut in_string = false;
        let mut escaped = false;
        update_json_depth(text.as_bytes(), &mut depth, &mut in_string, &mut escaped);
        if depth == 0 {
            fm_end_offset = Some(text.len());
        } else {
            while bytes_read < MAX_FRONT_MATTER_BYTES {
                let n = read_line_bytes(&mut reader, &mut raw_line)?;
                if n == 0 {
                    break;
                }
                bytes_read += n;
                let start = text.len();
                append_lossy_line(&mut text, &raw_line);
                update_json_depth(
                    &text.as_bytes()[start..],
                    &mut depth,
                    &mut in_string,
                    &mut escaped,
                );
                if depth == 0 {
                    fm_end_offset = Some(text.len());
                    break;
                }
            }
        }
    } else if looks_like_implicit_yaml_first_line(first_trimmed_bom) {
        let mut lines_seen = 1usize;
        while bytes_read < MAX_FRONT_MATTER_BYTES && lines_seen < MAX_HEADING_SCAN_LINES {
            let n = read_line_bytes(&mut reader, &mut raw_line)?;
            if n == 0 {
                break;
            }
            bytes_read += n;
            lines_seen += 1;
            let start = text.len();
            append_lossy_line(&mut text, &raw_line);
            let line = text[start..].trim_end_matches(['\r', '\n', ' ', '\t']);
            if line == "---" {
                fm_end_offset = Some(text.len());
                break;
            }
        }
    }

    if let Some(end_idx) = fm_end_offset {
        let meta = extract_meta(&text[..end_idx], &ExtractContext::default());
        if meta.title_source == Some(TitleSource::FrontMatter) {
            return Ok((text, bytes_read));
        }
    }

    // Read body head up to the first heading (if any), bounded by bytes and line count.
    let body_start_bytes = bytes_read;
    let mut body_lines = 0usize;
    let mut in_fence: Option<u8> = None;
    let mut prev_non_empty = false;

    if fm_end_offset.is_none() {
        let first_line = text.trim_end_matches(['\r', '\n']);
        body_lines = 1;
        if let Some(fence) = fence_marker(first_line) {
            in_fence = Some(fence);
        } else if is_atx_h1(first_line) {
            return Ok((text, bytes_read));
        } else {
            prev_non_empty = !first_line.trim().is_empty();
        }
    }

    while bytes_read.saturating_sub(body_start_bytes) < MAX_HEADING_SCAN_BYTES
        && body_lines < MAX_HEADING_SCAN_LINES
    {
        let n = read_line_bytes(&mut reader, &mut raw_line)?;
        if n == 0 {
            break;
        }
        bytes_read += n;
        body_lines += 1;
        let start = text.len();
        append_lossy_line(&mut text, &raw_line);
        let line = text[start..].trim_end_matches(['\r', '\n']);

        if let Some(fence) = in_fence {
            if fence_marker(line) == Some(fence) {
                in_fence = None;
            }
            prev_non_empty = false;
            continue;
        }

        if let Some(fence) = fence_marker(line) {
            in_fence = Some(fence);
            prev_non_empty = false;
            continue;
        }

        if is_atx_h1(line) || (prev_non_empty && is_setext_h1_underline(line)) {
            break;
        }
        prev_non_empty = !line.trim().is_empty();
    }

    Ok((text, bytes_read))
}

fn read_line_bytes<R: BufRead>(reader: &mut R, buf: &mut Vec<u8>) -> Result<usize> {
    buf.clear();
    let n = reader.read_until(b'\n', buf)?;
    Ok(n)
}

fn append_lossy_line(out: &mut String, bytes: &[u8]) {
    match std::str::from_utf8(bytes) {
        Ok(s) => out.push_str(s),
        Err(_) => out.push_str(&String::from_utf8_lossy(bytes)),
    }
}

fn update_json_depth(bytes: &[u8], depth: &mut usize, in_string: &mut bool, escaped: &mut bool) {
    for &b in bytes {
        if *in_string {
            if *escaped {
                *escaped = false;
            } else if b == b'\\' {
                *escaped = true;
            } else if b == b'"' {
                *in_string = false;
            }
        } else {
            match b {
                b'"' => *in_string = true,
                b'{' => *depth += 1,
                b'}' => *depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
}

fn looks_like_implicit_yaml_first_line(line: &str) -> bool {
    let trimmed = line.trim_end();
    if trimmed.is_empty() {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if matches!(
        first,
        b'#' | b'>' | b'-' | b'*' | b'+' | b'[' | b'{' | b'`' | b' ' | b'\t'
    ) {
        return false;
    }
    if let Some(colon) = trimmed.find(':') {
        let key = &trimmed[..colon];
        if key.is_empty() || key.contains("://") {
            return false;
        }
        key.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    } else {
        false
    }
}

fn fence_marker(line: &str) -> Option<u8> {
    let trimmed = line.trim_start();
    if trimmed.starts_with("```") {
        Some(b'`')
    } else if trimmed.starts_with("~~~") {
        Some(b'~')
    } else {
        None
    }
}

fn is_atx_h1(line: &str) -> bool {
    let trimmed = line.trim_start();
    trimmed.starts_with("# ") || trimmed == "#"
}

fn is_setext_h1_underline(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.bytes().all(|b| b == b'=')
}

/// Sorts articles by `publish_time` desc, then `modified_epoch_secs` desc, then `rel_path` asc.
pub fn sort_articles(articles: &mut [ArticleEntry]) {
    articles.sort_by(|a, b| {
        let ta = a.publish_time.unwrap_or(a.modified_epoch_secs);
        let tb = b.publish_time.unwrap_or(b.modified_epoch_secs);
        tb.cmp(&ta)
            .then_with(|| b.modified_epoch_secs.cmp(&a.modified_epoch_secs))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
}

/// Filters `articles` by draft status, tag, category, and search query (title/tags/path).
pub fn filter_articles<'a>(
    articles: &'a [ArticleEntry],
    query: &ArticleQuery,
) -> Vec<&'a ArticleEntry> {
    let terms: Vec<String> = query
        .search
        .split_whitespace()
        .map(|s| s.to_lowercase())
        .collect();

    articles
        .iter()
        .filter(|entry| match query.status {
            DraftFilter::All => true,
            DraftFilter::Published => !entry.draft,
            DraftFilter::Draft => entry.draft,
        })
        .filter(|entry| {
            query.tag.as_ref().is_none_or(|tag| {
                let wanted = tag.trim();
                wanted.is_empty()
                    || entry
                        .tags
                        .iter()
                        .any(|item| item.eq_ignore_ascii_case(wanted))
            })
        })
        .filter(|entry| {
            query.category.as_ref().is_none_or(|cat| {
                let wanted = cat.trim();
                wanted.is_empty()
                    || entry
                        .categories
                        .iter()
                        .any(|item| item.eq_ignore_ascii_case(wanted))
            })
        })
        .filter(|entry| {
            if terms.is_empty() {
                return true;
            }
            let title_lower = entry.title.to_lowercase();
            let path_lower = entry.rel_path.to_lowercase();
            let tags_lower: Vec<String> = entry.tags.iter().map(|t| t.to_lowercase()).collect();
            let cats_lower: Vec<String> =
                entry.categories.iter().map(|c| c.to_lowercase()).collect();

            terms.iter().all(|term| {
                title_lower.contains(term)
                    || path_lower.contains(term)
                    || tags_lower.iter().any(|t| t.contains(term))
                    || cats_lower.iter().any(|c| c.contains(term))
            })
        })
        .collect()
}

/// Groups sorted articles into `YYYY 年 MM 月` sections preserving input order.
pub fn group_articles_by_month(articles: &[ArticleEntry]) -> Vec<ArticleMonthGroup> {
    let mut groups: Vec<ArticleMonthGroup> = Vec::new();
    for entry in articles {
        let key = (entry.publish_year, entry.publish_month);
        if let Some(last) = groups.last_mut()
            && (last.year, last.month) == key
        {
            last.articles.push(entry.clone());
            continue;
        }
        groups.push(ArticleMonthGroup {
            label: entry.month_group_label(),
            year: entry.publish_year,
            month: entry.publish_month,
            articles: vec![entry.clone()],
        });
    }
    groups
}

/// Collects all unique tags across `articles`, sorted alphabetically.
pub fn collect_tags(articles: &[ArticleEntry]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for entry in articles {
        for tag in &entry.tags {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                set.insert(trimmed.to_string());
            }
        }
    }
    set.into_iter().collect()
}

/// Collects all unique categories across `articles`, sorted alphabetically.
pub fn collect_categories(articles: &[ArticleEntry]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for entry in articles {
        for cat in &entry.categories {
            let trimmed = cat.trim();
            if !trimmed.is_empty() {
                set.insert(trimmed.to_string());
            }
        }
    }
    set.into_iter().collect()
}

struct ParsedDateParts {
    epoch_secs: i64,
    year: i32,
    month: u8,
}

fn parse_date_parts(raw: &str) -> Option<ParsedDateParts> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // 1. Full timestamp with timezone/offset (RFC 3339 / ISO 8601)
    if let Ok(ts) = Timestamp::from_str(s) {
        let (year, month) = extract_written_year_month(s).unwrap_or_else(|| {
            let zoned = ts.to_zoned_datetime(TimeZone::system());
            (zoned.year() as i32, zoned.month() as u8)
        });
        return Some(ParsedDateParts {
            epoch_secs: ts.as_second(),
            year,
            month,
        });
    }

    // 2. Civil datetime ("YYYY-MM-DD HH:MM:SS" or "YYYY-MM-DDTHH:MM:SS")
    let normalized = normalize_slash_date_prefix(s);
    if let Ok(dt) = DateTime::from_str(&normalized) {
        let epoch_secs = civil_datetime_to_epoch(dt);
        return Some(ParsedDateParts {
            epoch_secs,
            year: dt.year() as i32,
            month: dt.month() as u8,
        });
    }

    // 3. Civil datetime without seconds ("YYYY-MM-DD HH:MM" or "YYYY-MM-DDTHH:MM")
    if normalized.len() == 16 && matches!(normalized.as_bytes().get(10), Some(b' ' | b'T')) {
        let with_secs = format!("{normalized}:00");
        if let Ok(dt) = DateTime::from_str(&with_secs) {
            let epoch_secs = civil_datetime_to_epoch(dt);
            return Some(ParsedDateParts {
                epoch_secs,
                year: dt.year() as i32,
                month: dt.month() as u8,
            });
        }
    }

    // 4. Date only ("YYYY-MM-DD")
    if let Ok(date) = Date::from_str(&normalized) {
        let dt = date.at(0, 0, 0, 0);
        let epoch_secs = civil_datetime_to_epoch(dt);
        return Some(ParsedDateParts {
            epoch_secs,
            year: date.year() as i32,
            month: date.month() as u8,
        });
    }

    // 5. Prefix YYYY-MM-DD when trailing text/offset is not strict RFC 3339 (e.g. "2026-12-04 15:06:00 +0800")
    if let Some((y, m, d)) = parse_ymd_prefix(&normalized)
        && let Ok(date) = Date::new(y, m, d)
    {
        if let Ok(zdt) = jiff::fmt::strtime::parse("%Y-%m-%d %H:%M:%S %z", &normalized)
            && let Ok(ts) = zdt.to_timestamp()
        {
            return Some(ParsedDateParts {
                epoch_secs: ts.as_second(),
                year: y as i32,
                month: m as u8,
            });
        }
        let dt = date.at(0, 0, 0, 0);
        return Some(ParsedDateParts {
            epoch_secs: civil_datetime_to_epoch(dt),
            year: y as i32,
            month: m as u8,
        });
    }

    // 6. RFC 2822
    if let Ok(zdt) = jiff::fmt::rfc2822::parse(s) {
        return Some(ParsedDateParts {
            epoch_secs: zdt.timestamp().as_second(),
            year: zdt.year() as i32,
            month: zdt.month() as u8,
        });
    }

    None
}

fn extract_written_year_month(s: &str) -> Option<(i32, u8)> {
    let (y, m, _) = parse_ymd_prefix(s)?;
    Some((y as i32, m as u8))
}

fn parse_ymd_prefix(s: &str) -> Option<(i16, i8, i8)> {
    let b = s.as_bytes();
    if b.len() < 10 {
        return None;
    }
    if !(b[0..4].iter().all(u8::is_ascii_digit)
        && (b[4] == b'-' || b[4] == b'/')
        && b[5..7].iter().all(u8::is_ascii_digit)
        && (b[7] == b'-' || b[7] == b'/')
        && b[8..10].iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    let y: i16 = s[0..4].parse().ok()?;
    let m: i8 = s[5..7].parse().ok()?;
    let d: i8 = s[8..10].parse().ok()?;
    Some((y, m, d))
}

fn normalize_slash_date_prefix(s: &str) -> String {
    let b = s.as_bytes();
    if b.len() >= 10
        && b[4] == b'/'
        && b[7] == b'/'
        && s.is_char_boundary(4)
        && s.is_char_boundary(5)
        && s.is_char_boundary(7)
        && s.is_char_boundary(8)
    {
        format!("{}-{}-{}", &s[0..4], &s[5..7], &s[8..])
    } else {
        s.to_string()
    }
}

fn civil_datetime_to_epoch(dt: DateTime) -> i64 {
    dt.to_zoned_datetime(TimeZone::system())
        .or_else(|_| dt.to_zoned_datetime(TimeZone::UTC))
        .map(|z| z.timestamp().as_second())
        .unwrap_or(0)
}

pub(crate) fn epoch_to_year_month(epoch_secs: i64) -> (i32, u8) {
    match Timestamp::from_second(epoch_secs) {
        Ok(ts) => {
            let zdt = ts.to_zoned_datetime(TimeZone::system());
            (zdt.year() as i32, zdt.month() as u8)
        }
        Err(_) => (1970, 1),
    }
}

pub(crate) fn format_epoch_datetime(epoch_secs: i64) -> String {
    match Timestamp::from_second(epoch_secs) {
        Ok(ts) => {
            let zdt = ts.to_zoned_datetime(TimeZone::system());
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                zdt.year(),
                zdt.month(),
                zdt.day(),
                zdt.hour(),
                zdt.minute(),
                zdt.second()
            )
        }
        Err(_) => "1970-01-01 00:00:00".to_string(),
    }
}

pub(crate) fn current_epoch_secs() -> i64 {
    system_time_to_epoch_secs(SystemTime::now())
}

pub(crate) fn system_time_to_epoch_secs(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_secs() as i64,
        Err(err) => -(err.duration().as_secs() as i64),
    }
}
