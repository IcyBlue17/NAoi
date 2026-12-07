use anyhow::{Context, Result, bail};
use jiff::ZonedDateTime;
use rusty_s3::{Bucket, UrlStyle};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

/// Default object key template for new buckets.
pub const DEFAULT_KEY_TEMPLATE: &str = "{dir}/{year}/{month}/{name}-{hash8}.{ext}";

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
            key_template: DEFAULT_KEY_TEMPLATE.to_string(),
        }
    }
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
        let parsed =
            Url::parse(trimmed).with_context(|| format!("invalid S3 endpoint URL: {trimmed}"))?;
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

    /// Formats an object key from `key_template` (or the default template if empty).
    pub fn format_object_key(&self, vars: &KeyVars) -> Result<String> {
        format_object_key(&self.key_template, vars)
    }

    /// True when keys from this template always contain the content hash, so an object
    /// that already exists under the key is the same image.
    pub fn key_is_content_addressed(&self) -> bool {
        let tpl = effective_template(&self.key_template);
        tpl.contains("{hash}") || tpl.contains("{hash8}")
    }

    /// The fixed part of the template before the first variable, used as the listing prefix.
    pub fn static_key_prefix(&self) -> String {
        let tpl = effective_template(&self.key_template);
        let fixed = tpl.split('{').next().unwrap_or_default();
        match fixed.rfind('/') {
            Some(i) => fixed[..=i].trim_start_matches('/').to_string(),
            None => String::new(),
        }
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
    let segments: Vec<&str> = trimmed.split('/').filter(|seg| !seg.is_empty()).collect();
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

/// Values substituted into an object key template.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyVars {
    pub year: i16,
    pub month: i8,
    pub day: i8,
    pub hour: i8,
    pub minute: i8,
    pub second: i8,
    pub timestamp: i64,
    /// Lowercase hex SHA-256 of the uploaded bytes.
    pub sha256_hex: String,
    /// Original file name without extension. Cleaned before use.
    pub name: String,
    /// Sub folder chosen at upload time, may be empty. Cleaned before use.
    pub dir: String,
    pub ext: String,
}

impl KeyVars {
    /// Variables for `bytes` at the current local time.
    pub fn now(bytes: &[u8], name: &str, dir: &str, ext: &str) -> Self {
        let now = ZonedDateTime::now();
        Self {
            year: now.year(),
            month: now.month(),
            day: now.day(),
            hour: now.hour(),
            minute: now.minute(),
            second: now.second(),
            timestamp: now.timestamp().as_second(),
            sha256_hex: sha256_hex(bytes),
            name: name.to_string(),
            dir: dir.to_string(),
            ext: ext.to_string(),
        }
    }
}

/// Template variables, for the settings help text.
pub const KEY_TEMPLATE_VARS: &[(&str, &str)] = &[
    ("{dir}", "上传时填的目录"),
    ("{name}", "原文件名"),
    ("{year} {month} {day}", "日期"),
    ("{hour} {minute} {second}", "时间"),
    ("{timestamp}", "Unix 秒数"),
    ("{hash8} {hash}", "内容哈希"),
    ("{ext}", "扩展名"),
];

fn effective_template(template: &str) -> &str {
    if template.trim().is_empty() {
        DEFAULT_KEY_TEMPLATE
    } else {
        template.trim()
    }
}

/// Turns a file name into something safe and readable in a URL: letters (any script),
/// digits, `-` and `_` are kept, everything else becomes `-`.
pub fn clean_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.trim().chars() {
        let keep = ch.is_alphanumeric() || ch == '-' || ch == '_';
        let next = if keep {
            ch.to_lowercase().next().unwrap_or(ch)
        } else {
            '-'
        };
        if next == '-' && (out.is_empty() || out.ends_with('-')) {
            continue;
        }
        out.push(next);
    }
    let trimmed = out.trim_end_matches('-');
    let limited: String = trimmed.chars().take(64).collect();
    if limited.is_empty() {
        "image".to_string()
    } else {
        limited
    }
}

/// Cleans every segment of a folder path with [`clean_name`] and drops empty ones.
pub fn clean_dir(dir: &str) -> String {
    dir.replace('\\', "/")
        .split('/')
        .map(str::trim)
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .map(clean_name)
        .collect::<Vec<_>>()
        .join("/")
}

