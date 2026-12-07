use super::*;
use crate::links::LinkFormat;
use crate::settings::{AppPaths, AppSettings, Profile};
use gpui_kit::{
    AppContext, Bounds, ClipboardItem, Entity, Image as GpuiImage, ImageFormat as GpuiImageFormat,
    InputEvent as _, Point, TestAppContext, WindowHandle,
    base::Root,
    px, size,
    test::{TestAppContextExt, TestWindowExt},
};
use naoi_s3::{CredentialVault, MemoryCredentialVault, S3Credentials, S3Settings};
use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tempfile::TempDir;

type Objects = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Path-style S3 stand-in: HEAD, PUT, GET (object or list), DELETE.
struct MockS3 {
    addr: String,
    port: u16,
    objects: Objects,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockS3 {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let objects: Objects = Arc::new(Mutex::new(HashMap::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let (objs, stop) = (objects.clone(), shutdown.clone());
        let handle = thread::spawn(move || {
            while !stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        serve(stream, &objs);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            addr: format!("http://127.0.0.1:{port}"),
            port,
            objects,
            shutdown,
            handle: Some(handle),
        }
    }

    fn put(&self, key: &str, bytes: Vec<u8>) {
        self.objects
            .lock()
            .unwrap()
            .insert(format!("/blog/{key}"), bytes);
    }

    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .objects
            .lock()
            .unwrap()
            .keys()
            .map(|k| k.trim_start_matches("/blog/").to_string())
            .collect();
        keys.sort();
        keys
    }
}

impl Drop for MockS3 {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn serve(mut stream: TcpStream, objects: &Objects) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 8192];
    let header_end = loop {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos + 4;
                }
            }
        }
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split_whitespace();
    let method = first.next().unwrap_or_default().to_string();
    let target = first.next().unwrap_or_default().to_string();
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let len: usize = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end..].to_vec();
    while body.len() < len {
        match stream.read(&mut tmp) {
            Ok(0) | Err(_) => break,
            Ok(n) => body.extend_from_slice(&tmp[..n]),
        }
    }
    let mut objs = objects.lock().unwrap();
    let (status, payload): (&str, Vec<u8>) = match method.as_str() {
        "HEAD" if objs.contains_key(path) => ("200 OK", Vec::new()),
        "HEAD" => ("404 Not Found", Vec::new()),
        "PUT" => {
            objs.insert(path.to_string(), body);
            ("200 OK", Vec::new())
        }
        "DELETE" => {
            objs.remove(path);
            ("204 No Content", Vec::new())
        }
        "GET" if query.contains("list-type=2") => {
            let mut keys: Vec<(&String, usize)> = objs.iter().map(|(k, v)| (k, v.len())).collect();
            keys.sort();
            let contents: String = keys
                .iter()
                .enumerate()
                .map(|(i, (k, n))| {
                    format!(
                        "<Contents><Key>{}</Key><LastModified>2026-11-{:02}T08:00:00.000Z</LastModified><Size>{n}</Size></Contents>",
                        k.trim_start_matches("/blog/"),
                        i + 1
                    )
                })
                .collect();
            let xml = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>blog</Name><KeyCount>{}</KeyCount><IsTruncated>false</IsTruncated>{contents}</ListBucketResult>",
                keys.len()
            );
            ("200 OK", xml.into_bytes())
        }
        "GET" => match objs.get(path) {
            Some(b) => ("200 OK", b.clone()),
            None => ("404 Not Found", Vec::new()),
        },
        _ => ("405 Method Not Allowed", Vec::new()),
    };
    drop(objs);
    let mut resp = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    )
    .into_bytes();
    if method != "HEAD" {
        resp.extend_from_slice(&payload);
    }
    let _ = stream.write_all(&resp);
    let _ = stream.flush();
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::DynamicImage::new_rgb8(w, h)
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn profile_for(server: &MockS3) -> Profile {
    let mut p = Profile::new("main", "博客");
    p.s3 = S3Settings {
        endpoint: server.addr.clone(),
        region: "us-east-1".to_string(),
        bucket: "blog".to_string(),
        public_url_prefix: "img.example.com".to_string(),
        path_style: true,
        ..S3Settings::default()
    };
    p
}

struct Harness {
    handle: WindowHandle<Root>,
    app: Entity<NaoiApp>,
    paths: AppPaths,
    vault: Arc<MemoryCredentialVault>,
    _dir: TempDir,
}

