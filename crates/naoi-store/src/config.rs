use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::workspace::atomic_write;

/// Base data and config directories for NAoi persistence.
/// Tests can construct this pointing at a temporary directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDirs {
    pub data_dir: PathBuf,
    pub config_dir: PathBuf,
}

impl AppDirs {
    /// Creates an [`AppDirs`] with explicit `data_dir` and `config_dir`.
    pub fn new(data_dir: impl Into<PathBuf>, config_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
            config_dir: config_dir.into(),
        }
    }

    /// Creates an [`AppDirs`] rooted under `base` (`base/data` and `base/config`).
    pub fn from_base(base: impl AsRef<Path>) -> Self {
        let base = base.as_ref();
        Self {
            data_dir: base.join("data"),
            config_dir: base.join("config"),
        }
    }

    /// Resolves OS-standard user data and config directories via `dirs`.
    pub fn system() -> Result<Self> {
        let data_dir = dirs::data_dir()
            .or_else(dirs::data_local_dir)
            .context("could not resolve system user data directory")?;
        let config_dir = dirs::config_dir()
            .or_else(dirs::config_local_dir)
            .context("could not resolve system user config directory")?;
        Ok(Self {
            data_dir,
            config_dir,
        })
    }

    pub fn naoi_data_dir(&self) -> PathBuf {
        self.data_dir.join("naoi")
    }

    pub fn naoi_config_dir(&self) -> PathBuf {
        self.config_dir.join("naoi")
    }

    pub fn state_path(&self) -> PathBuf {
        self.naoi_data_dir().join("state.json")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.naoi_config_dir().join("settings.json")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.naoi_data_dir().join("cache")
    }

    pub fn cache_file(&self, folder_hash: &str) -> PathBuf {
        self.cache_dir().join(format!("{folder_hash}.json"))
    }

    pub fn repos_dir(&self) -> PathBuf {
        self.naoi_data_dir().join("repos")
    }

    pub fn repo_dir(&self, folder_hash: &str) -> PathBuf {
        self.repos_dir().join(folder_hash)
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.naoi_data_dir().join("versions")
    }

    pub fn versions_file(&self, folder_hash: &str) -> PathBuf {
        self.versions_dir().join(format!("{folder_hash}.json"))
    }

    pub fn upload_queue_dir(&self) -> PathBuf {
        self.naoi_data_dir().join("upload_queue")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeSetting {
    #[default]
    #[serde(alias = "day")]
    Day,
    #[serde(alias = "night")]
    Night,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImageMode {
    #[default]
    #[serde(alias = "local")]
    Local,
    #[serde(alias = "s3")]
    S3,
}

/// Non-secret S3 configuration persisted in `settings.json`.
/// Secret keys are never stored here and live exclusively in the OS keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct S3Config {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub public_url_prefix: String,
    pub path_style: bool,
    pub compress_webp: bool,
    pub max_edge_px: u32,
    pub key_template: String,
}

impl Default for S3Config {
    fn default() -> Self {
        Self {
            endpoint: String::new(),
            region: String::new(),
            bucket: String::new(),
            public_url_prefix: String::new(),
            path_style: false,
            compress_webp: true,
            max_edge_px: 1920,
            key_template: "{year}/{month}/{hash}.{ext}".to_string(),
        }
    }
}

/// Persistent session state stored at `<data_dir>/naoi/state.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub last_folder: Option<PathBuf>,
    pub last_article_rel_path: Option<String>,
    pub cursor_byte_offset: usize,
    pub scroll_y_offset: f32,
    pub left_sidebar_open: bool,
    pub right_sidebar_open: bool,
    /// Recently opened folders, newest first.
    pub recent: Vec<RecentLocation>,
    /// Set when the last open folder was on a remote host; `last_folder` is empty then.
    pub last_remote: Option<RemoteFolder>,
}

/// A folder on a remote host, as typed by the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteFolder {
    pub target: String,
    pub folder: String,
}

/// Maximum number of entries kept in [`AppState::recent`].
pub const MAX_RECENT_LOCATIONS: usize = 10;