/// Formats an S3 object key from `template` and `vars`.
pub fn format_object_key(template: &str, vars: &KeyVars) -> Result<String> {
    let clean_ext = normalize_extension(&vars.ext);
    let hash8: String = vars.sha256_hex.chars().take(8).collect();

    let rendered = effective_template(template)
        .replace("{dir}", &clean_dir(&vars.dir))
        .replace("{name}", &clean_name(&vars.name))
        .replace("{year}", &format!("{:04}", vars.year))
        .replace("{month}", &format!("{:02}", vars.month))
        .replace("{day}", &format!("{:02}", vars.day))
        .replace("{hour}", &format!("{:02}", vars.hour))
        .replace("{minute}", &format!("{:02}", vars.minute))
        .replace("{second}", &format!("{:02}", vars.second))
        .replace("{timestamp}", &vars.timestamp.to_string())
        .replace("{hash8}", &hash8)
        .replace("{hash}", &vars.sha256_hex)
        .replace("{ext}", &clean_ext);

    validate_object_key(&rendered)
}

/// Inserts `-suffix` before the extension of the last key segment.
pub fn key_with_suffix(key: &str, suffix: &str) -> String {
    let (dir, file) = match key.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, key),
    };
    let file = match file.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{suffix}.{ext}"),
        _ => format!("{file}-{suffix}"),
    };
    match dir {
        Some(d) => format!("{d}/{file}"),
        None => file,
    }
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
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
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
mod key_tests {
    use super::*;

    fn vars(name: &str, dir: &str) -> KeyVars {
        KeyVars {
            year: 2026,
            month: 3,
            day: 7,
            hour: 9,
            minute: 5,
            second: 1,
            timestamp: 1_772_874_301,
            sha256_hex: "abcdef0123456789".to_string(),
            name: name.to_string(),
            dir: dir.to_string(),
            ext: "PNG".to_string(),
        }
    }

    #[test]
    fn default_template_with_and_without_dir() {
        assert_eq!(
            format_object_key("", &vars("Screen Shot 2026", "posts/hello")).unwrap(),
            "posts/hello/2026/03/screen-shot-2026-abcdef01.png"
        );
        assert_eq!(
            format_object_key("", &vars("a", "")).unwrap(),
            "2026/03/a-abcdef01.png"
        );
    }

    #[test]
    fn all_variables() {
        let key = format_object_key(
            "img/{year}{month}{day}/{hour}{minute}{second}-{timestamp}-{hash}.{ext}",
            &vars("x", ""),
        )
        .unwrap();
        assert_eq!(key, "img/20260307/090501-1772874301-abcdef0123456789.png");
    }

    #[test]
    fn names_are_cleaned() {
        assert_eq!(clean_name("  Hello World?.final "), "hello-world-final");
        assert_eq!(clean_name("截图 2026"), "截图-2026");
        assert_eq!(clean_name("???"), "image");
        assert_eq!(clean_dir(" posts/../My Post/ "), "posts/my-post");
    }

    #[test]
    fn dir_cannot_escape() {
        let key = format_object_key("{dir}/{name}.{ext}", &vars("a", "../../etc")).unwrap();
        assert_eq!(key, "etc/a.png");
    }

    #[test]
    fn content_addressed_and_prefix() {
        let mut s = S3Settings::default();
        assert!(s.key_is_content_addressed());
        assert_eq!(s.static_key_prefix(), "");
        s.key_template = "blog/img/{name}.{ext}".to_string();
        assert!(!s.key_is_content_addressed());
        assert_eq!(s.static_key_prefix(), "blog/img/");
        s.key_template = "blog-{name}.{ext}".to_string();
        assert_eq!(s.static_key_prefix(), "");
    }

    #[test]
    fn suffix_goes_before_extension() {
        assert_eq!(key_with_suffix("a/b/c.png", "1a2b"), "a/b/c-1a2b.png");
        assert_eq!(key_with_suffix("c", "1a2b"), "c-1a2b");
    }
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
        assert_eq!(
            url_for("icybit.cn", "a/b.png").unwrap(),
            "https://icybit.cn/a/b.png"
        );
    }

    #[test]
    fn domain_with_path() {
        assert_eq!(
            url_for("icybit.cn/6767", "a.png").unwrap(),
            "https://icybit.cn/6767/a.png"
        );
        assert_eq!(
            url_for("icybit.cn/6767/", "a.png").unwrap(),
            "https://icybit.cn/6767/a.png"
        );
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
        assert_eq!(
            url_for("//icybit.cn", "a.png").unwrap(),
            "https://icybit.cn/a.png"
        );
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