fn open(cx: &mut TestAppContext, settings: Option<AppSettings>) -> Harness {
    open_sized(cx, settings, 700.0)
}

fn open_sized(cx: &mut TestAppContext, settings: Option<AppSettings>, height: f32) -> Harness {
    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::from_base(dir.path());
    let vault = Arc::new(MemoryCredentialVault::new());
    if let Some(s) = settings {
        for p in &s.profiles {
            vault
                .store_for(&p.id)
                .save(&S3Credentials::new("AK", "SK"))
                .unwrap();
        }
        s.save(&paths).unwrap();
    }
    let (p2, v2) = (paths.clone(), vault.clone());
    let (handle, app) = cx.update(|cx| {
        init_app(cx).unwrap();
        let bounds = Bounds::new(Point::default(), size(px(900.0), px(height)));
        let (window, app) = gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..default_window_options(cx)
            },
            cx,
            |window, cx| cx.new(|cx| NaoiApp::new_with_services(window, p2, v2, cx)),
        )
        .unwrap();
        (window.downcast::<Root>().unwrap(), app)
    });
    Harness {
        handle,
        app,
        paths,
        vault,
        _dir: dir,
    }
}

fn settings_with(server: &MockS3) -> AppSettings {
    let mut s = AppSettings::default();
    s.profiles.push(profile_for(server));
    s.fix_active();
    s
}

fn clipboard_text(cx: &mut TestAppContext) -> String {
    cx.update(|cx| {
        cx.read_from_clipboard()
            .and_then(|i| i.text())
            .unwrap_or_default()
    })
}

async fn wait_until(cx: &mut TestAppContext, h: &Harness, mut done: impl FnMut(&NaoiApp) -> bool) {
    let app = h.app.clone();
    cx.wait_for(
        h.handle.into(),
        Duration::from_secs(10),
        move |window, cx| {
            window.render_frame(cx);
            let ok = done(app.read(cx));
            if !ok {
                thread::sleep(Duration::from_millis(5));
            }
            ok
        },
    )
    .await;
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

#[gpui_kit::test]
fn without_a_bucket_the_window_asks_for_one(cx: &mut TestAppContext) {
    let h = open(cx, None);
    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("drop-zone").is_none());
        assert!(window.try_find("no-profile").is_some());
        window.click("add-first-profile", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings").is_some());
        let view = &h.app.read(cx).settings_view;
        assert_eq!(view.profiles.len(), 1);
        assert_eq!(view.selected, Some(0));

        // Saving with empty fields is refused.
        window.click("settings-save", cx);
        window.render_frame(cx);
        let msg = window
            .find("settings-message")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(msg.contains("Endpoint"), "{msg}");

        window.click("settings-endpoint", cx);
        window.input("https://abc.r2.cloudflarestorage.com", cx);
        window.click("settings-region", cx);
        window.input("auto", cx);
        window.click("settings-bucket", cx);
        window.input("pics", cx);
        window.click("settings-access-key", cx);
        window.input("AKIA1", cx);
        window.click("settings-secret-key", cx);
        window.input("SECRET1", cx);
        window.click("settings-save", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings").is_none());
        assert!(window.try_find("drop-zone").is_some());
        assert_eq!(window.find("profile-tab-0").label(), Some("pics"));
    })
    .unwrap();

    let saved = AppSettings::load(&h.paths).unwrap();
    assert_eq!(saved.profiles.len(), 1);
    assert_eq!(saved.active_profile, saved.profiles[0].id);
    let raw = std::fs::read_to_string(h.paths.settings_file()).unwrap();
    assert!(!raw.contains("SECRET1"));
    let creds = h
        .vault
        .store_for(&saved.profiles[0].id)
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(creds.secret_access_key, "SECRET1");
}