/// A folder the user opened before, either on this machine or on a remote host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RecentLocation {
    Local { path: PathBuf },
    Remote { target: String, folder: String },
}

impl RecentLocation {
    /// Text shown for this entry in menus.
    pub fn label(&self) -> String {
        match self {
            Self::Local { path } => path.display().to_string(),
            Self::Remote { target, folder } => format!("{target}:{folder}"),
        }
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            last_folder: None,
            last_article_rel_path: None,
            cursor_byte_offset: 0,
            scroll_y_offset: 0.0,
            left_sidebar_open: true,
            right_sidebar_open: true,
            recent: Vec::new(),
            last_remote: None,
        }
    }
}

impl AppState {
    /// Moves `location` to the front of the recent list, dropping duplicates
    /// and anything past [`MAX_RECENT_LOCATIONS`].
    pub fn push_recent(&mut self, location: RecentLocation) {
        self.recent.retain(|r| r != &location);
        self.recent.insert(0, location);
        self.recent.truncate(MAX_RECENT_LOCATIONS);
    }

    pub fn load(dirs: &AppDirs) -> Result<Self> {
        load_state(dirs)
    }

    pub fn save(&self, dirs: &AppDirs) -> Result<()> {
        save_state(dirs, self)
    }
}

/// Persistent user settings stored at `<config_dir>/naoi/settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme_mode: ThemeSetting,
    pub focus_mode: bool,
    pub typewriter_mode: bool,
    pub focus_paragraph_mode: bool,
    /// Body text size in px set with zoom in and out. `None` follows the theme.
    pub editor_font_size: Option<f32>,
    pub custom_ignore_patterns: Vec<String>,
    pub image_mode: ImageMode,
    pub local_image_dir_template: String,
    pub s3: S3Config,
    /// Per host options for remote editing, matched by `target` when connecting.
    pub remote_hosts: Vec<RemoteHostSettings>,
}

/// Options for one remote host in `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteHostSettings {
    /// Same text the user types in the connect dialog, for example `user@example.com:22`.
    pub target: String,
    /// Existing server binary on the remote host; skips the download.
    pub server_path: Option<String>,
    pub port_forwards: Vec<PortForwardSetting>,
}

/// One port forward. Same shape as `naoi_remote::PortForward`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortForwardSetting {
    pub remote_port: u16,
    #[serde(default)]
    pub local_port: Option<u16>,
    #[serde(default)]
    pub remote_host: Option<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeSetting::Day,
            focus_mode: false,
            typewriter_mode: false,
            focus_paragraph_mode: false,
            editor_font_size: None,
            custom_ignore_patterns: Vec::new(),
            image_mode: ImageMode::Local,
            local_image_dir_template: "./{article_stem}".to_string(),
            s3: S3Config::default(),
            remote_hosts: Vec::new(),
        }
    }
}

impl AppSettings {
    /// Settings entry whose `target` equals `target` (ignoring surrounding spaces).
    pub fn remote_host(&self, target: &str) -> Option<&RemoteHostSettings> {
        let wanted = target.trim();
        self.remote_hosts.iter().find(|h| h.target.trim() == wanted)
    }

    pub fn load(dirs: &AppDirs) -> Result<Self> {
        load_settings(dirs)
    }

    pub fn save(&self, dirs: &AppDirs) -> Result<()> {
        save_settings(dirs, self)
    }
}

/// Loads [`AppState`] from `<data_dir>/naoi/state.json`, returning defaults if missing.
pub fn load_state(dirs: &AppDirs) -> Result<AppState> {
    let path = dirs.state_path();
    if !path.is_file() {
        return Ok(AppState::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("failed to read state file {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse state file {}", path.display()))
}

/// Atomically saves [`AppState`] to `<data_dir>/naoi/state.json`.
pub fn save_state(dirs: &AppDirs, state: &AppState) -> Result<()> {
    let path = dirs.state_path();
    let json = serde_json::to_vec_pretty(state).context("failed to serialize app state")?;
    atomic_write(&path, &json)
}

/// Loads [`AppSettings`] from `<config_dir>/naoi/settings.json`, returning defaults if missing.
pub fn load_settings(dirs: &AppDirs) -> Result<AppSettings> {
    let path = dirs.settings_path();
    if !path.is_file() {
        return Ok(AppSettings::default());
    }
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("failed to read settings file {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse settings file {}", path.display()))
}

