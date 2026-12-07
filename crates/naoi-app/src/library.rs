// The list of uploaded images for one bucket: what NAoi uploaded (kept on disk, so
// the original file names are known) merged with what the bucket lists.

use anyhow::Result;
use naoi_s3::RemoteObject;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use crate::settings::write_atomic;

const MAX_HISTORY: usize = 5000;

/// One image NAoi uploaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub key: String,
    pub url: String,
    /// File name as dropped or picked, empty for pasted screenshots.
    pub original_name: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    /// RFC 3339.
    pub uploaded_at: String,
}

pub fn load_history(path: &Path) -> Vec<HistoryEntry> {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_history(path: &Path, entries: &[HistoryEntry]) -> Result<()> {
    let json = serde_json::to_vec_pretty(entries)?;
    write_atomic(path, &json)
}

/// Adds `entry` at the front, replacing an older entry with the same key.
pub fn push_history(entries: &mut Vec<HistoryEntry>, entry: HistoryEntry) {
    entries.retain(|e| e.key != entry.key);
    entries.insert(0, entry);
    entries.truncate(MAX_HISTORY);
}

/// One row of the image list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryItem {
    pub key: String,
    pub url: String,
    pub original_name: String,
    pub size_bytes: u64,
    /// RFC 3339, may be empty.
    pub modified: String,
}

impl LibraryItem {
    /// Last segment of the key.
    pub fn file_name(&self) -> &str {
        self.key.rsplit('/').next().unwrap_or(&self.key)
    }

    /// Name used as alt text.
    pub fn display_name(&self) -> &str {
        if self.original_name.is_empty() {
            self.file_name()
        } else {
            &self.original_name
        }
    }

    pub fn matches(&self, query: &str) -> bool {
        let q = query.trim().to_lowercase();
        q.is_empty()
            || q.split_whitespace().all(|word| {
                self.key.to_lowercase().contains(word)
                    || self.original_name.to_lowercase().contains(word)
            })
    }

    pub fn is_image(&self) -> bool {
        let ext = self
            .key
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase());
        matches!(
            ext.as_deref(),
            Some(
                "png"
                    | "jpg"
                    | "jpeg"
                    | "gif"
                    | "webp"
                    | "bmp"
                    | "avif"
                    | "svg"
                    | "ico"
                    | "tif"
                    | "tiff"
            )
        )
    }
}

/// Merges history and the bucket listing, newest first. `remote` is `None` before
/// the bucket has been listed. Keys that are not images are left out.
pub fn merge(
    history: &[HistoryEntry],
    remote: Option<&[RemoteObject]>,
    url_for: impl Fn(&str) -> String,
) -> Vec<LibraryItem> {
    let mut by_key: HashMap<&str, LibraryItem> = HashMap::new();
    for h in history {
        by_key.insert(
            &h.key,
            LibraryItem {
                key: h.key.clone(),
                url: h.url.clone(),
                original_name: h.original_name.clone(),
                size_bytes: h.size_bytes,
                modified: h.uploaded_at.clone(),
            },
        );
    }
    if let Some(remote) = remote {
        // Anything NAoi uploaded but the bucket no longer has was deleted elsewhere.
        let present: std::collections::HashSet<&str> =
            remote.iter().map(|o| o.key.as_str()).collect();
        by_key.retain(|k, _| present.contains(k));
        for obj in remote {
            by_key
                .entry(&obj.key)
                .and_modify(|item| {
                    item.size_bytes = obj.size_bytes;
                })
                .or_insert_with(|| LibraryItem {
                    key: obj.key.clone(),
                    url: url_for(&obj.key),
                    original_name: String::new(),
                    size_bytes: obj.size_bytes,
                    modified: obj.last_modified.clone(),
                });
        }
    }
    let mut items: Vec<LibraryItem> = by_key.into_values().filter(LibraryItem::is_image).collect();
    items.sort_by(|a, b| {
        normalize_time(&b.modified)
            .cmp(&normalize_time(&a.modified))
            .then_with(|| a.key.cmp(&b.key))
    });
    items
}

