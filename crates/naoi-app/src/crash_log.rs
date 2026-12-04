//! Writes every panic to a log file, so a crash in a release build (symbols stripped)
//! still says which thread panicked, where, and why.

use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::PathBuf;

/// File that panics are appended to: `~/Library/Logs/NAoi/panic.log` on macOS, the NAoi
/// data folder elsewhere.
pub fn panic_log_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs_home().map(|home| home.join("Library/Logs/NAoi/panic.log"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        naoi_store::AppDirs::system()
            .ok()
            .map(|d| d.naoi_data_dir().join("panic.log"))
    }
}

#[cfg(target_os = "macos")]
fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Text written for one panic.
pub fn panic_report(info: &std::panic::PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let thread_name = thread.name().unwrap_or("<unnamed>");
    let message = if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<non-string panic payload>".to_string()
    };
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "<unknown location>".to_string());
    let now = jiff::Timestamp::now();
    format!(
        "[{now}] NAoi {} panicked on thread '{thread_name}' at {location}:\n{message}\n\n",
        env!("CARGO_PKG_VERSION")
    )
}

/// Installs a panic hook that appends to [`panic_log_path`] and then runs the default hook.
pub fn install() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = panic_report(info);
        if let Some(path) = panic_log_path() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
                let _ = f.write_all(report.as_bytes());
            }
        }
        default_hook(info);
    }));
}
