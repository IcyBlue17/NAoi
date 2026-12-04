use anyhow::{Context, Result, bail};
use jiff::ZonedDateTime;
use rusty_s3::{Bucket, UrlStyle};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

/// Storage mode for pasted or inserted images.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImageMode {
    /// Save images relative to the article directory on local disk.
    #[default]
    Local,
    /// Upload images to an S3-compatible object store.
    S3,
}

/// Configuration for local image storage relative to an article.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalImageConfig {
    /// Directory template relative to the article parent directory.
    /// Supports `{article_stem}`.
    pub dir_template: String,
}

impl Default for LocalImageConfig {
    fn default() -> Self {
        Self {
            dir_template: "./{article_stem}".to_string(),
        }
    }
}

/// Non-secret configuration for S3-compatible image uploads.
///
/// Secrets (`access_key_id` and `secret_access_key`) are never stored here
/// and must reside only in a [`crate::CredentialStore`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct S3Settings {
    pub endpoint: String,
    pub region: String,
    pub bucket: String,
    pub public_url_prefix: String,
    pub path_style: bool,
    pub compress_webp: bool,
    pub max_edge_px: u32,
    pub key_template: String,
}

impl Default for S3Settings {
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

/// Combined image configuration suitable for persisting in settings JSON.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageConfig {
    pub mode: ImageMode,
    pub local: LocalImageConfig,
    pub s3: S3Settings,
}

impl S3Settings {
    /// Returns true when endpoint, region, and bucket are all non-empty.
    pub fn is_configured(&self) -> bool {
        !self.endpoint.trim().is_empty()
            && !self.region.trim().is_empty()
            && !self.bucket.trim().is_empty()
    }

    /// Returns the `rusty_s3` URL style matching `path_style`.
    pub fn url_style(&self) -> UrlStyle {
        if self.path_style {
            UrlStyle::Path
        } else {
            UrlStyle::VirtualHost
        }
    }

    /// Parses the configured S3 endpoint URL.
    pub fn endpoint_url(&self) -> Result<Url> {
        let trimmed = self.endpoint.trim();
        if trimmed.is_empty() {
            bail!("S3 endpoint must not be empty");
        }
        let parsed = Url::parse(trimmed)
            .with_context(|| format!("invalid S3 endpoint URL: {trimmed}"))?;
        match parsed.scheme() {
            "http" | "https" => Ok(parsed),
            scheme => bail!("unsupported S3 endpoint scheme: {scheme}"),
        }
    }

    /// Builds a `rusty_s3::Bucket` from the configured endpoint, style, bucket, and region.
    pub fn bucket(&self) -> Result<Bucket> {
        let endpoint = self.endpoint_url()?;
        let bucket = self.bucket.trim().to_string();
        if bucket.is_empty() {
            bail!("S3 bucket must not be empty");
        }
        let region = self.region.trim().to_string();
        if region.is_empty() {
            bail!("S3 region must not be empty");
        }
        Bucket::new(endpoint, self.url_style(), bucket, region)
            .map_err(|err| anyhow::anyhow!("invalid S3 bucket configuration: {err}"))
    }

    /// Builds the final public or CDN URL for an uploaded object key.
    ///
    /// If `public_url_prefix` is non-empty, joins it cleanly with `object_key`.
    /// Otherwise falls back to the bucket's object URL.
    pub fn public_url(&self, object_key: &str) -> Result<String> {
        let clean_key = validate_object_key(object_key)?;
        let prefix = self.public_url_prefix.trim();
        if !prefix.is_empty() {
            let mut base = parse_public_prefix(prefix)?;
            match base.scheme() {
                "http" | "https" => {}
                scheme => bail!("unsupported public_url_prefix scheme: {scheme}"),
            }
            base.set_query(None);
            base.set_fragment(None);
            if base.host_str().is_none_or(str::is_empty) {
                bail!("public_url_prefix has no host: {prefix}");
            }
            if !base.path().ends_with('/') {
                let path = format!("{}/", base.path());
                base.set_path(&path);
            }
            let encoded_key = encode_key_segments(&clean_key);
            let full_path = format!("{}{}", base.path(), encoded_key);
            base.set_path(&full_path);
            return Ok(base.to_string());
        }

        let bucket = self.bucket()?;
        Ok(bucket.object_url(&clean_key).to_string())
    }

    /// Formats an object key using `key_template` (or default template if empty).
    pub fn format_object_key(&self, bytes: &[u8], ext: &str) -> Result<String> {
        format_object_key(&self.key_template, bytes, ext)
    }

    /// Returns image processing options derived from these settings.
    pub fn image_process_options(&self) -> crate::compress::ImageProcessOptions {
        crate::compress::ImageProcessOptions {
            compress_webp: self.compress_webp,
            max_edge_px: self.max_edge_px,
            ..Default::default()
        }
    }
}

