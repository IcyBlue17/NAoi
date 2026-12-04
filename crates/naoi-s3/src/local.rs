use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use tempfile::NamedTempFile;

use crate::config::{normalize_extension, sha256_hex};

/// Result of saving an image to the local filesystem beside an article.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedLocalImage {
    pub abs_path: PathBuf,
    pub markdown_link: String,
    pub sha256_hex: String,
    pub deduplicated: bool,
}

/// Saves an image atomically beside `article_path` using `dir_template` (default `./{article_stem}`)
/// and an 8-character content SHA-256 prefix filename `{hash8}.{ext}`.
///
/// Identical bytes in the target directory are deduplicated without rewriting the file.
pub fn save_local_image(
    article_path: &Path,
    dir_template: &str,
    bytes: &[u8],
    original_ext: &str,
) -> Result<SavedLocalImage> {
    let article_stem = article_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("article_path must include a valid file name"))?;

    let article_dir = match article_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };

    let effective_template = if dir_template.trim().is_empty() {
        "./{article_stem}"
    } else {
        dir_template.trim()
    };

    let expanded = effective_template.replace("{article_stem}", article_stem);
    let clean_segments = parse_relative_dir_segments(&expanded)?;

    let mut abs_dir = article_dir.to_path_buf();
    for segment in &clean_segments {
        abs_dir.push(segment);
    }

    fs::create_dir_all(&abs_dir)
        .with_context(|| format!("failed to create image directory: {}", abs_dir.display()))?;

    let full_hash = sha256_hex(bytes);
    let ext = normalize_extension(original_ext);

    let hash8 = &full_hash[..8];
    let candidate_name = format!("{hash8}.{ext}");
    let mut abs_path = abs_dir.join(&candidate_name);
    let mut chosen_name = candidate_name;

    if abs_path.exists() {
        let existing = fs::read(&abs_path)
            .with_context(|| format!("failed to read existing image: {}", abs_path.display()))?;
        if existing == bytes {
            let markdown_link = format_markdown_link(&clean_segments, &chosen_name);
            return Ok(SavedLocalImage {
                abs_path,
                markdown_link,
                sha256_hex: full_hash,
                deduplicated: true,
            });
        }
        // Rare 8-hex collision with distinct content: disambiguate with 16 hex chars.
        let hash16 = &full_hash[..16];
        chosen_name = format!("{hash16}.{ext}");
        abs_path = abs_dir.join(&chosen_name);
        if abs_path.exists() {
            let existing16 = fs::read(&abs_path).with_context(|| {
                format!("failed to read existing image: {}", abs_path.display())
            })?;
            if existing16 == bytes {
                let markdown_link = format_markdown_link(&clean_segments, &chosen_name);
                return Ok(SavedLocalImage {
                    abs_path,
                    markdown_link,
                    sha256_hex: full_hash,
                    deduplicated: true,
                });
            }
        }
    }

    atomic_write(&abs_path, bytes)?;
    let markdown_link = format_markdown_link(&clean_segments, &chosen_name);

    Ok(SavedLocalImage {
        abs_path,
        markdown_link,
        sha256_hex: full_hash,
        deduplicated: false,
    })
}

/// Atomically writes `bytes` to `target_path` by writing a temporary file in the same
/// directory, syncing it to disk, and renaming into place.
pub(crate) fn atomic_write(target_path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = match target_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory: {}", parent.display()))?;

    let mut tmp = NamedTempFile::new_in(parent)
        .with_context(|| format!("failed to create temp file in {}", parent.display()))?;
    tmp.write_all(bytes)
        .with_context(|| format!("failed to write temp file for {}", target_path.display()))?;
    tmp.as_file()
        .sync_all()
        .with_context(|| format!("failed to sync temp file for {}", target_path.display()))?;
    tmp.persist(target_path)
        .map_err(|err| err.error)
        .with_context(|| format!("failed to persist {}", target_path.display()))?;
    Ok(())
}

fn parse_relative_dir_segments(raw: &str) -> Result<Vec<String>> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.starts_with('/') {
        bail!("dir_template must be relative to the article directory");
    }
    if normalized.as_bytes().get(1) == Some(&b':')
        && normalized
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
    {
        bail!("dir_template must not be a drive-qualified path");
    }

    let mut segments = Vec::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            bail!("dir_template must not contain parent '..' traversal");
        }
        segments.push(part.to_string());
    }
    Ok(segments)
}

fn format_markdown_link(dir_segments: &[String], filename: &str) -> String {
    if dir_segments.is_empty() {
        format!("./{filename}")
    } else {
        format!("./{}/{filename}", dir_segments.join("/"))
    }
}
