// Settings file, bucket profiles and where NAoi keeps its files.

use anyhow::{Context as _, Result};
use naoi_s3::{DEFAULT_PROFILE_ID, S3Settings};
use naoi_theme::ThemeMode;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::links::LinkFormat;

/// Folders NAoi reads and writes. Tests point this at a temporary directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
}

impl AppPaths {
    pub fn system() -> Result<Self> {
        let data = dirs::data_dir()
            .or_else(dirs::data_local_dir)
            .context("could not resolve the user data directory")?;
        let config = dirs::config_dir()
            .or_else(dirs::config_local_dir)
            .context("could not resolve the user config directory")?;
        Ok(Self {
            config_dir: config.join("naoi"),
            data_dir: data.join("naoi"),
        })
    }

    pub fn from_base(base: impl AsRef<Path>) -> Self {
        let base = base.as_ref();
        Self {
            config_dir: base.join("config"),
            data_dir: base.join("data"),
        }
    }

    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    pub fn history_file(&self, profile_id: &str) -> PathBuf {
        self.data_dir
            .join("history")
            .join(format!("{}.json", safe_file_stem(profile_id)))
    }

    pub fn thumbs_dir(&self) -> PathBuf {
        self.data_dir.join("thumbs")
    }
}

fn safe_file_stem(id: &str) -> String {
    let s: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "_".to_string() } else { s }
}

/// One bucket NAoi can upload to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    #[serde(flatten)]
    pub s3: S3Settings,
}

impl Profile {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            s3: S3Settings::default(),
        }
    }

    /// Name shown in the bucket switcher.
    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            self.name.trim().to_string()
        } else if !self.s3.bucket.trim().is_empty() {
            self.s3.bucket.trim().to_string()
        } else {
            "未命名".to_string()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub theme_mode: ThemeMode,
    pub profiles: Vec<Profile>,
    pub active_profile: String,
    /// What is put on the clipboard after an upload or a click on an image.
    pub copy_format: LinkFormat,
    /// Folder typed in the main window, substituted for `{dir}`.
    pub upload_dir: String,
    /// The single bucket of NAoi 0.3 and earlier. Read once and turned into a profile.
    #[serde(rename = "s3", skip_serializing, default)]
    legacy_s3: Option<S3Settings>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Day,
            profiles: Vec::new(),
            active_profile: String::new(),
            copy_format: LinkFormat::Markdown,
            upload_dir: String::new(),
            legacy_s3: None,
        }
    }
}

impl AppSettings {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        let path = paths.settings_file();
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        Self::from_json(&raw).with_context(|| format!("failed to parse {}", path.display()))
    }

    pub fn from_json(raw: &str) -> Result<Self> {
        let mut settings: Self = serde_json::from_str(raw)?;
        settings.migrate();
        Ok(settings)
    }

    fn migrate(&mut self) {
        if let Some(old) = self.legacy_s3.take()
            && self.profiles.is_empty()
            && old.is_configured()
        {
            let mut profile = Profile::new(DEFAULT_PROFILE_ID, old.bucket.clone());
            profile.s3 = old;
            self.profiles.push(profile);
        }
        self.fix_active();
    }

    /// Points `active_profile` at an existing profile when it does not.
    pub fn fix_active(&mut self) {
        if !self.profiles.iter().any(|p| p.id == self.active_profile) {
            self.active_profile = self
                .profiles
                .first()
                .map(|p| p.id.clone())
                .unwrap_or_default();
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<()> {
        let json = serde_json::to_vec_pretty(self).context("failed to serialize settings")?;
        write_atomic(&paths.settings_file(), &json)
    }

    pub fn active(&self) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == self.active_profile)
    }

    /// An id not used by any profile yet.
    pub fn new_profile_id(&self) -> String {
        let mut n = self.profiles.len() + 1;
        loop {
            let id = format!("bucket-{n}");
            if !self.profiles.iter().any(|p| p.id == id) {
                return id;
            }
            n += 1;
        }
    }
}

/// Writes through a temporary file in the same folder, then renames.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path.parent().context("path has no parent")?;
    fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;
    let tmp = parent.join(format!(
        ".{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("naoi")
    ));
    fs::write(&tmp, bytes).with_context(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_settings_become_the_default_profile() {
        let old = r#"{
            "theme_mode": "Night",
            "focus_mode": true,
            "image_mode": "S3",
            "s3": {
                "endpoint": "https://r2.example.com",
                "region": "auto",
                "bucket": "blog",
                "public_url_prefix": "img.example.com",
                "path_style": false,
                "compress_webp": true,
                "max_edge_px": 1600,
                "key_template": "{year}/{month}/{hash}.{ext}"
            },
            "remote_hosts": []
        }"#;
        let s = AppSettings::from_json(old).unwrap();
        assert_eq!(s.theme_mode, ThemeMode::Night);
        assert_eq!(s.profiles.len(), 1);
        let p = s.active().unwrap();
        assert_eq!(p.id, DEFAULT_PROFILE_ID);
        assert_eq!(p.label(), "blog");
        assert_eq!(p.s3.max_edge_px, 1600);
        assert_eq!(p.s3.key_template, "{year}/{month}/{hash}.{ext}");

        // Saving drops the old field, and loading again does not duplicate the profile.
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("\"s3\""));
        let again = AppSettings::from_json(&json).unwrap();
        assert_eq!(again.profiles, s.profiles);
    }

    #[test]
    fn empty_old_settings_add_no_profile() {
        let s = AppSettings::from_json(r#"{"s3": {"endpoint": ""}}"#).unwrap();
        assert!(s.profiles.is_empty());
        assert_eq!(s.active_profile, "");
    }

    #[test]
    fn round_trip_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::from_base(dir.path());
        assert_eq!(AppSettings::load(&paths).unwrap(), AppSettings::default());

        let mut s = AppSettings::default();
        s.profiles.push(Profile::new("a", "A"));
        s.profiles.push(Profile::new(s.new_profile_id(), "B"));
        s.active_profile = "missing".to_string();
        s.fix_active();
        assert_eq!(s.active_profile, "a");
        s.copy_format = LinkFormat::Html;
        s.save(&paths).unwrap();
        let loaded = AppSettings::load(&paths).unwrap();
        assert_eq!(loaded, s);
        assert_eq!(loaded.profiles[1].id, "bucket-2");
    }

    #[test]
    fn history_file_names_are_safe() {
        let paths = AppPaths::from_base("/x");
        assert_eq!(
            paths.history_file("../evil"),
            PathBuf::from("/x/data/history/___evil.json")
        );
    }
}