/// Parses a CDN prefix. A missing scheme defaults to https, and a leading
/// `//` is treated as scheme-relative.
fn parse_public_prefix(prefix: &str) -> Result<Url> {
    let with_scheme = if let Some(rest) = prefix.strip_prefix("//") {
        format!("https://{rest}")
    } else if prefix.starts_with('/') {
        bail!("public_url_prefix has no host: {prefix}");
    } else if prefix.contains("://") {
        prefix.to_string()
    } else {
        format!("https://{prefix}")
    };
    Url::parse(&with_scheme).with_context(|| format!("invalid public_url_prefix: {prefix}"))
}

/// Computes lowercase hexadecimal SHA-256 of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    hex::encode(digest)
}

/// Normalizes an image extension to lowercase ASCII alphanumeric characters.
pub fn normalize_extension(ext: &str) -> String {
    let cleaned: String = ext
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if cleaned.is_empty() {
        "png".to_string()
    } else {
        cleaned
    }
}

/// Validates and normalizes an S3 object key, rejecting empty keys and dot segments.
pub fn validate_object_key(key: &str) -> Result<String> {
    let trimmed = key.trim().replace('\\', "/");
    let segments: Vec<&str> = trimmed
        .split('/')
        .filter(|seg| !seg.is_empty())
        .collect();
    if segments.is_empty() {
        bail!("object key must not be empty");
    }
    for seg in &segments {
        if *seg == "." || *seg == ".." {
            bail!("object key must not contain '.' or '..' segments");
        }
    }
    Ok(segments.join("/"))
}

/// Formats an S3 object key from `template` using the current local year/month and SHA-256 of `bytes`.
pub fn format_object_key(template: &str, bytes: &[u8], ext: &str) -> Result<String> {
    let now = ZonedDateTime::now();
    let hash = sha256_hex(bytes);
    format_object_key_at(
        template,
        now.year(),
        now.month(),
        now.day(),
        &hash,
        ext,
    )
}

/// Formats an S3 object key from `template` with explicit date parts and SHA-256 hex digest.
pub fn format_object_key_at(
    template: &str,
    year: i16,
    month: i8,
    day: i8,
    sha256_hex: &str,
    ext: &str,
) -> Result<String> {
    let effective_template = if template.trim().is_empty() {
        "{year}/{month}/{hash}.{ext}"
    } else {
        template.trim()
    };
    let clean_ext = normalize_extension(ext);
    let hash8: String = sha256_hex.chars().take(8).collect();
    let year_str = format!("{year:04}");
    let month_str = format!("{month:02}");
    let day_str = format!("{day:02}");

    let rendered = effective_template
        .replace("{year}", &year_str)
        .replace("{month}", &month_str)
        .replace("{day}", &day_str)
        .replace("{hash}", sha256_hex)
        .replace("{hash8}", &hash8)
        .replace("{ext}", &clean_ext);

    validate_object_key(&rendered)
}

fn encode_key_segments(clean_key: &str) -> String {
    clean_key
        .split('/')
        .map(percent_encode_segment)
        .collect::<Vec<_>>()
        .join("/")
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(*byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod public_url_tests {
    use super::*;

    fn url_for(prefix: &str, key: &str) -> Result<String> {
        S3Settings {
            public_url_prefix: prefix.to_string(),
            ..Default::default()
        }
        .public_url(key)
    }

    #[test]
    fn bare_domain_defaults_to_https() {
        assert_eq!(url_for("icybit.cn", "a/b.png").unwrap(), "https://icybit.cn/a/b.png");
    }

    #[test]
    fn domain_with_path() {
        assert_eq!(url_for("icybit.cn/6767", "a.png").unwrap(), "https://icybit.cn/6767/a.png");
        assert_eq!(url_for("icybit.cn/6767/", "a.png").unwrap(), "https://icybit.cn/6767/a.png");
    }

    #[test]
    fn explicit_schemes_are_kept() {
        assert_eq!(
            url_for("https://cdn.example.com/x", "a.png").unwrap(),
            "https://cdn.example.com/x/a.png"
        );
        assert_eq!(
            url_for("http://cdn.example.com", "a.png").unwrap(),
            "http://cdn.example.com/a.png"
        );
    }

    #[test]
    fn scheme_relative_uses_https() {
        assert_eq!(url_for("//icybit.cn", "a.png").unwrap(), "https://icybit.cn/a.png");
    }

    #[test]
    fn rejects_other_schemes_and_empty_host() {
        assert!(url_for("ftp://icybit.cn", "a.png").is_err());
        assert!(url_for("https://", "a.png").is_err());
        assert!(url_for("/6767", "a.png").is_err());
    }

    #[test]
    fn key_segments_are_encoded() {
        assert_eq!(
            url_for("icybit.cn/p", "my dir/a b.png").unwrap(),
            "https://icybit.cn/p/my%20dir/a%20b.png"
        );
    }
}