/// Atomically saves [`AppSettings`] to `<config_dir>/naoi/settings.json`.
pub fn save_settings(dirs: &AppDirs, settings: &AppSettings) -> Result<()> {
    let path = dirs.settings_path();
    let json = serde_json::to_vec_pretty(settings).context("failed to serialize app settings")?;
    atomic_write(&path, &json)
}

#[cfg(test)]
mod recent_tests {
    use super::*;

    #[test]
    fn old_state_file_without_recent_loads() {
        let old = r#"{"last_folder":"/tmp/blog","last_article_rel_path":null,
            "cursor_byte_offset":3,"scroll_y_offset":0.0,
            "left_sidebar_open":true,"right_sidebar_open":false}"#;
        let state: AppState = serde_json::from_str(old).unwrap();
        assert!(state.recent.is_empty());
        assert_eq!(state.cursor_byte_offset, 3);
    }

    #[test]
    fn recent_round_trips_both_kinds() {
        let mut state = AppState::default();
        state.push_recent(RecentLocation::Local { path: "/a".into() });
        state.push_recent(RecentLocation::Remote {
            target: "me@host:22".into(),
            folder: "~/blog".into(),
        });
        let json = serde_json::to_string(&state).unwrap();
        assert!(json.contains(r#""kind":"remote""#));
        let back: AppState = serde_json::from_str(&json).unwrap();
        assert_eq!(back, state);
        assert_eq!(back.recent[1].label(), "/a");
        assert_eq!(back.recent[0].label(), "me@host:22:~/blog");
    }

    #[test]
    fn push_recent_dedupes_and_caps() {
        let mut state = AppState::default();
        for i in 0..15 {
            state.push_recent(RecentLocation::Local {
                path: format!("/d{i}").into(),
            });
        }
        assert_eq!(state.recent.len(), MAX_RECENT_LOCATIONS);
        state.push_recent(RecentLocation::Local {
            path: "/d10".into(),
        });
        assert_eq!(state.recent.len(), MAX_RECENT_LOCATIONS);
        assert_eq!(
            state.recent[0],
            RecentLocation::Local {
                path: "/d10".into()
            }
        );
    }

    #[test]
    fn old_settings_and_state_files_still_load() {
        let old_settings = r#"{"theme_mode":"night","custom_ignore_patterns":["a"]}"#;
        let settings: AppSettings = serde_json::from_str(old_settings).unwrap();
        assert!(settings.remote_hosts.is_empty());
        let old_state = r#"{"last_folder":"/x","cursor_byte_offset":3}"#;
        let state: AppState = serde_json::from_str(old_state).unwrap();
        assert!(state.last_remote.is_none());
        assert_eq!(state.last_folder, Some(PathBuf::from("/x")));
    }

    #[test]
    fn remote_hosts_parse_documented_shape() {
        let json = r#"{"remote_hosts":[
            {"target":"user@example.com:22","server_path":null,
             "port_forwards":[{"remote_port":1313},
                {"remote_port":4000,"local_port":14000,"remote_host":"localhost"}]}]}"#;
        let settings: AppSettings = serde_json::from_str(json).unwrap();
        let host = settings.remote_host(" user@example.com:22 ").unwrap();
        assert_eq!(host.server_path, None);
        assert_eq!(host.port_forwards.len(), 2);
        assert_eq!(host.port_forwards[0].local_port, None);
        assert_eq!(host.port_forwards[1].local_port, Some(14000));
        assert!(settings.remote_host("other").is_none());
        let back: AppSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn last_remote_round_trips() {
        let state = AppState {
            last_remote: Some(RemoteFolder {
                target: "me@h".into(),
                folder: "~/blog".into(),
            }),
            ..AppState::default()
        };
        let back: AppState = serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
        assert_eq!(back, state);
    }
}