#[gpui_kit::test]
async fn drop_uploads_copies_markdown_and_records_history(cx: &mut TestAppContext) {
    let server = MockS3::start();
    let mut settings = settings_with(&server);
    settings.upload_dir = "posts/hello".to_string();
    let h = open(cx, Some(settings));
    wait_until(cx, &h, |app| !app.is_listing()).await;

    let files = tempfile::tempdir().unwrap();
    let a = write_file(files.path(), "Cover Image.png", &png(64, 48));
    let b = write_file(files.path(), "notes.txt", b"not an image");
    let c = write_file(files.path(), "diagram.png", &png(8, 8));

    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("list-empty").label(), Some("还没有图片"));
        let pos = window.find("drop-zone").bounds().center();
        let paths = gpui_kit::ExternalPaths(vec![a.clone(), b.clone(), c.clone()].into());
        window.dispatch_event(
            gpui_kit::FileDropEvent::Entered {
                position: pos,
                paths,
            }
            .to_platform_input(),
            cx,
        );
        window.render_frame(cx);
        window.dispatch_event(
            gpui_kit::FileDropEvent::Submit { position: pos }.to_platform_input(),
            cx,
        );
    })
    .unwrap();

    wait_until(cx, &h, |app| {
        app.jobs().is_empty() && app.items().len() == 2
    })
    .await;

    let keys = server.keys();
    assert_eq!(keys.len(), 2);
    assert!(
        keys.iter().all(|k| k.starts_with("posts/hello/")),
        "{keys:?}"
    );
    assert!(
        keys.iter()
            .any(|k| k.contains("/cover-image-") && k.ends_with(".webp"))
    );

    let copied = clipboard_text(cx);
    let lines: Vec<&str> = copied.lines().collect();
    assert_eq!(lines.len(), 2, "{copied}");
    assert!(lines[0].starts_with("![Cover Image](https://img.example.com/posts/hello/"));
    assert!(lines[1].starts_with("![diagram](https://img.example.com/posts/hello/"));

    let settings = AppSettings::load(&h.paths).unwrap();
    assert_eq!(settings.upload_dir, "posts/hello");
    let history = crate::library::load_history(&h.paths.history_file("main"));
    assert_eq!(history.len(), 2);
    assert!(
        history
            .iter()
            .any(|e| e.original_name == "Cover Image.png" && e.width == 64)
    );

    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        let status = window
            .find("status")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(status.contains("已上传 2 张"), "{status}");
        assert!(
            status.contains("跳过") || status.contains("Markdown"),
            "{status}"
        );
        assert_eq!(window.find("item-count").label(), Some("2 张"));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn pasted_screenshot_is_uploaded_with_the_chosen_format(cx: &mut TestAppContext) {
    let server = MockS3::start();
    let mut settings = settings_with(&server);
    settings.copy_format = LinkFormat::Url;
    let h = open(cx, Some(settings));
    wait_until(cx, &h, |app| !app.is_listing()).await;

    cx.update(|cx| {
        cx.write_to_clipboard(ClipboardItem::new_image(&GpuiImage::from_bytes(
            GpuiImageFormat::Png,
            png(20, 10),
        )))
    });
    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("upload-dir", cx);
        window.input("shots", cx);
        // An image on the clipboard is uploaded even while the folder box has focus.
        window.press("secondary-v", cx);
    })
    .unwrap();
    wait_until(cx, &h, |app| app.items().len() == 1).await;
    assert_eq!(AppSettings::load(&h.paths).unwrap().upload_dir, "shots");

    let copied = clipboard_text(cx);
    assert!(
        copied.starts_with("https://img.example.com/shots/"),
        "{copied}"
    );
    assert!(copied.contains("/image-"), "{copied}");
    assert!(!copied.contains("!["));

    // Plain text on the clipboard is not an image.
    cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("hello".to_string())));
    cx.update_window(h.handle.into(), |_, window, cx| {
        window.click("drop-target", cx);
        window.press("secondary-v", cx);
        window.render_frame(cx);
        assert_eq!(window.find("status").label(), Some("剪贴板里没有图片"));
    })
    .unwrap();
}

