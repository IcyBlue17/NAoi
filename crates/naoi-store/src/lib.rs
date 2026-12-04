pub mod config;
pub mod version;
pub mod watcher;
pub mod workspace;

pub use config::{
    AppDirs, AppSettings, AppState, ImageMode, MAX_RECENT_LOCATIONS, PortForwardSetting, RecentLocation, RemoteFolder, RemoteHostSettings, S3Config,
    ThemeSetting, load_settings, load_state, save_settings, save_state,
};
pub use version::{
    IDLE_SNAPSHOT_SECS, SNAPSHOT_REF, SnapshotTrigger, StorageMode, TAG_REF_PREFIX,
    TimelineGroup, TimelineSection, VersionEntry, VersionKind, VersionStore,
    group_timeline_entries, sanitize_article_tag_id, validate_tag_name,
};
pub use watcher::{DEFAULT_WATCH_DEBOUNCE, SelfSaveTracker, WorkspaceEvent, WorkspaceWatcher};
pub use workspace::{
    ArticleEntry, ArticleMonthGroup, ArticleQuery, DraftFilter, IgnoreMatcher, WorkspaceIndex,
    atomic_write, atomic_write_str, collect_categories, collect_tags, filter_articles, folder_hash,
    group_articles_by_month, load_cached_index, load_or_scan_workspace, normalize_rel_path,
    read_article_prefix, save_index, scan_single_article, scan_workspace, sort_articles,
};

/// Returns the crate identifier.
pub fn crate_name() -> &'static str {
    "naoi-store"
}
