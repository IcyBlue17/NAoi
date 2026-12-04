// Saves pasted images beside an article on the machine the server runs on.
// File naming matches the local image mode of the app: `{hash8}.{ext}`.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use naoi_store::atomic_write;
use sha2::{Digest, Sha256};

use crate::protocol::SavedImage;

pub fn save_local_image(
    article_path: &Path,
    dir_template: &str,
    bytes: &[u8],
    original_ext: &str,
) -> Result<SavedImage> {
    let stem = article_path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow::anyhow!("article path must include a file name"))?;
    let article_dir = match article_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let template = if dir_template.trim().is_empty() {
        "./{article_stem}"
    } else {
        dir_template.trim()
    };
    let segments = relative_segments(&template.replace("{article_stem}", stem))?;
    let mut dir = article_dir.to_path_buf();
    for seg in &segments {
        dir.push(seg);
    }
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create image directory: {}", dir.display()))?;

    let full_hash = hex::encode(Sha256::digest(bytes));
    let ext = normalize_ext(original_ext);
    for len in [8usize, 16] {
        let name = format!("{}.{ext}", &full_hash[..len]);
        let path = dir.join(&name);
        if path.exists() {
            let existing = fs::read(&path)
                .with_context(|| format!("failed to read existing image: {}", path.display()))?;
            if existing == bytes {
                return Ok(SavedImage {
                    abs_path: path.to_string_lossy().into_owned(),
                    markdown_link: link(&segments, &name),
                    sha256_hex: full_hash,
                    deduplicated: true,
                });
            }
            continue;
        }
        atomic_write(&path, bytes)?;
        return Ok(SavedImage {
            abs_path: path.to_string_lossy().into_owned(),
            markdown_link: link(&segments, &name),
            sha256_hex: full_hash,
            deduplicated: false,
        });
    }
    bail!("could not choose a file name for the image")
}

fn normalize_ext(ext: &str) -> String {
    let cleaned: String = ext
        .trim()
        .trim_start_matches('.')
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    if cleaned.is_empty() {
        "png".to_string()
    } else {
        cleaned
    }
}

fn relative_segments(raw: &str) -> Result<Vec<String>> {
    let normalized = raw.trim().replace('\\', "/");
    if normalized.starts_with('/') {
        bail!("image directory must be relative to the article directory");
    }
    if normalized.as_bytes().get(1) == Some(&b':')
        && normalized.as_bytes()[0].is_ascii_alphabetic()
    {
        bail!("image directory must not contain a drive letter");
    }
    let mut out = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => bail!("image directory must not contain '..'"),
            p => out.push(p.to_string()),
        }
    }
    Ok(out)
}

fn link(segments: &[String], name: &str) -> String {
    if segments.is_empty() {
        format!("./{name}")
    } else {
        format!("./{}/{name}", segments.join("/"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_deduplicates() {
        let dir = tempfile::tempdir().unwrap();
        let article = dir.path().join("post.md");
        let a = save_local_image(&article, "", b"abc", "PNG").unwrap();
        assert!(!a.deduplicated);
        assert!(a.markdown_link.starts_with("./post/"));
        assert!(a.markdown_link.ends_with(".png"));
        let b = save_local_image(&article, "", b"abc", "png").unwrap();
        assert!(b.deduplicated);
        assert_eq!(a.abs_path, b.abs_path);
    }

    #[test]
    fn rejects_parent_template() {
        let dir = tempfile::tempdir().unwrap();
        assert!(save_local_image(&dir.path().join("a.md"), "../x", b"1", "png").is_err());
    }
}