#[gpui_kit::test]
async fn list_search_copy_and_delete(cx: &mut TestAppContext) {
    let server = MockS3::start();
    server.put("2026/01/alpha.png", png(4, 4));
    server.put("2026/02/beta.webp", png(4, 4));
    server.put("2026/03/readme.txt", b"x".to_vec());
    let h = open(cx, Some(settings_with(&server)));
    wait_until(cx, &h, |app| !app.is_listing() && app.items().len() == 2).await;

    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        // Newest first; the text file is left out.
        assert_eq!(window.find("item-0").label(), Some("2026/02/beta.webp"));
        assert_eq!(window.find("item-1").label(), Some("2026/01/alpha.png"));

        window.click("item-1", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(
        clipboard_text(cx),
        "![alpha](https://img.example.com/2026/01/alpha.png)"
    );

    cx.update_window(h.handle.into(), |_, window, cx| {
        window.click("copy-url-0", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(
        clipboard_text(cx),
        "https://img.example.com/2026/02/beta.webp"
    );

    cx.update_window(h.handle.into(), |_, window, cx| {
        window.click("search", cx);
        window.input("alp", cx);
    })
    .unwrap();
    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(h.app.read(cx).visible_items().len(), 1);
        assert_eq!(window.find("item-count").label(), Some("1 / 2 张"));
        assert_eq!(window.find("item-0").label(), Some("2026/01/alpha.png"));

        window.click("delete-0", cx);
        window.render_frame(cx);
        assert!(window.try_find("confirm-delete-0").is_some());
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("confirm-delete-0").is_none());

        window.click("delete-0", cx);
        window.render_frame(cx);
        window.click("confirm-delete-0", cx);
    })
    .unwrap();
    wait_until(cx, &h, |app| app.items().len() == 1).await;
    assert_eq!(server.keys(), ["2026/02/beta.webp", "2026/03/readme.txt"]);
}

#[gpui_kit::test]
async fn switching_buckets_lists_the_other_bucket(cx: &mut TestAppContext) {
    let first = MockS3::start();
    let second = MockS3::start();
    first.put("a.png", png(2, 2));
    second.put("b.png", png(2, 2));
    second.put("c.png", png(2, 2));
    let mut settings = settings_with(&first);
    let mut other = profile_for(&second);
    other.id = "second".to_string();
    other.name = "备用".to_string();
    settings.profiles.push(other);
    let h = open(cx, Some(settings));
    wait_until(cx, &h, |app| !app.is_listing() && app.items().len() == 1).await;

    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(window.find("profile-tab-1").label(), Some("备用"));
        window.click("profile-tab-1", cx);
    })
    .unwrap();
    wait_until(cx, &h, |app| !app.is_listing() && app.items().len() == 2).await;
    assert_eq!(
        AppSettings::load(&h.paths).unwrap().active_profile,
        "second"
    );
}

#[gpui_kit::test]
fn settings_theme_and_template_preview(cx: &mut TestAppContext) {
    let server = MockS3::start();
    let h = open_sized(cx, Some(settings_with(&server)), 1100.0);
    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-,", cx);
        window.render_frame(cx);
        let preview = window
            .find("settings-key-preview")
            .label()
            .unwrap_or_default()
            .to_string();
        assert!(preview.contains("screenshot-"), "{preview}");

        window.click("settings-template", cx);
        window.press("secondary-a", cx);
        window.input("shots/{name}.{ext}", cx);
    })
    .unwrap();
    cx.update_window(h.handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("settings-key-preview").label(),
            Some("shots/screenshot.webp")
        );

        window.click("settings-tab-general", cx);
        window.render_frame(cx);
        window.click("settings-theme-night", cx);
        window.click("settings-format-HTML", cx);
        window.click("settings-save", cx);
        window.render_frame(cx);
        let app = h.app.read(cx);
        assert_eq!(app.settings().theme_mode, naoi_theme::ThemeMode::Night);
        assert_eq!(app.settings().copy_format, LinkFormat::Html);
        assert_eq!(
            app.settings().profiles[0].s3.key_template,
            "shots/{name}.{ext}"
        );
        assert_eq!(
            naoi_theme::NaoiTheme::active(cx).mode,
            naoi_theme::ThemeMode::Night
        );

        // Escape closes settings without saving.
        window.press("secondary-,", cx);
        window.render_frame(cx);
        h.app
            .update(cx, |app, cx| app.settings_view.remove_selected(window, cx));
        window.press("escape", cx);
        window.render_frame(cx);
        assert!(window.try_find("settings").is_none());
        assert_eq!(h.app.read(cx).settings().profiles.len(), 1);
    })
    .unwrap();
}

#[test]
fn menus_list_buckets() {
    let menus = crate::menus::build_menus(&crate::menus::MenuState {
        profiles: vec!["a".to_string(), "b".to_string()],
        active: Some(1),
    });
    let names: Vec<String> = menus.iter().map(|m| m.name.to_string()).collect();
    assert!(names.contains(&"文件".to_string()));
    assert!(names.contains(&"视图".to_string()));
}
