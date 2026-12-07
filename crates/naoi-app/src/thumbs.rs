// Small PNG previews of uploaded images, cached on disk by object URL.

use anyhow::{Context as _, Result};
use image::ImageReader;
use sha2::{Digest, Sha256};
use std::io::Cursor;
use std::path::{Path, PathBuf};

pub const THUMB_EDGE_PX: u32 = 160;

pub fn thumb_path(dir: &Path, url: &str) -> PathBuf {
    let digest = Sha256::digest(url.as_bytes());
    dir.join(format!("{}.png", &hex::encode(digest)[..24]))
}

/// Decodes `bytes` and writes a preview no larger than [`THUMB_EDGE_PX`] to `path`.
pub fn write_thumb(bytes: &[u8], path: &Path) -> Result<()> {
    let img = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .context("unknown image format")?
        .decode()
        .context("could not decode image")?;
    let small = img.thumbnail(THUMB_EDGE_PX, THUMB_EDGE_PX);
    let parent = path.parent().context("thumb path has no parent")?;
    std::fs::create_dir_all(parent)?;
    let tmp = path.with_extension("tmp");
    small
        .save_with_format(&tmp, image::ImageFormat::Png)
        .context("could not write thumbnail")?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_small_png() {
        let dir = tempfile::tempdir().unwrap();
        let mut big = Vec::new();
        image::DynamicImage::new_rgb8(800, 400)
            .write_to(&mut Cursor::new(&mut big), image::ImageFormat::Png)
            .unwrap();
        let path = thumb_path(dir.path(), "https://cdn/x.png");
        assert_eq!(path, thumb_path(dir.path(), "https://cdn/x.png"));
        assert_ne!(path, thumb_path(dir.path(), "https://cdn/y.png"));
        write_thumb(&big, &path).unwrap();
        let out = image::open(&path).unwrap();
        assert_eq!((out.width(), out.height()), (160, 80));
        assert!(write_thumb(b"not an image", &dir.path().join("bad.png")).is_err());
    }
}