/// Comparable form of an RFC 3339 time; S3 and local times use different offsets.
fn normalize_time(t: &str) -> i64 {
    t.parse::<jiff::Timestamp>()
        .map(|ts| ts.as_millisecond())
        .unwrap_or(0)
}

/// `1.2 MB`, `340 KB`, `12 B`.
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b >= KB * KB {
        format!("{:.1} MB", b / KB / KB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// `2026-03-07 09:05` in local time, empty if `t` is not a time.
pub fn short_time(t: &str) -> String {
    match t.parse::<jiff::Timestamp>() {
        Ok(ts) => ts
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y-%m-%d %H:%M")
            .to_string(),
        Err(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h(key: &str, name: &str, at: &str) -> HistoryEntry {
        HistoryEntry {
            key: key.to_string(),
            url: format!("https://cdn/{key}"),
            original_name: name.to_string(),
            size_bytes: 10,
            width: 0,
            height: 0,
            uploaded_at: at.to_string(),
        }
    }

    fn r(key: &str, at: &str) -> RemoteObject {
        RemoteObject {
            key: key.to_string(),
            size_bytes: 99,
            last_modified: at.to_string(),
        }
    }

    #[test]
    fn history_only_before_listing() {
        let items = merge(
            &[
                h("a.png", "A.png", "2026-01-01T00:00:00Z"),
                h("b.png", "", "2026-02-01T00:00:00Z"),
            ],
            None,
            |k| k.to_string(),
        );
        let keys: Vec<_> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["b.png", "a.png"]);
        assert_eq!(items[1].display_name(), "A.png");
        assert_eq!(items[0].display_name(), "b.png");
    }

    #[test]
    fn listing_adds_remote_items_and_drops_deleted_ones() {
        let history = [
            h("keep.png", "Keep.png", "2026-01-02T00:00:00+08:00"),
            h("gone.png", "Gone.png", "2026-01-03T00:00:00Z"),
        ];
        let remote = [
            r("keep.png", "2026-01-01T16:00:00.000Z"),
            r("other.webp", "2026-01-01T17:00:00.000Z"),
            r("notes.txt", "2026-01-05T00:00:00.000Z"),
        ];
        let items = merge(&history, Some(&remote), |k| format!("https://u/{k}"));
        let keys: Vec<_> = items.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["other.webp", "keep.png"]);
        assert_eq!(items[0].url, "https://u/other.webp");
        assert_eq!(items[1].original_name, "Keep.png");
        assert_eq!(items[1].size_bytes, 99);
    }

    #[test]
    fn search_matches_key_and_original_name() {
        let item = LibraryItem {
            key: "posts/hello/2026/03/cover-1a2b.webp".to_string(),
            url: String::new(),
            original_name: "封面图.png".to_string(),
            size_bytes: 0,
            modified: String::new(),
        };
        assert!(item.matches(""));
        assert!(item.matches("hello cover"));
        assert!(item.matches("封面"));
        assert!(item.matches("COVER"));
        assert!(!item.matches("hello other"));
        assert_eq!(item.file_name(), "cover-1a2b.webp");
    }

    #[test]
    fn push_replaces_and_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h/x.json");
        let mut list = vec![h("a", "", ""), h("b", "", "")];
        push_history(&mut list, h("b", "new", ""));
        assert_eq!(list[0].original_name, "new");
        assert_eq!(list.len(), 2);
        save_history(&path, &list).unwrap();
        assert_eq!(load_history(&path), list);
        assert!(load_history(&dir.path().join("missing.json")).is_empty());
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(12), "12 B");
        assert_eq!(human_size(340 * 1024), "340 KB");
        assert_eq!(human_size(1_288_490), "1.2 MB");
        assert_eq!(short_time("nope"), "");
        assert_eq!(short_time("2026-03-07T09:05:00Z").len(), 16);
    }
}
