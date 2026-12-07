// Self-update: looks up the latest GitHub Release and, on macOS, installs it.
//
// Installing runs scripts/install-macos.sh (compiled in), which downloads the DMG,
// checks its checksum, the Developer ID signature and notarization, then prints
// `NAOI_READY`. The app quits on that line; the script waits for it to exit,
// replaces the bundle and opens the new version.

use anyhow::{Context as _, Result, bail};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const LATEST_RELEASE_URL: &str = "https://github.com/IcyBlue17/NAoi/releases/latest";
pub const INSTALL_SCRIPT: &str = include_str!("../../../scripts/install-macos.sh");
const READY_LINE: &str = "NAOI_READY";

/// `major.minor.patch` from "v1.2.3" or "1.2.3".
pub fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim();
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// The version in a `.../releases/tag/vX.Y.Z` URL.
pub fn version_from_release_url(url: &str) -> Option<String> {
    let (_, tag) = url.trim().trim_end_matches('/').rsplit_once("/tag/")?;
    parse_version(tag)?;
    Some(tag.trim_start_matches('v').to_string())
}

/// Asks GitHub which release is the latest, following the `releases/latest` redirect.
pub fn latest_version() -> Result<String> {
    let output = Command::new("curl")
        .args([
            "-fsSL",
            "--max-time",
            "20",
            "-o",
            "/dev/null",
            "-w",
            "%{url_effective}",
        ])
        .arg(LATEST_RELEASE_URL)
        .stdin(Stdio::null())
        .output()
        .context("无法运行 curl")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("无法访问 GitHub：{}", err.trim());
    }
    let url = String::from_utf8_lossy(&output.stdout);
    version_from_release_url(&url).with_context(|| format!("GitHub 返回了无法识别的地址：{url}"))
}

/// The `.app` bundle this process runs from, if any.
pub fn app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    bundle_of(&exe)
}

fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos_dir = exe.parent()?;
    let contents = macos_dir.parent()?;
    let bundle = contents.parent()?;
    let is_bundle = macos_dir.file_name()? == "MacOS"
        && contents.file_name()? == "Contents"
        && bundle.extension()? == "app";
    is_bundle.then(|| bundle.to_path_buf())
}

pub fn update_log_path() -> PathBuf {
    std::env::temp_dir().join("naoi-update.log")
}

/// Starts the installer for `version` and blocks until the new build is downloaded and
/// verified. On `Ok` the caller must quit; the installer then swaps the bundle at
/// `bundle` and relaunches it.
pub fn download_and_verify(version: &str, bundle: &Path) -> Result<()> {
    let log_path = update_log_path();
    let log = std::fs::File::create(&log_path).context("无法创建更新日志")?;
    let mut command = Command::new("/bin/bash");
    command
        .arg("-c")
        .arg(INSTALL_SCRIPT)
        .arg("naoi-update")
        .env("NAOI_VERSION", version)
        .env("NAOI_APP_PATH", bundle)
        .env("NAOI_WAIT_PID", std::process::id().to_string())
        .env("NAOI_RELAUNCH", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(log));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().context("无法启动安装脚本")?;
    let stdout = child.stdout.take().context("安装脚本没有输出")?;
    for line in BufReader::new(stdout).lines() {
        let line = line.unwrap_or_default();
        if line.trim() == READY_LINE {
            return Ok(());
        }
    }
    let status = child.wait().context("安装脚本异常退出")?;
    let mut log_text = String::new();
    if let Ok(mut f) = std::fs::File::open(&log_path) {
        let _ = f.read_to_string(&mut log_text);
    }
    let tail: Vec<&str> = log_text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.contains('#'))
        .collect();
    let tail = tail[tail.len().saturating_sub(4)..].join("\n");
    bail!("安装脚本失败（{status}）\n{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("1.10.3"), Some((1, 10, 3)));
        assert_eq!(parse_version("1.2"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("garbage", "0.1.0"));
    }

    #[test]
    fn release_url() {
        assert_eq!(
            version_from_release_url("https://github.com/IcyBlue17/NAoi/releases/tag/v0.2.0\n"),
            Some("0.2.0".to_string())
        );
        assert_eq!(
            version_from_release_url("https://github.com/IcyBlue17/NAoi/releases"),
            None
        );
    }

    #[test]
    fn bundle_detection() {
        assert_eq!(
            bundle_of(Path::new("/Applications/NAoi.app/Contents/MacOS/naoi-app")),
            Some(PathBuf::from("/Applications/NAoi.app"))
        );
        assert_eq!(bundle_of(Path::new("/repo/target/release/naoi-app")), None);
    }

    #[test]
    fn script_supports_in_app_updates() {
        for needle in [
            "NAOI_WAIT_PID",
            "NAOI_APP_PATH",
            "NAOI_RELAUNCH",
            READY_LINE,
        ] {
            assert!(INSTALL_SCRIPT.contains(needle), "{needle}");
        }
    }
}
