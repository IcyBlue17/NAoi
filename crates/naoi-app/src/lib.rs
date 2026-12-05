pub mod backend;
pub mod crash_log;
pub mod bars;
pub mod frontmatter_card;
pub mod menus;
pub mod overlay;
pub mod remote_dialog;
pub mod remote_passwords;
pub mod settings_modal;
pub mod ui;
pub mod updater;
pub mod workspace;

use anyhow::{Context, bail};
use gpui_kit::{App, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use naoi_editor::NaoiEditor;
use naoi_theme::NaoiTheme;
use std::borrow::Cow;

pub use bars::{ArticleSortMode, ExternalConflict, RightSidebarTab};
pub use overlay::{
    CMD_COMMIT_TO_GIT, CMD_CONNECT_REMOTE, CMD_COPY_RICH_TEXT, CMD_DISCONNECT_REMOTE, CMD_EXPORT_HTML, CMD_FIND_REPLACE, CMD_NEW_ARTICLE,
    CMD_OPEN_SETTINGS, CMD_SEARCH_ARTICLES, CMD_TAG_VERSION, CMD_TOGGLE_EMPTY_STATE,
    CMD_TOGGLE_FOCUS_MODE, CMD_TOGGLE_LEFT_SIDEBAR, CMD_TOGGLE_OUTLINE,
    CMD_TOGGLE_PARAGRAPH_FOCUS, CMD_TOGGLE_RIGHT_SIDEBAR, CMD_TOGGLE_S3_PANEL,
    CMD_TOGGLE_SOURCE_MODE, CMD_TOGGLE_THEME, CMD_TOGGLE_TYPEWRITER_MODE, CommandId, OverlayMode,
};
pub use workspace::{NaoiApp, actions, register_keybindings};

const JETBRAINS_MONO_REGULAR: &[u8] =
    include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf");
const JETBRAINS_MONO_MEDIUM: &[u8] =
    include_bytes!("../../../assets/fonts/JetBrainsMono-Medium.ttf");
const JETBRAINS_MONO_BOLD: &[u8] = include_bytes!("../../../assets/fonts/JetBrainsMono-Bold.ttf");
const JETBRAINS_MONO_ITALIC: &[u8] =
    include_bytes!("../../../assets/fonts/JetBrainsMono-Italic.ttf");

pub fn embedded_fonts() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(JETBRAINS_MONO_REGULAR),
        Cow::Borrowed(JETBRAINS_MONO_MEDIUM),
        Cow::Borrowed(JETBRAINS_MONO_BOLD),
        Cow::Borrowed(JETBRAINS_MONO_ITALIC),
    ]
}

pub fn register_embedded_fonts(cx: &App) -> anyhow::Result<()> {
    naoi_theme::register_fonts(cx, embedded_fonts())
        .context("failed to register built-in JetBrains Mono font weights")
}

pub fn verify_jetbrains_mono_loaded(cx: &App) -> anyhow::Result<()> {
    let names = cx.text_system().all_font_names();
    if !names
        .iter()
        .any(|name| name == "JetBrains Mono" || name.contains("JetBrains Mono"))
    {
        bail!("JetBrains Mono font was not found in registered text system fonts");
    }
    Ok(())
}

pub fn init_app(cx: &mut App) -> anyhow::Result<()> {
    gpui_kit::init(cx);
    register_embedded_fonts(cx)?;
    NaoiTheme::day().apply(cx);
    NaoiEditor::register_keybindings(cx);
    register_keybindings(cx);
    Ok(())
}

pub fn default_window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(
            None,
            size(px(1160.0), px(760.0)),
            cx,
        )),
        titlebar: Some(TitlebarOptions {
            title: Some("NAoi".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.0), px(11.0))),
        }),
        window_min_size: Some(size(px(760.0), px(520.0))),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        AnyWindowHandle, AppContext, Bounds, ClipboardItem, ElementInputHandler, Entity,
        Image as GpuiImage, ImageFormat as GpuiImageFormat, InputEvent, Point, Rgba,
        TestAppContext, WindowHandle, base::Root, px, rgba, size,
        test::{TestAppContextExt, TestEventExt, TestInput, TestQueryExt, TestWindowExt},
    };
    use naoi_s3::{CredentialStore, MemoryCredentialStore, S3Credentials};
    use naoi_store::{AppDirs, VersionKind, WorkspaceEvent};
    use naoi_theme::ThemeMode;
    use std::fs;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::Duration;
    use tempfile::TempDir;

    fn open_naoi_window_with_services(
        cx: &mut TestAppContext,
        app_dirs: AppDirs,
        cred_store: Arc<dyn CredentialStore>,
    ) -> (WindowHandle<Root>, Entity<NaoiApp>) {
        cx.update(|cx| {
            init_app(cx).expect("app initialization should succeed");
            let bounds = Bounds::new(Point::default(), size(px(1160.0), px(760.0)));
            let (window, app) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..default_window_options(cx)
                },
                cx,
                |window, cx| cx.new(|cx| NaoiApp::new_with_services(window, app_dirs, cred_store, cx)),
            )
            .expect("test window should open");
            (window.downcast::<Root>().expect("base root"), app)
        })
    }

    fn open_naoi_window(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<NaoiApp>, TempDir) {
        let dir = tempfile::tempdir().expect("temp app dir");
        let dirs = AppDirs::from_base(dir.path());
        let creds = Arc::new(MemoryCredentialStore::new());
        let (handle, app) = open_naoi_window_with_services(cx, dirs, creds);
        (handle, app, dir)
    }

    fn assert_rgba_eq(actual: gpui_kit::Hsla, expected_rgba: u32) {
        let converted = Rgba::from(actual);
        let expected = rgba(expected_rgba);
        assert!((converted.r - expected.r).abs() < 0.01);
        assert!((converted.g - expected.g).abs() < 0.01);
        assert!((converted.b - expected.b).abs() < 0.01);
        assert!((converted.a - expected.a).abs() < 0.01);
    }

    fn minimal_1x1_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }

    fn init_git_repo_with_file(dir: &Path, rel: &str, content: &str) {
        let repo = gix::init(dir).expect("gix init");
        let full = dir.join(rel);
        if let Some(p) = full.parent() {
            fs::create_dir_all(p).unwrap();
        }
        fs::write(&full, content).unwrap();
        let blob = repo.write_blob(content.as_bytes()).unwrap().detach();
        let mut editor = repo.edit_tree(repo.empty_tree().id).unwrap();
        editor
            .upsert(rel, gix::object::tree::EntryKind::Blob, blob)
            .unwrap();
        let tree_id = editor.write().unwrap().detach();
        let sig = gix::actor::Signature {
            name: "Tester".into(),
            email: "tester@example.com".into(),
            time: gix::date::Time {
                seconds: 1_700_000_000,
                offset: 0,
            },
        };
        let mut tbuf = gix::date::parse::TimeBuf::default();
        let sig_ref = sig.to_ref(&mut tbuf);
        repo.commit_as(
            sig_ref,
            sig_ref,
            "HEAD",
            "initial commit",
            tree_id,
            std::iter::empty::<gix::ObjectId>(),
        )
        .unwrap();
    }

    struct MockS3Server {
        addr: String,
        port: u16,
        objects: Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>>,
        force_down: Arc<AtomicBool>,
        shutdown: Arc<AtomicBool>,
        handle: Option<JoinHandle<()>>,
    }

    impl MockS3Server {
        fn start() -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock S3");
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let addr = format!("http://127.0.0.1:{port}");
            let objects = Arc::new(Mutex::new(std::collections::HashMap::new()));
            let force_down = Arc::new(AtomicBool::new(false));
            let shutdown = Arc::new(AtomicBool::new(false));

            let srv_objects = Arc::clone(&objects);
            let srv_down = Arc::clone(&force_down);
            let srv_shutdown = Arc::clone(&shutdown);

            let handle = thread::spawn(move || {
                while !srv_shutdown.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            handle_s3_conn(stream, &srv_objects, srv_down.load(Ordering::Acquire));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });

            Self {
                addr,
                port,
                objects,
                force_down,
                shutdown,
                handle: Some(handle),
            }
        }

        fn set_down(&self, down: bool) {
            self.force_down.store(down, Ordering::Release);
        }

        fn object_count(&self) -> usize {
            self.objects.lock().unwrap().len()
        }
    }

    impl Drop for MockS3Server {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Release);
            let _ = TcpStream::connect(("127.0.0.1", self.port));
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn handle_s3_conn(
        mut stream: TcpStream,
        objects: &Arc<Mutex<std::collections::HashMap<String, Vec<u8>>>>,
        down: bool,
    ) {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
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
        let header_text = String::from_utf8_lossy(&buf[..header_end]);
        let mut lines = header_text.split("\r\n");
        let req_line = lines.next().unwrap_or_default();
        let mut parts = req_line.split_whitespace();
        let method = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        let path = target.split('?').next().unwrap_or_default().to_string();

        let mut content_len = 0usize;
        for line in lines {
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("content-length")
            {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }

        let mut body = buf[header_end..].to_vec();
        while body.len() < content_len {
            let need = content_len - body.len();
            let mut chunk = vec![0u8; need.min(16384)];
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => body.extend_from_slice(&chunk[..n]),
            }
        }
        body.truncate(content_len);

        if down {
            let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndown";
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            return;
        }

        match method {
            "HEAD" => {
                let exists = objects.lock().unwrap().contains_key(&path);
                let status = if exists { "200 OK" } else { "404 Not Found" };
                let resp = format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                let _ = stream.write_all(resp.as_bytes());
            }
            "PUT" => {
                objects.lock().unwrap().insert(path, body);
                let resp = "HTTP/1.1 200 OK\r\nETag: \"ok\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
            _ => {
                let resp = "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
        }
        let _ = stream.flush();
    }

    // -------------------------------------------------------------------------
    // Step 0 Regression Tests
    // -------------------------------------------------------------------------

    #[gpui_kit::test]
    fn embedded_fonts_and_window_options_conform_to_spec(cx: &mut TestAppContext) {
        let fonts = embedded_fonts();
        assert_eq!(fonts.len(), 4);
        for bytes in &fonts {
            assert!(bytes.len() > 1024);
        }

        cx.update(|cx| {
            init_app(cx).expect("init_app should succeed");
            let _ = cx
                .text_system()
                .resolve_font(&gpui_kit::font("JetBrains Mono"));

            let opts = default_window_options(cx);
            assert_eq!(opts.window_min_size, Some(size(px(760.0), px(520.0))));
            let bounds = opts
                .window_bounds
                .expect("default bounds should be set")
                .get_bounds();
            assert_eq!(bounds.size, size(px(1160.0), px(760.0)));
            let tb = opts.titlebar.expect("titlebar options should be set");
            assert_eq!(tb.title, Some("NAoi".into()));
            assert!(tb.appears_transparent);
            assert_eq!(tb.traffic_light_position, Some(point(px(12.0), px(11.0))));
        });
    }

    #[gpui_kit::test]
    fn toggle_tool_and_focus_mode_via_keybinding(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);

            assert!(!app.read(cx).is_focus_mode());
            assert!(window.find("titlebar").visible());
            assert_eq!(window.find("titlebar-path").label(), Some("NAoi"));
            assert_eq!(window.find("titlebar-save-status").label(), Some("已保存"));
            assert!(window.find("left-sidebar").visible());
            assert!(window.find("right-sidebar").visible());
            assert!(window.find("status-bar").visible());
            assert_eq!(window.find("status-word-count").label(), Some("0 字"));
            assert_eq!(window.find("status-draft").label(), Some("草稿"));
            assert_eq!(
                window.find("status-unmarked-changes").label(),
                Some("未标记改动 0 处")
            );
            assert_eq!(app.read(cx).editor().read(cx).style().max_width_px, None);

            window.press("secondary-\\", cx);

            assert!(app.read(cx).is_focus_mode());
            assert!(window.try_find("titlebar").is_none());
            assert!(window.find("focus-titlebar-spacer").visible());
            assert!(window.try_find("left-sidebar").is_none());
            assert!(window.try_find("right-sidebar").is_none());
            assert!(window.try_find("status-bar").is_none());
            assert_eq!(
                app.read(cx).editor().read(cx).style().max_width_px,
                Some(680.0)
            );

            window.press("secondary-\\", cx);

            assert!(!app.read(cx).is_focus_mode());
            assert!(window.find("titlebar").visible());
            assert!(window.find("left-sidebar").visible());
            assert!(window.find("right-sidebar").visible());
            assert!(window.find("status-bar").visible());
            assert_eq!(app.read(cx).editor().read(cx).style().max_width_px, None);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn toggle_day_and_night_theme_updates_palette(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(NaoiTheme::active(cx).mode, ThemeMode::Day);
            assert_rgba_eq(app.read(cx).palette().bg_editor, 0xFAF6EFFF);
            assert_rgba_eq(app.read(cx).editor().read(cx).style().bg, 0xFAF6EFFF);

            window.press("secondary-shift-p", cx);
            window.input("主题", cx);
            window.press("enter", cx);

            assert!(!app.read(cx).is_overlay_open());
            assert_eq!(NaoiTheme::active(cx).mode, ThemeMode::Night);
            assert_rgba_eq(app.read(cx).palette().bg_editor, 0x2A2420FF);
            assert_rgba_eq(app.read(cx).editor().read(cx).style().bg, 0x2A2420FF);

            window.press("secondary-shift-p", cx);
            window.input("主题", cx);
            window.press("enter", cx);

            assert_eq!(NaoiTheme::active(cx).mode, ThemeMode::Day);
            assert_rgba_eq(app.read(cx).palette().bg_editor, 0xFAF6EFFF);
            assert_rgba_eq(app.read(cx).editor().read(cx).style().bg, 0xFAF6EFFF);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn toggle_left_sidebar_with_keybinding_and_safe_open_folder(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let left = window.find("left-sidebar");
            assert!(left.visible());
            assert!((left.bounds().size.width - px(220.0)).abs() < px(1.0));
            assert_eq!(window.find("left-sidebar-header").label(), Some("文章"));
            assert_eq!(
                window.find("left-sidebar-empty").label(),
                Some("尚未打开文件夹")
            );
            assert_eq!(
                window.find("open-folder-button").label(),
                Some("打开文件夹")
            );
            assert_eq!(window.find("right-sidebar-header").label(), Some("版本"));
            assert_eq!(window.find("right-sidebar-empty").label(), Some("暂无版本"));

            window.click("open-folder-button", cx);
            assert_eq!(app.read(cx).folder_dialog_requests(), 1);

            window.press("secondary-b", cx);
            assert!(!app.read(cx).is_left_sidebar_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("left-sidebar").is_none());

            window.press("secondary-b", cx);
            assert!(app.read(cx).is_left_sidebar_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let left = window.find("left-sidebar");
            assert!(left.visible());
            assert!((left.bounds().size.width - px(220.0)).abs() < px(1.0));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn command_palette_search_empty_state_and_source_mode(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);

            window.press("secondary-shift-p", cx);
            assert!(app.read(cx).is_overlay_open());
            assert_eq!(
                window.find("overlay-input").placeholder(),
                Some("输入命令")
            );
            assert_eq!(
                window.find_by_label(CMD_TOGGLE_FOCUS_MODE).selected(),
                Some(true)
            );

            window.press("down", cx);
            assert_eq!(
                window.find_by_label(CMD_TOGGLE_THEME).selected(),
                Some(true)
            );
            window.press("up", cx);
            assert_eq!(
                window.find_by_label(CMD_TOGGLE_FOCUS_MODE).selected(),
                Some(true)
            );

            window.input("空态", cx);
            assert_eq!(
                app.read(cx).overlay_selected_command(),
                Some(CommandId::ToggleEmptyArticleState)
            );
            window.press("enter", cx);

            assert!(!app.read(cx).is_overlay_open());
            assert!(!app.read(cx).is_article_selected());
            assert_eq!(
                window.find("empty-article-state").label(),
                Some("选择或新建一篇文章")
            );

            window.press("secondary-shift-p", cx);
            assert!(app.read(cx).is_overlay_open());
            window.press("escape", cx);
            assert!(!app.read(cx).is_overlay_open());

            window.press("secondary-p", cx);
            assert!(app.read(cx).is_overlay_open());
            assert_eq!(
                window.find("overlay-input").placeholder(),
                Some("搜索文章")
            );
            assert_eq!(
                window.find("article-search-empty").label(),
                Some("尚未打开文件夹")
            );
            window.press("escape", cx);
            assert!(!app.read(cx).is_overlay_open());

            window.press("secondary-shift-p", cx);
            window.input("空态", cx);
            window.press("enter", cx);
            assert!(app.read(cx).is_article_selected());

            assert!(!app.read(cx).editor().read(cx).is_source_mode());
            window.press("secondary-/", cx);
            assert!(app.read(cx).editor().read(cx).is_source_mode());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn typing_and_ime_input_updates_statusbar_word_count(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("status-word-count").label(), Some("0 字"));

            window.input("Hello 世界", cx);
            assert_eq!(app.read(cx).char_count(), 7);
            assert_eq!(window.find("status-word-count").label(), Some("7 字"));

            let editor = app.read(cx).editor().clone();
            let bounds = window.find("naoi-editor").bounds();
            {
                let mut input = TestInput::new(ElementInputHandler::new(bounds, editor), window);
                input.compose_text(None, "nihao", None, cx);
                assert_eq!(app.read(cx).char_count(), 12);
                input.commit_text("你好", cx);
            }
            assert_eq!(app.read(cx).char_count(), 9);
            assert_eq!(window.find("status-word-count").label(), Some("9 字"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn focus_mode_edge_slideout_and_idle_word_count(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);
        let win_handle: AnyWindowHandle = handle.into();

        cx.update_window(win_handle, |_, window, cx| {
            window.render_frame(cx);
            window.press("secondary-\\", cx);
            assert!(app.read(cx).is_focus_mode());
            assert!(window.try_find("focus-left-sidebar").is_none());
            assert!(window.try_find("focus-right-sidebar").is_none());

            window.hover("focus-left-edge-zone", cx);
            assert!(app.read(cx).is_focus_left_slideout_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(win_handle, |_, window, cx| {
            window.render_frame(cx);
            let left = window.find("focus-left-sidebar");
            assert!(left.visible());
            assert!((left.bounds().size.width - px(220.0)).abs() < px(1.0));

            window.pointer_move(point(px(120.0), px(200.0)), None, cx);
            assert!(app.read(cx).is_focus_left_slideout_open());

            window.hover("editor-area", cx);
            assert!(!app.read(cx).is_focus_left_slideout_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(win_handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("focus-left-sidebar").is_none());

            window.hover("focus-right-edge-zone", cx);
            assert!(app.read(cx).is_focus_right_slideout_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(win_handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("focus-right-sidebar").visible());
            window.hover("editor-area", cx);
            assert!(!app.read(cx).is_focus_right_slideout_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(win_handle, |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("focus-right-sidebar").is_none());

            window.click("naoi-editor", cx);
            window.input("一二三", cx);
            assert!(!app.read(cx).is_focus_idle_word_count_visible());
            assert!(window.try_find("focus-idle-word-count").is_none());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(1500));
        cx.run_until_parked();

        cx.update_window(win_handle, |_, window, cx| {
            assert!(app.read(cx).is_focus_idle_word_count_visible());
            window.render_frame(cx);
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(450));
        cx.run_until_parked();

        cx.update_window(win_handle, |_, window, cx| {
            window.render_frame(cx);
            let idle = window.find("focus-idle-word-count");
            assert!(idle.visible());
            assert_eq!(idle.label(), Some("3 字"));

            window.input("四", cx);
            assert!(!app.read(cx).is_focus_idle_word_count_visible());
            assert!(window.try_find("focus-idle-word-count").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn titlebar_path_save_status_and_remaining_commands(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);

            app.update(cx, |this, cx| {
                this.set_title_segments(
                    vec![
                        "我的博客".into(),
                        "2026".into(),
                        "冬天的第一杯热可可".into(),
                    ],
                    cx,
                );
            });
            window.render_frame(cx);
            assert_eq!(
                window.find("titlebar-path").label(),
                Some("我的博客 › 2026 › 冬天的第一杯热可可")
            );

            let editor = app.read(cx).editor().clone();
            editor.update(cx, |_, cx| {
                cx.emit(naoi_editor::EditorEvent::SavedStateChanged { saving: true });
            });
        })
        .unwrap();

        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("titlebar-save-status").label(), Some("保存中"));

            let editor = app.read(cx).editor().clone();
            editor.update(cx, |_, cx| {
                cx.emit(naoi_editor::EditorEvent::SavedStateChanged { saving: false });
            });
        })
        .unwrap();

        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("titlebar-save-status").label(), Some("已保存"));

            window.press("secondary-shift-p", cx);
            window.input("右侧", cx);
            window.press("enter", cx);
            assert!(!app.read(cx).is_right_sidebar_open());
        })
        .unwrap();

        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("right-sidebar").is_none());

            window.press("secondary-shift-p", cx);
            window.input("搜索", cx);
            window.press("enter", cx);
            assert_eq!(app.read(cx).overlay_mode(), Some(OverlayMode::ArticleSearch));
            assert_eq!(
                window.find("overlay-input").placeholder(),
                Some("搜索文章")
            );
            assert_eq!(
                window.find("article-search-empty").label(),
                Some("尚未打开文件夹")
            );

            window.click_at("overlay-backdrop", point(px(20.0), px(20.0)), cx);
            assert!(!app.read(cx).is_overlay_open());
        })
        .unwrap();
    }

    // -------------------------------------------------------------------------
    // Steps 1-6 Full Integration Tests
    // -------------------------------------------------------------------------

    #[gpui_kit::test]
    fn workspace_open_month_groups_filters_search_and_new_article(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();

        fs::write(
            root.join("2026-12-01-hot-cocoa.md"),
            "---\ntitle: 冬天的热可可\ndate: 2026-12-01\ntags: [随笔, 生活]\ndraft: true\n---\n\n正文内容\n",
        )
        .unwrap();
        fs::write(
            root.join("2026-11-15-rust-gpui.md"),
            "+++\ntitle = \"Rust 随想\"\ndate = \"2026-11-15\"\ntags = [\"Rust\"]\ndraft = false\n+++\n\n第二篇正文\n",
        )
        .unwrap();
        fs::write(
            root.join("2026-10-03-notes.md"),
            "# 秋天笔记\n\n从文件名推断日期\n",
        )
        .unwrap();

        let (handle, app, _tmp) = open_naoi_window(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
            });
            window.render_frame(cx);

            assert!(!app.read(cx).is_article_selected());
            assert_eq!(
                window.find("empty-article-state").label(),
                Some("选择或新建一篇文章")
            );
            assert_eq!(window.find(("month-group", 0usize)).label(), Some("2026 年 12 月"));
            assert_eq!(window.find(("month-group", 1usize)).label(), Some("2026 年 11 月"));
            assert_eq!(window.find(("month-group", 2usize)).label(), Some("2026 年 10 月"));

            // Filter by draft tab
            window.click("filter-tab-draft", cx);
            assert!(window.try_find_by_label("冬天的热可可").is_some());
            assert!(window.try_find_by_label("Rust 随想").is_none());

            // Filter by published tab
            window.click("filter-tab-published", cx);
            assert!(window.try_find_by_label("Rust 随想").is_some());
            assert!(window.try_find_by_label("冬天的热可可").is_none());

            // Return to all and filter by tag
            window.click("filter-tab-all", cx);
            window.click(("tag-chip", 0usize), cx);
            assert!(window.try_find_by_label("Rust 随想").is_some());
            assert!(window.try_find_by_label("冬天的热可可").is_none());
            window.click("tag-chip-all", cx);

            // Sort toggle switches between 发布时间 and 最近修改
            assert_eq!(window.find("sort-mode-toggle").label(), Some("发布时间"));
            window.click("sort-mode-toggle", cx);
            assert_eq!(window.find("sort-mode-toggle").label(), Some("最近修改"));
            window.click("sort-mode-toggle", cx);

            // Cmd+P article search opens matched article
            window.press("secondary-p", cx);
            window.input("热可可", cx);
            window.press("enter", cx);
            assert!(!app.read(cx).is_overlay_open());
            assert_eq!(
                app.read(cx).current_article_rel_path(),
                Some("2026-12-01-hot-cocoa.md")
            );
            assert!(
                window
                    .find("titlebar-path")
                    .label()
                    .unwrap()
                    .contains("2026-12-01-hot-cocoa.md")
            );

            // Cmd+N scaffolds new article following recent YAML template and opens it
            window.press("secondary-n", cx);
            window.render_frame(cx);
            let new_rel = app
                .read(cx)
                .current_article_rel_path()
                .expect("new article selected")
                .to_string();
            assert!(new_rel.ends_with(".md"));
            assert!(root.join(&new_rel).is_file());
            assert_eq!(app.read(cx).workspace_articles().len(), 4);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn front_matter_info_card_surgical_edits_preserve_body_bytes(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let body = "\n# Heading\n\nKeep *exact* formatting:\n  - item 1\n  - item 2\n\nTrailing line.\n";
        let doc = format!(
            "---\n# keep comment\ntitle: \"Original Title\"\ndate: 2026-12-04\ntags: [\"alpha\"]\ncategories: [\"Tech\"]\ndraft: true\nauthor: NaoiAuthor\n---\n{body}"
        );
        fs::write(root.join("2026-12-04-post.md"), &doc).unwrap();
        fs::write(
            root.join("2026-12-03-other.md"),
            "---\ntitle: Other\ntags: [rust, notes]\ncategories: [Life]\n---\nOther\n",
        )
        .unwrap();

        let (handle, app, _tmp) = open_naoi_window(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-post.md", Some(window), cx);
            });
            window.render_frame(cx);

            assert!(window.find("front-matter-card").visible());
            assert_eq!(window.find("status-draft").label(), Some("草稿"));

            // Edit title via Info Card
            window.click("fm-title-input", cx);
            window.press("secondary-a", cx);
            window.input("新标题", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);

            // Add suggested workspace tag
            window.click(("fm-tag-suggest", 0usize), cx);

            // Toggle draft -> published switch
            window.click("fm-draft-switch", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("status-draft").label(), Some("已发布"));

            // Expand extra fields
            window.click("fm-more-fields-toggle", cx);
            assert!(window.find(("fm-extra-row", 0usize)).visible());

            // Toggle Front Matter raw source visibility inside editor
            window.click("fm-toggle-source", cx);
            assert!(
                app.read(cx)
                    .editor()
                    .read(cx)
                    .is_front_matter_visible_in_editor()
            );
            assert!(window.try_find("front-matter-card").is_none());

            // Return to Info Card
            window.click("fm-toggle-card-btn", cx);
            assert!(window.find("front-matter-card").visible());

            // Flush save and verify body bytes and YAML comment are untouched
            app.update(cx, |this, cx| this.flush_current_article_save(cx));
            let saved = fs::read_to_string(root.join("2026-12-04-post.md")).unwrap();
            assert!(saved.contains("# keep comment"));
            assert!(saved.contains("title: \"新标题\""));
            assert!(saved.contains("draft: false"));
            assert!(saved.ends_with(body));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn external_change_auto_reload_and_conflict_bar(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let initial = "---\ntitle: Watch Test\n---\nInitial body\n";
        fs::write(root.join("2026-12-04-watch.md"), initial).unwrap();

        let (handle, app, _tmp) = open_naoi_window(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-watch.md", Some(window), cx);
            });
            window.render_frame(cx);

            // No unsaved edits -> auto-reload on external change
            let external_v1 = "---\ntitle: Watch Test\n---\nExternal v1\n";
            fs::write(root.join("2026-12-04-watch.md"), external_v1).unwrap();
            app.update(cx, |this, cx| {
                this.simulate_external_event_for_test(
                    WorkspaceEvent::OpenFileModifiedExternally {
                        rel_path: "2026-12-04-watch.md".to_string(),
                        new_disk_content: external_v1.to_string(),
                    },
                    cx,
                );
            });
            window.render_frame(cx);
            assert!(!app.read(cx).has_external_conflict());
            assert_eq!(app.read(cx).editor().read(cx).text(), external_v1);

            // With unsaved local edits -> show conflict bar
            window.click("naoi-editor", cx);
            window.input("本地改动", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            let external_v2 = "---\ntitle: Watch Test\n---\nExternal v2\n";
            fs::write(root.join("2026-12-04-watch.md"), external_v2).unwrap();
            app.update(cx, |this, cx| {
                this.simulate_external_event_for_test(
                    WorkspaceEvent::OpenFileModifiedExternally {
                        rel_path: "2026-12-04-watch.md".to_string(),
                        new_disk_content: external_v2.to_string(),
                    },
                    cx,
                );
            });
            window.render_frame(cx);
            assert!(window.find("conflict-bar").visible());
            assert_eq!(window.find("conflict-bar-label").label(), Some("外部已修改"));

            // Keep local overwrites disk with local content
            window.click("conflict-keep-btn", cx);
            assert!(!app.read(cx).has_external_conflict());
            assert!(
                fs::read_to_string(root.join("2026-12-04-watch.md"))
                    .unwrap()
                    .contains("本地改动")
            );

            // Trigger conflict again and reload from disk
            window.click("naoi-editor", cx);
            window.input("再次改动", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            let external_v3 = "---\ntitle: Watch Test\n---\nExternal v3\n";
            fs::write(root.join("2026-12-04-watch.md"), external_v3).unwrap();
            app.update(cx, |this, cx| {
                this.simulate_external_event_for_test(
                    WorkspaceEvent::OpenFileModifiedExternally {
                        rel_path: "2026-12-04-watch.md".to_string(),
                        new_disk_content: external_v3.to_string(),
                    },
                    cx,
                );
            });
            window.render_frame(cx);
            window.click("conflict-reload-btn", cx);
            assert!(!app.read(cx).has_external_conflict());
            assert_eq!(app.read(cx).editor().read(cx).text(), external_v3);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn autosave_tag_timeline_diff_restore_and_git_commit(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        let v0 = "---\ntitle: Versioned\n---\n\nFirst paragraph.\n";
        init_git_repo_with_file(root, "2026-12-04-ver.md", v0);

        let (handle, app, _tmp) = open_naoi_window(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-ver.md", Some(window), cx);
            });
            window.render_frame(cx);
            assert!(app.read(cx).is_git_repo());
            assert!(window.find("git-commit-button").visible());

            // Edit buffer -> triggers saving state
            window.click("naoi-editor", cx);
            window.input("Second sentence. ", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("titlebar-save-status").label(), Some("保存中"));
        })
        .unwrap();

        // Wait for 1s autosave debounce
        cx.executor().advance_clock(Duration::from_millis(1100));
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("titlebar-save-status").label(), Some("已保存"));
            assert!(
                fs::read_to_string(root.join("2026-12-04-ver.md"))
                    .unwrap()
                    .contains("Second sentence.")
            );

            // Cmd+S tag version "初稿"
            window.press("secondary-s", cx);
            window.input("初稿", cx);
            window.click("tag-confirm-btn", cx);
            window.render_frame(cx);

            assert_eq!(
                window.find("status-unmarked-changes").label(),
                Some("未标记改动 0 处")
            );
            assert_eq!(window.find(("timeline-group", 0usize)).label(), Some("今天"));

            // Make another edit -> unmarked changes > 0
            window.click("naoi-editor", cx);
            window.input("Extra edit. ", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_ne!(
                window.find("status-unmarked-changes").label(),
                Some("未标记改动 0 处")
            );

            // Commit to git
            window.click("git-commit-button", cx);
            window.input("发布前提交", cx);
            window.click("git-commit-confirm-btn", cx);
            window.render_frame(cx);

            let entries: Vec<_> = app
                .read(cx)
                .timeline_sections()
                .iter()
                .flat_map(|s| s.entries.iter())
                .collect();
            assert!(entries.iter().any(|e| e.kind == VersionKind::Tagged));
            assert!(entries.iter().any(|e| e.kind == VersionKind::Commit));

            // Click Tagged entry in timeline to enter inline paragraph diff, then Esc exits
            let tagged_idx = entries
                .iter()
                .position(|e| e.kind == VersionKind::Tagged)
                .unwrap();
            window.click(("version-item", tagged_idx), cx);
            assert!(app.read(cx).editor().read(cx).is_version_diff_active());
            assert!(window.find("naoi-version-diff").visible());
            window.press("escape", cx);
            assert!(!app.read(cx).editor().read(cx).is_version_diff_active());

            // Enter diff on tagged entry again and restore it
            window.click(("version-item", tagged_idx), cx);
            window.click("restore-version-button", cx);
            window.render_frame(cx);
            assert!(!app.read(cx).editor().read(cx).is_version_diff_active());
            assert!(!app.read(cx).editor().read(cx).text().contains("Extra edit."));
            assert!(!fs::read_to_string(root.join("2026-12-04-ver.md"))
                .unwrap()
                .contains("Extra edit."));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn local_and_s3_image_paste_mock_server_and_retry(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        fs::write(
            root.join("2026-12-04-img.md"),
            "---\ntitle: Image Post\n---\n\nBody\n",
        )
        .unwrap();

        let mock_s3 = MockS3Server::start();
        let (handle, app, app_tmp) = open_naoi_window(cx);
        let dirs = AppDirs::from_base(app_tmp.path());

        let png = minimal_1x1_png();
        let img = GpuiImage::from_bytes(GpuiImageFormat::Png, png);

        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-img.md", Some(window), cx);
            });
            window.render_frame(cx);

            // 1. Local image paste
            cx.write_to_clipboard(ClipboardItem::new_image(&img));
            window.click("naoi-editor", cx);
            window.press("secondary-v", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let text_after_local = app.read(cx).editor().read(cx).text();
            assert!(text_after_local.contains("./2026-12-04-img/"));
            assert!(root.join("2026-12-04-img").is_dir());

            // 2. Open settings (Cmd+,) and configure S3
            window.press("secondary-,", cx);
            assert!(app.read(cx).is_settings_open());
            window.click("settings-nav-images", cx);
            window.click("settings-image-mode-s3", cx);
            window.click("settings-nav-s3", cx);
            window.click("settings-s3-path-style", cx);

            window.click("settings-s3-endpoint", cx);
            window.input(&mock_s3.addr, cx);
            window.click("settings-s3-region", cx);
            window.input("us-east-1", cx);
            window.click("settings-s3-bucket", cx);
            window.input("blog-assets", cx);
            window.click("settings-s3-cdn", cx);
            window.input("https://cdn.example.com", cx);
            window.click("settings-s3-access-key", cx);
            window.input("AKIA_TEST", cx);
            window.click("settings-s3-secret-key", cx);
            window.input("SECRET_TEST", cx);
            window.click("settings-save-btn", cx);
            assert!(!app.read(cx).is_settings_open());

            // Secrets must ONLY be in CredentialStore, NEVER in settings.json
            let settings_json = fs::read_to_string(dirs.settings_path()).unwrap();
            assert!(!settings_json.contains("AKIA_TEST"));
            assert!(!settings_json.contains("SECRET_TEST"));
            let stored_creds = app.read(cx).credential_store().load().unwrap().unwrap();
            assert_eq!(
                stored_creds,
                S3Credentials::new("AKIA_TEST", "SECRET_TEST")
            );

            // 3. Paste image in S3 mode -> background upload replaces token with CDN URL
            cx.write_to_clipboard(ClipboardItem::new_image(&img));
            window.click("naoi-editor", cx);
            window.press("enter", cx);
            window.press("enter", cx);
            window.press("secondary-v", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(app.read(cx).editor().read(cx).text().contains("naoi-upload://"));
        })
        .unwrap();

        cx.wait_for(handle.into(), Duration::from_secs(5), |_, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = app
                .read(cx)
                .editor()
                .read(cx)
                .text()
                .contains("https://cdn.example.com/");
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
        assert_eq!(mock_s3.object_count(), 1);

        // 4. Simulate offline S3 -> Failed + Retry button -> back online -> retry succeeds
        mock_s3.set_down(true);
        let alt_png = minimal_1x1_png();
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.insert_markdown_at(end, "\n\n", cx);
                    let offset = ed.text().len();
                    cx.emit(naoi_editor::EditorEvent::ImagePasteRequested {
                        bytes: alt_png.clone(),
                        ext: "png".to_string(),
                        insert_byte_offset: offset,
                    });
                });
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        // Move caret away from the newly inserted image paragraph so it renders as a widget block
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let body_pos = ed.text().find("Body").unwrap();
                    ed.set_caret_byte(body_pos, cx);
                });
            });
            window.render_frame(cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.wait_for(handle.into(), Duration::from_secs(5), |window, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window.try_find("image-retry-0").is_some();
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;

        mock_s3.set_down(false);
        cx.update_window(handle.into(), |_, window, cx| {
            window.click("image-retry-0", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.wait_for(handle.into(), Duration::from_secs(5), |_, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let text = app.read(cx).editor().read(cx).text();
            let ready = !text.contains("naoi-upload://")
                && text.matches("https://cdn.example.com/").count() == 2;
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
    }

    #[gpui_kit::test]
    fn settings_find_replace_outline_export_and_session_restore(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        fs::write(
            root.join("2026-12-04-guide.md"),
            "---\ntitle: Guide\n---\n\n# First Heading\n\nAlpha beta alpha\n\n## Second Heading\n\nEnd paragraph.\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("ignored_dir")).unwrap();
        fs::write(root.join("ignored_dir/skip.md"), "# Skip\n").unwrap();

        let app_tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs::from_base(app_tmp.path());
        let creds = Arc::new(MemoryCredentialStore::new());

        let (handle1, app1) = open_naoi_window_with_services(cx, dirs.clone(), creds.clone());
        let export_path = app_tmp.path().join("exported.html");

        cx.update_window(handle1.into(), |_, window, cx| {
            app1.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-guide.md", Some(window), cx);
            });
            window.render_frame(cx);

            // Find and Replace (Cmd+F)
            window.press("secondary-f", cx);
            assert!(app1.read(cx).is_find_bar_open());
            window.click("find-query-input", cx);
            window.input("alpha", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle1.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("find-match-count").label(), Some("1/2"));
            window.click("find-replace-input", cx);
            window.input("OMEGA", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle1.into(), |_, window, cx| {
            window.click("find-replace-all-btn", cx);
            assert!(app1.read(cx).editor().read(cx).text().contains("OMEGA beta OMEGA"));
            window.press("escape", cx);
            assert!(!app1.read(cx).is_find_bar_open());

            // Outline toggle and jump
            window.click("outline-toggle-btn", cx);
            assert!(window.find("outline-popover").visible());
            window.click(("outline-item", 1usize), cx);
            let caret = app1.read(cx).editor().read(cx).caret_byte();
            let h2_pos = app1
                .read(cx)
                .editor()
                .read(cx)
                .text()
                .find("## Second Heading")
                .unwrap();
            assert!(caret >= h2_pos);

            // Export HTML & Copy Rich Text
            app1.update(cx, |this, cx| {
                this.export_html_to_path(&export_path, cx).unwrap();
                let rich = this.copy_rich_text(cx);
                assert!(rich.contains("Second Heading"));
            });
            assert!(fs::read_to_string(&export_path).unwrap().contains("<article class=\"naoi-article\">"));

            // Settings modal: enable night theme, paragraph focus, typewriter, custom ignore
            window.press("secondary-,", cx);
            window.click("settings-theme-night", cx);
            window.click("settings-paragraph-focus", cx);
            window.click("settings-typewriter-mode", cx);
            window.click("settings-ignore-input", cx);
            window.input("ignored_dir/", cx);
            window.click("settings-save-btn", cx);

            assert_eq!(app1.read(cx).workspace_articles().len(), 1);

            // Flush exit state
            app1.update(cx, |this, cx| this.flush_all_on_exit(cx));
        })
        .unwrap();

        // Reopen window with same AppDirs -> restores folder, article, cursor, theme, modes, ignores
        let (handle2, app2) = open_naoi_window_with_services(cx, dirs, creds);
        cx.update_window(handle2.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(app2.read(cx).selected_folder(), Some(fs::canonicalize(root).unwrap().as_path()));
            assert_eq!(
                app2.read(cx).current_article_rel_path(),
                Some("2026-12-04-guide.md")
            );
            assert_eq!(app2.read(cx).theme().mode, ThemeMode::Night);
            assert!(app2.read(cx).editor().read(cx).is_paragraph_focus());
            assert!(app2.read(cx).editor().read(cx).is_typewriter_mode());
            assert!(app2.read(cx).editor().read(cx).caret_byte() > 0);
            assert_eq!(app2.read(cx).workspace_articles().len(), 1);
        })
        .unwrap();
    }

    // -------------------------------------------------------------------------
    // Right Sidebar S3 Panel GUI Tests
    // -------------------------------------------------------------------------

    fn configure_s3_via_modal(window: &mut gpui_kit::Window, mock_addr: &str, cx: &mut gpui_kit::App) {
        window.click("settings-s3-path-style", cx);
        window.click("settings-s3-endpoint", cx);
        window.input(mock_addr, cx);
        window.click("settings-s3-region", cx);
        window.input("us-east-1", cx);
        window.click("settings-s3-bucket", cx);
        window.input("blog-assets", cx);
        window.click("settings-s3-cdn", cx);
        window.input("https://cdn.example.com", cx);
        window.click("settings-s3-access-key", cx);
        window.input("AKIA_PANEL", cx);
        window.click("settings-s3-secret-key", cx);
        window.input("SECRET_PANEL", cx);
        window.click("settings-save-btn", cx);
    }

    #[gpui_kit::test]
    fn right_sidebar_s3_tab_switch_command_palette_and_unconfigured_banner(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).right_sidebar_tab(), RightSidebarTab::Versions);
            assert_eq!(window.find("right-sidebar-header").label(), Some("版本"));
            assert_eq!(window.find("right-sidebar-empty").label(), Some("暂无版本"));
            assert_eq!(window.find("right-tab-s3").label(), Some("图床"));

            // Click 图床 tab
            window.click("right-tab-s3", cx);
            assert_eq!(app.read(cx).right_sidebar_tab(), RightSidebarTab::S3);
            assert!(window.find("s3-upload-dropzone").visible());
            assert_eq!(
                window.find("s3-article-images-empty").label(),
                Some("暂无远程图片")
            );
            assert_eq!(
                window.find("s3-unconfigured-banner").label(),
                Some("尚未配置 S3 参数")
            );

            // Banner config button opens Settings modal
            window.click("s3-banner-config-btn", cx);
            assert!(app.read(cx).is_settings_open());
            window.render_frame(cx);
            assert_eq!(
                app.read(cx).settings_category(),
                Some(crate::settings_modal::SettingsCategory::S3)
            );
            assert!(window.try_find("settings-s3-endpoint").is_some());
            assert!(window.try_find("settings-theme-day").is_none());
            window.click("settings-nav-general", cx);
            window.render_frame(cx);
            assert!(window.try_find("settings-theme-day").is_some());
            assert!(window.try_find("settings-s3-endpoint").is_none());
            window.click("settings-close-btn", cx);

            // Cmd+, opens on 通用
            window.press("secondary-,", cx);
            assert_eq!(
                app.read(cx).settings_category(),
                Some(crate::settings_modal::SettingsCategory::General)
            );
            window.click("settings-close-btn", cx);
            assert!(!app.read(cx).is_settings_open());

            // Header config button also opens Settings modal
            window.click("s3-open-settings-btn", cx);
            assert!(app.read(cx).is_settings_open());
            window.click("settings-close-btn", cx);

            // Switch back to 版本 tab
            window.click("right-sidebar-header", cx);
            assert_eq!(app.read(cx).right_sidebar_tab(), RightSidebarTab::Versions);
            assert_eq!(window.find("right-sidebar-empty").label(), Some("暂无版本"));

            // Open via Command Palette (切换图床面板)
            window.press("secondary-shift-p", cx);
            window.input("图床", cx);
            assert_eq!(
                app.read(cx).overlay_selected_command(),
                Some(CommandId::ToggleS3Panel)
            );
            window.press("enter", cx);
            assert!(!app.read(cx).is_overlay_open());
            assert_eq!(app.read(cx).right_sidebar_tab(), RightSidebarTab::S3);
            assert!(window.find("s3-upload-dropzone").visible());

            // Pick upload button triggers file picker prompt
            window.click("s3-pick-upload-btn", cx);
            assert_eq!(app.read(cx).s3_upload_dialog_requests(), 1);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn s3_panel_drop_upload_dedup_copy_insert_and_article_image_jump(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        fs::write(
            root.join("2026-12-04-panel.md"),
            "---\ntitle: Panel Upload\n---\n\nTop paragraph.\n\n",
        )
        .unwrap();

        let img_dir = tempfile::tempdir().unwrap();
        let banner_path = img_dir.path().join("banner.png");
        fs::write(&banner_path, minimal_1x1_png()).unwrap();
        let copy_path = img_dir.path().join("banner-dup.png");
        fs::write(&copy_path, minimal_1x1_png()).unwrap();

        let mock_s3 = MockS3Server::start();
        let app_tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs::from_base(app_tmp.path());
        let creds = Arc::new(MemoryCredentialStore::new());
        let (handle, app) = open_naoi_window_with_services(cx, dirs.clone(), creds.clone());

        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-panel.md", Some(window), cx);
            });
            window.click("right-tab-s3", cx);
            window.click("s3-banner-config-btn", cx);
            configure_s3_via_modal(window, &mock_s3.addr, cx);
            window.render_frame(cx);
            assert!(window.try_find("s3-unconfigured-banner").is_none());

            // Simulate GPUI ExternalPaths drop onto dropzone
            let drop_pos = window.find("s3-upload-dropzone").bounds().center();
            let ext_paths = gpui_kit::ExternalPaths(vec![banner_path.clone()].into());
            window.dispatch_event(
                gpui_kit::FileDropEvent::Entered {
                    position: drop_pos,
                    paths: ext_paths,
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                gpui_kit::FileDropEvent::Submit { position: drop_pos }.to_platform_input(),
                cx,
            );
            window.render_frame(cx);

            assert!(
                window
                    .find(("s3-item-status", 0usize))
                    .label()
                    .is_some_and(|l| l.starts_with("上传中"))
            );
            assert!(window.find(("s3-item-progress", 0usize)).visible());
        })
        .unwrap();

        cx.wait_for(handle.into(), Duration::from_secs(5), |window, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window
                .try_find(("s3-item-status", 0usize))
                .is_some_and(|s| s.label() == Some("已上传"));
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
        assert_eq!(mock_s3.object_count(), 1);

        // Verify history persisted to <data_dir>/naoi/s3_history.json without secrets
        let history_path = dirs.naoi_data_dir().join("s3_history.json");
        let history_raw = fs::read_to_string(&history_path).unwrap();
        assert!(history_raw.contains("banner.png"));
        assert!(history_raw.contains("https://cdn.example.com/"));
        assert!(!history_raw.contains("AKIA_PANEL"));
        assert!(!history_raw.contains("SECRET_PANEL"));

        // Upload duplicate bytes -> deduplicated badge ("已复用")
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.upload_paths_to_s3(vec![copy_path.clone()], cx);
            });
            window.render_frame(cx);
        })
        .unwrap();

        cx.wait_for(handle.into(), Duration::from_secs(5), |window, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window
                .try_find(("s3-item-status", 0usize))
                .is_some_and(|s| s.label() == Some("已复用"));
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
        assert_eq!(mock_s3.object_count(), 1);

        cx.update_window(handle.into(), |_, window, cx| {
            // Copy link
            window.click(("s3-copy-btn", 1usize), cx);
            assert_eq!(window.find("status-notice").label(), Some("已复制链接"));
            let copied = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            assert!(copied.starts_with("https://cdn.example.com/"));

            // Move caret to end and insert markdown image
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.set_caret_byte(end, cx);
                });
            });
            window.click(("s3-insert-btn", 1usize), cx);
            window.render_frame(cx);

            let doc_text = app.read(cx).editor().read(cx).text();
            assert!(doc_text.contains("![banner](https://cdn.example.com/"));
            assert!(window.try_find("s3-article-images-empty").is_none());
            assert_eq!(
                window.find(("s3-article-image", 0usize)).label(),
                Some("banner")
            );

            // Move caret back to top paragraph, click article image row -> jumps caret to image offset
            let top_pos = doc_text.find("Top paragraph.").unwrap();
            let img_pos = doc_text.find("![banner](").unwrap();
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    ed.set_caret_byte(top_pos, cx);
                });
            });
            assert_eq!(app.read(cx).editor().read(cx).caret_byte(), top_pos);

            window.click(("s3-article-image", 0usize), cx);
            assert_eq!(app.read(cx).editor().read(cx).caret_byte(), img_pos);

            // Copy link from article image row
            cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
            window.click(("s3-article-copy-btn", 0usize), cx);
            assert_eq!(window.find("status-notice").label(), Some("已复制链接"));
            let art_copied = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            assert!(art_copied.starts_with("https://cdn.example.com/"));

            app.update(cx, |this, cx| this.flush_all_on_exit(cx));
        })
        .unwrap();

        // Reopen window -> history hydrates from s3_history.json
        let (handle2, app2) = open_naoi_window_with_services(cx, dirs, creds);
        cx.update_window(handle2.into(), |_, window, cx| {
            app2.update(cx, |this, cx| {
                this.set_right_sidebar_tab(RightSidebarTab::S3, cx);
            });
            window.render_frame(cx);
            assert_eq!(
                window.find(("s3-item-status", 0usize)).label(),
                Some("已复用")
            );
            assert_eq!(
                window.find(("s3-item-status", 1usize)).label(),
                Some("已上传")
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn s3_panel_offline_queue_persists_retry_retry_all_and_remove(cx: &mut TestAppContext) {
        let img_dir = tempfile::tempdir().unwrap();
        let img1 = img_dir.path().join("one.png");
        let img2 = img_dir.path().join("two.png");
        let img3 = img_dir.path().join("three.png");
        // Three distinct valid RGBA PNG dimensions (1x1, 2x2, 3x3) so WebP hashes differ
        let png_1x1 = minimal_1x1_png();
        let png_2x2: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x0e, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x60, 0xf8, 0x0f, 0x85, 0x30, 0x06, 0x00, 0x43, 0xce, 0x07, 0xf9, 0xf7,
            0xa2, 0xe2, 0xef, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60,
            0x82,
        ];
        let png_3x3: Vec<u8> = vec![
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x03, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x56, 0x28, 0xb5, 0xbf, 0x00, 0x00, 0x00, 0x10, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0x60, 0x60, 0xf8, 0xff, 0x1f, 0x81, 0x71, 0x71, 0x00, 0x4b, 0xe9, 0x11,
            0xef, 0x02, 0xcd, 0x68, 0x48, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae,
            0x42, 0x60, 0x82,
        ];
        fs::write(&img1, &png_1x1).unwrap();
        fs::write(&img2, &png_2x2).unwrap();
        fs::write(&img3, &png_3x3).unwrap();

        let mock_s3 = MockS3Server::start();
        mock_s3.set_down(true);

        let app_tmp = tempfile::tempdir().unwrap();
        let dirs = AppDirs::from_base(app_tmp.path());
        let creds = Arc::new(MemoryCredentialStore::new());
        let (handle1, app1) = open_naoi_window_with_services(cx, dirs.clone(), creds.clone());

        cx.update_window(handle1.into(), |_, window, cx| {
            window.click("right-tab-s3", cx);
            window.click("s3-banner-config-btn", cx);
            configure_s3_via_modal(window, &mock_s3.addr, cx);
            app1.update(cx, |this, cx| {
                this.upload_paths_to_s3(vec![img1.clone(), img2.clone()], cx);
            });
            window.render_frame(cx);
        })
        .unwrap();

        cx.wait_for(handle1.into(), Duration::from_secs(5), |window, cx| {
            app1.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window
                .try_find(("s3-item-status", 0usize))
                .is_some_and(|s| s.label() == Some("失败"))
                && window
                    .try_find(("s3-item-status", 1usize))
                    .is_some_and(|s| s.label() == Some("失败"));
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;

        let queue = naoi_s3::UploadQueue::in_queue_dir(dirs.upload_queue_dir()).unwrap();
        assert_eq!(queue.pending_count().unwrap(), 2);

        cx.update_window(handle1.into(), |_, window, cx| {
            assert!(window.find("s3-retry-all-btn").visible());
            assert!(window.find(("s3-retry-btn", 0usize)).visible());
            assert!(window.find(("s3-remove-btn", 0usize)).visible());
            app1.update(cx, |this, cx| this.flush_all_on_exit(cx));
        })
        .unwrap();

        // Reopen app -> pending items hydrate from UploadQueue
        mock_s3.set_down(false);
        let (handle2, app2) = open_naoi_window_with_services(cx, dirs.clone(), creds.clone());

        cx.update_window(handle2.into(), |_, window, cx| {
            app2.update(cx, |this, cx| {
                this.set_right_sidebar_tab(RightSidebarTab::S3, cx);
            });
            window.render_frame(cx);
            assert_eq!(
                window.find(("s3-item-status", 0usize)).label(),
                Some("失败")
            );
            assert_eq!(
                window.find(("s3-item-status", 1usize)).label(),
                Some("失败")
            );
            assert!(window.find("s3-retry-all-btn").visible());

            // Retry single item at index 0
            window.click(("s3-retry-btn", 0usize), cx);
        })
        .unwrap();

        cx.wait_for(handle2.into(), Duration::from_secs(5), |_, cx| {
            app2.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = queue.pending_count().unwrap() == 1;
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;

        // Retry remaining failed item via 重试全部
        cx.update_window(handle2.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("s3-retry-all-btn").visible());
            window.click("s3-retry-all-btn", cx);
        })
        .unwrap();

        cx.wait_for(handle2.into(), Duration::from_secs(5), |window, cx| {
            app2.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = queue.pending_count().unwrap() == 0
                && window.try_find("s3-retry-all-btn").is_none();
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
        assert_eq!(mock_s3.object_count(), 2);

        // Verify removing a failed item clears it from both panel and UploadQueue
        mock_s3.set_down(true);
        cx.update_window(handle2.into(), |_, window, cx| {
            app2.update(cx, |this, cx| {
                this.upload_paths_to_s3(vec![img3.clone()], cx);
            });
            window.render_frame(cx);
        })
        .unwrap();

        cx.wait_for(handle2.into(), Duration::from_secs(5), |window, cx| {
            app2.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window
                .try_find(("s3-item-status", 0usize))
                .is_some_and(|s| s.label() == Some("失败"));
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
        assert_eq!(queue.pending_count().unwrap(), 1);

        cx.update_window(handle2.into(), |_, window, cx| {
            window.click(("s3-remove-btn", 0usize), cx);
            window.render_frame(cx);
            assert_eq!(queue.pending_count().unwrap(), 0);
            assert!(window.try_find("s3-retry-all-btn").is_none());
        })
        .unwrap();
    }

    #[gpui_kit::test]
    async fn local_editor_paste_stays_local_while_s3_panel_uploads_to_s3_and_reflects_s3_paste(
        cx: &mut TestAppContext,
    ) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        fs::write(
            root.join("2026-12-04-mix.md"),
            "---\ntitle: Mix Mode\n---\n\nBody\n",
        )
        .unwrap();

        let img_dir = tempfile::tempdir().unwrap();
        let panel_img = img_dir.path().join("panel-direct.png");
        fs::write(&panel_img, minimal_1x1_png()).unwrap();

        let mock_s3 = MockS3Server::start();
        let (handle, app, _tmp) = open_naoi_window(cx);
        let png = minimal_1x1_png();
        let clip_img = GpuiImage::from_bytes(GpuiImageFormat::Png, png);

        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-mix.md", Some(window), cx);
            });
            window.click("right-tab-s3", cx);
            // Configure S3 credentials and endpoint while leaving image_mode as Local
            window.click("s3-open-settings-btn", cx);
            configure_s3_via_modal(window, &mock_s3.addr, cx);
            assert_eq!(
                app.read(cx).settings().image_mode,
                naoi_store::ImageMode::Local
            );

            // 1. Editor paste in Local mode saves locally without touching S3
            cx.write_to_clipboard(ClipboardItem::new_image(&clip_img));
            window.click("naoi-editor", cx);
            window.press("secondary-v", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(
                app.read(cx)
                    .editor()
                    .read(cx)
                    .text()
                    .contains("./2026-12-04-mix/")
            );
            assert_eq!(mock_s3.object_count(), 0);
            assert!(app.read(cx).s3_panel_items().is_empty());

            // 2. Manual upload on 图床 panel ALWAYS uploads to S3 even though image_mode is Local
            app.update(cx, |this, cx| {
                this.upload_paths_to_s3(vec![panel_img.clone()], cx);
            });
            window.render_frame(cx);
        })
        .unwrap();

        cx.wait_for(handle.into(), Duration::from_secs(5), |window, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window
                .try_find(("s3-item-status", 0usize))
                .is_some_and(|s| s.label() == Some("已上传"));
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
        assert_eq!(mock_s3.object_count(), 1);

        // 3. Switch editor image_mode to S3 and paste -> real-time reflection in 图床 panel
        cx.update_window(handle.into(), |_, window, cx| {
            window.click("s3-open-settings-btn", cx);
            window.click("settings-nav-images", cx);
            window.click("settings-image-mode-s3", cx);
            window.click("settings-save-btn", cx);

            cx.write_to_clipboard(ClipboardItem::new_image(&clip_img));
            window.click("naoi-editor", cx);
            window.press("enter", cx);
            window.press("secondary-v", cx);
        })
        .unwrap();
        cx.run_until_parked();

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(app.read(cx).s3_panel_items().len(), 2);
            assert_eq!(
                window.find(("s3-queue-item", 0usize)).label(),
                Some("粘贴图片.png")
            );
        })
        .unwrap();

        cx.wait_for(handle.into(), Duration::from_secs(5), |window, cx| {
            app.update(cx, |this, cx| this.poll_background_events(cx));
            let ready = window
                .try_find(("s3-item-status", 0usize))
                .is_some_and(|s| s.label() == Some("已复用"))
                && app
                    .read(cx)
                    .editor()
                    .read(cx)
                    .text()
                    .contains("https://cdn.example.com/");
            if !ready {
                thread::sleep(Duration::from_millis(5));
            }
            ready
        })
        .await;
    }

    fn menu_names(menus: &[gpui_kit::OwnedMenu]) -> Vec<String> {
        menus.iter().map(|m| m.name.to_string()).collect()
    }

    fn item_names(menu: &gpui_kit::OwnedMenu) -> Vec<String> {
        menu.items
            .iter()
            .map(|item| match item {
                gpui_kit::OwnedMenuItem::Separator => "-".to_string(),
                gpui_kit::OwnedMenuItem::Submenu(m) => format!("> {}", m.name),
                gpui_kit::OwnedMenuItem::SystemMenu(m) => format!("sys {}", m.name),
                gpui_kit::OwnedMenuItem::Action { name, .. } => name.to_string(),
            })
            .collect()
    }

    fn find_menu(menus: &[gpui_kit::OwnedMenu], name: &str) -> gpui_kit::OwnedMenu {
        menus
            .iter()
            .find(|m| m.name == name)
            .unwrap_or_else(|| panic!("menu {name} missing"))
            .clone()
    }

    fn is_checked(menu: &gpui_kit::OwnedMenu, label: &str) -> bool {
        menu.items.iter().any(|item| {
            matches!(item, gpui_kit::OwnedMenuItem::Action { name, checked, .. }
                if name == label && *checked)
        })
    }

    #[gpui_kit::test]
    fn format_commands_status_bar_and_zoom(cx: &mut TestAppContext) {
        let ws = tempfile::tempdir().unwrap();
        let root = ws.path();
        fs::write(
            root.join("2026-12-04-fmt.md"),
            "---\ntitle: Fmt\n---\n\nhello world\n",
        )
        .unwrap();

        let (handle, app, _tmp) = open_naoi_window(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_folder(root.to_path_buf(), Some(window), cx);
                this.open_article("2026-12-04-fmt.md", Some(window), cx);
            });
            window.render_frame(cx);
            assert_eq!(window.find("status-reading-time").label(), Some("约 1 分钟读完"));
            assert!(window.try_find("status-selection-count").is_none());

            let editor = app.read(cx).editor().clone();
            let body = editor.read(cx).body_start();
            editor.update(cx, |ed, cx| {
                ed.set_caret_byte(body + 1, cx);
            });
            app.update(cx, |this, cx| {
                this.run_format(naoi_editor::FormatCommand::Heading(2), window, cx);
            });
            assert!(editor.read(cx).text().ends_with("\n## hello world\n"));

            app.update(cx, |this, cx| this.zoom_editor(Some(1.0), cx));
            let base = app.read(cx).palette().editor_font_size_px;
            assert_eq!(app.read(cx).editor_font_size(), base + 1.0);
            assert_eq!(editor.read(cx).style().font_size_px, base + 1.0);
            app.update(cx, |this, cx| this.zoom_editor(None, cx));
            assert_eq!(app.read(cx).editor_font_size(), base);
            assert_eq!(app.read(cx).settings().editor_font_size, None);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn menu_structure_and_copy(cx: &mut TestAppContext) {
        let (handle, _app, _tmp) = open_naoi_window(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            let menus = cx.get_menus().expect("menus are stored");
            let mut expected = vec!["文件", "编辑", "格式", "搜索", "视图", "版本", "帮助"];
            if cfg!(target_os = "macos") {
                expected.insert(0, "NAoi");
                expected.insert(7, "窗口");
            }
            assert_eq!(menu_names(&menus), expected);

            let file = item_names(&find_menu(&menus, "文件"));
            let mut expected_file = vec![
                "新建文章", "打开文件夹…", "连接远程主机…", "断开远程连接", "> 最近打开", "-",
                "导出 HTML…", "复制富文本", "-", "关闭窗口",
            ];
            if !cfg!(target_os = "macos") {
                expected_file.extend(["-", "退出"]);
            }
            assert_eq!(file, expected_file);

            assert_eq!(
                item_names(&find_menu(&menus, "编辑")),
                [
                    "撤销", "重做", "-", "剪切", "复制", "粘贴", "全选", "-", "选中当前行",
                    "上移一行", "下移一行", "向下复制一行", "-", "查找替换",
                ]
            );
            assert_eq!(
                item_names(&find_menu(&menus, "格式")),
                [
                    "粗体", "斜体", "删除线", "行内代码", "链接", "-", "> 标题", "引用",
                    "无序列表", "有序列表", "任务列表", "增加缩进", "减少缩进", "-", "代码块",
                    "表格", "公式块", "脚注", "分割线",
                ]
            );
            assert_eq!(
                item_names(&find_menu(&menus, "搜索")),
                ["搜索文章", "查找替换", "-", "命令面板"]
            );
            assert_eq!(
                item_names(&find_menu(&menus, "视图")),
                [
                    "专注状态", "左侧栏", "右侧栏", "版本面板", "图床面板", "-", "整篇源码模式",
                    "段落聚焦", "打字机模式", "大纲", "-", "放大字号", "缩小字号", "恢复默认字号",
                    "-", "切换日间与夜间主题",
                ]
            );
            assert_eq!(item_names(&find_menu(&menus, "版本")), ["标记版本", "提交到 git…"]);
            let help = item_names(&find_menu(&menus, "帮助"));
            assert_eq!(&help[..2], ["项目主页", "报告问题"]);

            // Empty recent list shows one disabled entry, and disconnect is disabled.
            let file_menu = find_menu(&menus, "文件");
            let gpui_kit::OwnedMenuItem::Submenu(recent) = &file_menu.items[4] else {
                panic!("recent submenu expected");
            };
            assert!(matches!(
                &recent.items[..],
                [gpui_kit::OwnedMenuItem::Action { name, disabled: true, .. }] if name == "无"
            ));
            assert!(matches!(
                &file_menu.items[3],
                gpui_kit::OwnedMenuItem::Action { disabled: true, .. }
            ));
        })
        .unwrap();
    }

    fn render_now(cx: &mut TestAppContext, handle: WindowHandle<Root>) {
        cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn view_menu(cx: &mut TestAppContext) -> gpui_kit::OwnedMenu {
        cx.update(|cx| find_menu(&cx.get_menus().unwrap(), "视图"))
    }

    #[gpui_kit::test]
    fn menu_actions_change_state_and_checks_follow(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);
        render_now(cx, handle);

        cx.dispatch_action(handle.into(), actions::ToggleFocusMode);
        render_now(cx, handle);
        assert!(cx.update(|cx| app.read(cx).is_focus_mode()));
        assert!(is_checked(&view_menu(cx), "专注状态"));
        cx.dispatch_action(handle.into(), actions::ToggleFocusMode);
        render_now(cx, handle);
        assert!(!cx.update(|cx| app.read(cx).is_focus_mode()));

        cx.dispatch_action(handle.into(), actions::ToggleOutline);
        render_now(cx, handle);
        assert!(cx.update(|cx| app.read(cx).is_outline_visible()));
        assert!(is_checked(&view_menu(cx), "大纲"));

        cx.dispatch_action(handle.into(), actions::ToggleParagraphFocus);
        cx.dispatch_action(handle.into(), actions::ToggleTypewriterMode);
        render_now(cx, handle);
        let view = view_menu(cx);
        assert!(is_checked(&view, "段落聚焦"));
        assert!(is_checked(&view, "打字机模式"));

        cx.dispatch_action(handle.into(), actions::ToggleLeftSidebar);
        render_now(cx, handle);
        assert!(!cx.update(|cx| app.read(cx).is_left_sidebar_open()));
        assert!(!is_checked(&view_menu(cx), "左侧栏"));

        cx.dispatch_action(handle.into(), actions::ToggleS3Panel);
        render_now(cx, handle);
        assert_eq!(
            cx.update(|cx| app.read(cx).right_sidebar_tab()),
            RightSidebarTab::S3
        );
        assert!(is_checked(&view_menu(cx), "图床面板"));

        cx.dispatch_action(handle.into(), actions::ToggleVersionPanel);
        render_now(cx, handle);
        assert_eq!(
            cx.update(|cx| app.read(cx).right_sidebar_tab()),
            RightSidebarTab::Versions
        );
        let view = view_menu(cx);
        assert!(is_checked(&view, "版本面板"));
        assert!(!is_checked(&view, "图床面板"));

        cx.dispatch_action(handle.into(), actions::OpenFindReplace);
        assert!(cx.update(|cx| app.read(cx).is_find_bar_open()));
        cx.dispatch_action(handle.into(), actions::OpenSettings);
        assert!(cx.update(|cx| app.read(cx).is_settings_open()));
    }

    fn recent_len(cx: &mut TestAppContext) -> usize {
        cx.update(|cx| {
            let file = find_menu(&cx.get_menus().unwrap(), "文件");
            let gpui_kit::OwnedMenuItem::Submenu(recent) = &file.items[4] else {
                panic!("recent submenu expected");
            };
            match &recent.items[..] {
                [gpui_kit::OwnedMenuItem::Action { disabled: true, .. }] => 0,
                items => items.len(),
            }
        })
    }

    #[gpui_kit::test]
    fn menu_open_folder_and_recent_list(cx: &mut TestAppContext) {
        let (handle, app, _tmp) = open_naoi_window(cx);
        let blog = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "# a\n").unwrap();
        render_now(cx, handle);
        assert_eq!(recent_len(cx), 0);

        cx.dispatch_action(handle.into(), actions::OpenFolder);
        assert_eq!(cx.update(|cx| app.read(cx).folder_dialog_requests()), 1);

        let path = blog.path().to_path_buf();
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |app, cx| app.open_folder(path.clone(), Some(window), cx));
        })
        .unwrap();
        render_now(cx, handle);
        assert_eq!(recent_len(cx), 1);

        let path = blog.path().to_path_buf();
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |app, cx| app.open_folder(path.clone(), Some(window), cx));
        })
        .unwrap();
        render_now(cx, handle);
        assert_eq!(recent_len(cx), 1, "same folder is not listed twice");

        cx.dispatch_action(handle.into(), actions::OpenRecent { index: 0 });
        assert!(cx.update(|cx| app.read(cx).selected_folder().is_some()));
        cx.dispatch_action(handle.into(), actions::OpenRecent { index: 9 });
    }

    #[gpui_kit::test]
    fn menu_remote_actions_are_wired(cx: &mut TestAppContext) {
        let (handle, _app, _tmp) = open_naoi_window(cx);
        render_now(cx, handle);
        cx.dispatch_action(handle.into(), actions::ConnectRemote);
        cx.dispatch_action(handle.into(), actions::DisconnectRemote);
    }

    // Remote folders: the server logic of naoi-remote runs in this process behind a loopback
    // transport, so no ssh is involved.

    type SharedTransport = Arc<Mutex<Option<Arc<crate::backend::loopback::LoopbackTransport>>>>;

    fn loopback_connector(
        remote_data: &Path,
        slot: SharedTransport,
        seen: Arc<Mutex<Vec<naoi_remote::ConnectOptions>>>,
    ) -> workspace::Connector {
        let dirs = AppDirs::from_base(remote_data);
        Arc::new(move |opts| {
            seen.lock().unwrap().push(opts);
            let transport = crate::backend::loopback::LoopbackTransport::new(dirs.clone())?;
            *slot.lock().unwrap() = Some(Arc::clone(&transport));
            Ok(transport as Arc<dyn crate::backend::RemoteTransport>)
        })
    }

    fn open_remote_test_window(
        cx: &mut TestAppContext,
        app_dirs: AppDirs,
        connector: workspace::Connector,
    ) -> (WindowHandle<Root>, Entity<NaoiApp>) {
        let passwords = Arc::new(remote_passwords::MemoryPasswordStore::new());
        open_remote_test_window_with_passwords(cx, app_dirs, connector, passwords)
    }

    fn open_remote_test_window_with_passwords(
        cx: &mut TestAppContext,
        app_dirs: AppDirs,
        connector: workspace::Connector,
        passwords: Arc<dyn remote_passwords::PasswordStore>,
    ) -> (WindowHandle<Root>, Entity<NaoiApp>) {
        cx.update(|cx| {
            init_app(cx).expect("app initialization should succeed");
            let bounds = Bounds::new(Point::default(), size(px(1160.0), px(760.0)));
            let (window, app) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..default_window_options(cx)
                },
                cx,
                |window, cx| {
                    cx.new(|cx| {
                        NaoiApp::new_with_remote_services(
                            window,
                            app_dirs,
                            Arc::new(MemoryCredentialStore::new()),
                            connector,
                            passwords,
                            cx,
                        )
                    })
                },
            )
            .expect("test window should open");
            (window.downcast::<Root>().expect("base root"), app)
        })
    }

    /// Polls the app the way the background timer does until `done` holds.
    fn pump(
        cx: &mut TestAppContext,
        handle: WindowHandle<Root>,
        app: &Entity<NaoiApp>,
        what: &str,
        done: impl Fn(&NaoiApp, &gpui_kit::App) -> bool,
    ) {
        for _ in 0..600 {
            cx.update_window(handle.into(), |_, window, cx| {
                app.update(cx, |a, cx| a.poll_background_events(cx));
                window.render_frame(cx);
            })
            .unwrap();
            if cx.update(|cx| done(app.read(cx), cx)) {
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for {what}");
    }

    fn connect_remote_and_wait(
        cx: &mut TestAppContext,
        handle: WindowHandle<Root>,
        app: &Entity<NaoiApp>,
        folder: &Path,
    ) {
        let folder_text = folder.to_string_lossy().into_owned();
        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect("me@fakehost".into(), folder_text, None, None, cx)
            })
        });
        pump(cx, handle, app, "remote folder to open", |a, _| {
            a.is_remote_connected() && a.selected_folder().is_some()
        });
    }

    #[gpui_kit::test]
    fn remote_open_edit_save_version_restore_and_external_events(cx: &mut TestAppContext) {
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        let local_data = tempfile::tempdir().unwrap();
        let root = blog.path();
        let doc = "---\ntitle: Remote Post\n---\nFirst line\n";
        fs::write(root.join("2026-12-04-remote.md"), doc).unwrap();

        let slot: SharedTransport = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connector = loopback_connector(remote_data.path(), Arc::clone(&slot), Arc::clone(&seen));
        let dirs = AppDirs::from_base(local_data.path());
        let (handle, app) = open_remote_test_window(cx, dirs.clone(), connector);

        // Open: title bar shows host, folder and article; the index comes from the server.
        connect_remote_and_wait(cx, handle, &app, root);
        let folder_name = fs::canonicalize(root)
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(
            cx.update(|cx| app.read(cx).titlebar_path_text()),
            format!("fakehost › {folder_name}")
        );
        assert_eq!(cx.update(|cx| app.read(cx).workspace_articles().len()), 1);
        let state = naoi_store::AppState::load(&dirs).unwrap();
        assert_eq!(state.last_folder, None);
        assert_eq!(state.last_remote.unwrap().target, "me@fakehost");
        assert!(matches!(
            state.recent[0],
            naoi_store::RecentLocation::Remote { .. }
        ));

        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_article("2026-12-04-remote.md", Some(window), cx)
            });
        })
        .unwrap();
        pump(cx, handle, &app, "article to load", |a, cx| {
            a.current_article_rel_path() == Some("2026-12-04-remote.md")
                && a.editor().read(cx).text() == doc
        });

        // Edit and save: the file on the "remote" disk changes.
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.insert_markdown_at(end, "Second line\n", cx);
                });
                this.flush_current_article_save(cx);
            });
        })
        .unwrap();
        pump(cx, handle, &app, "save to reach the remote disk", |_, _| {
            fs::read_to_string(root.join("2026-12-04-remote.md"))
                .unwrap()
                .contains("Second line")
        });

        // Tag a version, edit again, preview and restore it.
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| this.tag_current_article("初稿", None, cx))
                .unwrap();
        })
        .unwrap();
        pump(cx, handle, &app, "tagged version in the timeline", |a, _| {
            a.timeline_sections()
                .iter()
                .flat_map(|s| s.entries.iter())
                .any(|e| e.kind == VersionKind::Tagged)
        });
        let tagged = cx.update(|cx| {
            app.read(cx)
                .timeline_sections()
                .iter()
                .flat_map(|s| s.entries.iter())
                .find(|e| e.kind == VersionKind::Tagged)
                .cloned()
                .unwrap()
        });
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.insert_markdown_at(end, "Third line\n", cx);
                });
                this.flush_current_article_save(cx);
                this.preview_version(&tagged, cx);
            });
        })
        .unwrap();
        pump(cx, handle, &app, "version preview", |a, cx| {
            a.editor().read(cx).is_version_diff_active()
        });
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| this.restore_previewed_version(None, cx));
        })
        .unwrap();
        pump(cx, handle, &app, "restore", |a, cx| {
            !a.editor().read(cx).is_version_diff_active()
                && !a.editor().read(cx).text().contains("Third line")
        });
        let on_disk = fs::read_to_string(root.join("2026-12-04-remote.md")).unwrap();
        assert!(on_disk.contains("Second line") && !on_disk.contains("Third line"));

        // The watcher on the remote side reports changes made by someone else.
        let external = "---\ntitle: Remote Post\n---\nChanged elsewhere\n";
        fs::write(root.join("2026-12-04-remote.md"), external).unwrap();
        fs::write(root.join("2026-12-05-added.md"), "# Added\n").unwrap();
        pump(cx, handle, &app, "external modification", |a, cx| {
            a.editor().read(cx).text() == external && a.workspace_articles().len() == 2
        });

        // New article goes through the server too.
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| this.create_new_article(Some(window), cx));
        })
        .unwrap();
        pump(cx, handle, &app, "new article", |a, _| {
            a.workspace_articles().len() == 3
                && a.current_article_rel_path() != Some("2026-12-04-remote.md")
                && a.current_article_rel_path().is_some()
        });

        // Pasted image in local image mode is stored beside the article on the remote side.
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| {
                this.open_article("2026-12-04-remote.md", Some(window), cx)
            });
        })
        .unwrap();
        pump(cx, handle, &app, "reopen article", |a, _| {
            a.current_article_rel_path() == Some("2026-12-04-remote.md")
        });
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |_, cx| {
                    cx.emit(naoi_editor::EditorEvent::ImagePasteRequested {
                        bytes: minimal_1x1_png(),
                        ext: "png".to_string(),
                        insert_byte_offset: 0,
                    });
                });
            });
        })
        .unwrap();
        pump(cx, handle, &app, "image link in the editor", |a, cx| {
            a.editor().read(cx).text().contains("![图片](")
        });
        let image_dir = root.join("2026-12-04-remote");
        let saved: Vec<_> = fs::read_dir(&image_dir).unwrap().collect();
        assert_eq!(saved.len(), 1);

        // Connection loss shows the bar; closing it returns to the empty state.
        slot.lock().unwrap().as_ref().unwrap().cut();
        pump(cx, handle, &app, "dropped connection", |a, _| a.is_remote_dropped());
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("remote-dropped-bar").visible());
            assert_eq!(
                window.find("remote-dropped-label").label(),
                Some("远程连接已断开")
            );
            window.click("remote-dropped-close-btn", cx);
            window.render_frame(cx);
            assert!(window.try_find("remote-dropped-bar").is_none());
        })
        .unwrap();
        // Closing the bar keeps the article open. The pasted image left unsaved edits, so the
        // menu action keeps the buffer too.
        assert!(cx.update(|cx| app.read(cx).selected_folder().is_some()));
        cx.update(|cx| app.update(cx, |this, cx| this.disconnect_remote(cx)));
        assert!(cx.update(|cx| app.read(cx).selected_folder().is_some()));
        assert!(!cx.update(|cx| app.read(cx).is_remote_connected()));
        let state = naoi_store::AppState::load(&dirs).unwrap();
        assert!(state.last_remote.is_some());
        let _ = seen;
    }

    #[gpui_kit::test]
    fn remote_connect_dialog_password_retry_settings_and_restart(cx: &mut TestAppContext) {
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        let local_data = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "# a\n").unwrap();

        let dirs = AppDirs::from_base(local_data.path());
        let mut settings = naoi_store::AppSettings::default();
        settings.remote_hosts.push(naoi_store::RemoteHostSettings {
            target: "me@fakehost".to_string(),
            server_path: Some("/opt/naoi-server".to_string()),
            port_forwards: vec![naoi_store::PortForwardSetting {
                remote_port: 4000,
                local_port: Some(14000),
                remote_host: None,
            }],
        });
        settings.save(&dirs).unwrap();

        let slot: SharedTransport = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let inner = loopback_connector(remote_data.path(), Arc::clone(&slot), Arc::clone(&seen));
        // The first attempt without a password is refused.
        let connector: workspace::Connector = Arc::new(move |opts| {
            if opts.password.is_none() {
                return Err(anyhow::Error::new(naoi_remote::AuthFailed {
                    user: "me".to_string(),
                    details: vec!["password".to_string()],
                    password_tried: false,
                }));
            }
            inner(opts)
        });
        let (handle, app) = open_remote_test_window(cx, dirs.clone(), Arc::clone(&connector));

        let folder_text = blog.path().to_string_lossy().into_owned();
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |a, cx| a.open_connect_remote(window, cx));
            window.render_frame(cx);
            assert!(window.find("connect-dialog-panel").visible());
        })
        .unwrap();
        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect("me@fakehost".into(), folder_text.clone(), None, None, cx)
            })
        });
        assert!(cx.update(|cx| app.read(cx).is_remote_connecting()));
        pump(cx, handle, &app, "refused attempt", |a, _| {
            !a.is_remote_connecting() && a.connect_dialog_needs_password()
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("connect-dialog-panel").visible());
            assert!(window.find("connect-password-input").visible());
            let err = app.read(cx).connect_dialog_error().unwrap().to_string();
            assert!(err.starts_with("连接失败："), "{err}");
            assert_eq!(window.find("connect-error").label(), Some(err.as_str()));
        })
        .unwrap();

        // Retry with a password; the settings entry supplies server path and forwards.
        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect(
                    "me@fakehost".into(),
                    folder_text.clone(),
                    Some("secret".into()),
                    None,
                    cx,
                )
            })
        });
        pump(cx, handle, &app, "connection with password", |a, _| {
            a.is_remote_connected() && a.selected_folder().is_some()
        });
        assert!(!cx.update(|cx| app.read(cx).is_connect_dialog_open()));
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| this.open_article("a.md", Some(window), cx));
        })
        .unwrap();
        pump(cx, handle, &app, "article", |a, _| {
            a.current_article_rel_path() == Some("a.md")
        });
        cx.update(|cx| app.update(cx, |this, cx| this.flush_all_on_exit(cx)));

        // A new window with the same data directories reconnects by itself.
        let seen2 = Arc::new(Mutex::new(Vec::new()));
        let inner2 = loopback_connector(remote_data.path(), Arc::clone(&slot), Arc::clone(&seen2));
        let (handle2, app2) = open_remote_test_window(cx, dirs, inner2);
        pump(cx, handle2, &app2, "automatic reconnect", |a, _| {
            a.is_remote_connected() && a.current_article_rel_path() == Some("a.md")
        });
        let opts = seen2.lock().unwrap();
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].server_path.as_deref(), Some("/opt/naoi-server"));
        assert_eq!(opts[0].port_forwards.len(), 1);
        assert_eq!(opts[0].port_forwards[0].local_port, Some(14000));
    }

    #[gpui_kit::test]
    fn remote_password_is_remembered_and_forgotten(cx: &mut TestAppContext) {
        use remote_passwords::{MemoryPasswordStore, PasswordStore};
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        let local_data = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "# a\n").unwrap();
        let dirs = AppDirs::from_base(local_data.path());

        let slot: SharedTransport = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let inner = loopback_connector(remote_data.path(), Arc::clone(&slot), Arc::clone(&seen));
        // Only the password "secret" is accepted.
        let connector: workspace::Connector = Arc::new(move |opts| {
            if opts.password.as_deref() != Some("secret") {
                return Err(anyhow::Error::new(naoi_remote::AuthFailed {
                    user: "me".to_string(),
                    details: vec!["password".to_string()],
                    password_tried: opts.password.is_some(),
                }));
            }
            inner(opts)
        });
        let store = Arc::new(MemoryPasswordStore::new());
        let (handle, app) = open_remote_test_window_with_passwords(
            cx,
            dirs.clone(),
            Arc::clone(&connector),
            store.clone(),
        );
        let folder = blog.path().to_string_lossy().into_owned();

        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |a, cx| a.open_connect_remote(window, cx));
        })
        .unwrap();
        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect("me@fakehost".into(), folder.clone(), None, None, cx)
            })
        });
        pump(cx, handle, &app, "refused attempt", |a, _| {
            !a.is_remote_connecting() && a.connect_dialog_needs_password()
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("connect-remember-password").visible());
            assert!(window.find("connect-forget-password").visible());
        })
        .unwrap();

        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect(
                    "me@fakehost".into(),
                    folder.clone(),
                    Some("secret".into()),
                    None,
                    cx,
                )
            })
        });
        pump(cx, handle, &app, "connection with password", |a, _| {
            a.is_remote_connected()
        });
        assert_eq!(
            store.get("me@fakehost:22").unwrap().as_deref(),
            Some("secret")
        );
        let settings_text =
            fs::read_to_string(dirs.settings_path()).unwrap_or_default();
        assert!(!settings_text.contains("secret"));

        // Connecting again without typing uses the saved password.
        cx.update(|cx| app.update(cx, |a, cx| a.disconnect_remote(cx)));
        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect("me@fakehost:22".into(), folder.clone(), None, None, cx)
            })
        });
        pump(cx, handle, &app, "connection with saved password", |a, _| {
            a.is_remote_connected()
        });
        assert!(cx.update(|cx| app.read(cx).has_saved_remote_password("me@fakehost")));

        // Forgetting removes it.
        cx.update(|cx| app.update(cx, |a, cx| a.forget_remote_password("me@fakehost", cx)));
        let notice = cx.update(|cx| app.read(cx).connect_dialog_notice().map(str::to_string));
        assert_eq!(notice.as_deref(), Some("已从钥匙串删除 me@fakehost:22 的密码"));
        for _ in 0..100 {
            if store.get("me@fakehost:22").unwrap().is_none() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(store.get("me@fakehost:22").unwrap(), None);
    }

    // Real ssh end to end run. Needs a reachable ssh server and a built naoi-server:
    //   NAOI_TEST_SSH_TARGET=host NAOI_TEST_SERVER_PATH=/path/to/naoi-server \
    //   cargo test -p naoi-app -- --ignored remote_over_real_ssh
    #[gpui_kit::test]
    #[ignore]
    fn remote_over_real_ssh(cx: &mut TestAppContext) {
        let (Ok(target), Ok(server_path)) = (
            std::env::var("NAOI_TEST_SSH_TARGET"),
            std::env::var("NAOI_TEST_SERVER_PATH"),
        ) else {
            return;
        };
        let blog = tempfile::tempdir().unwrap();
        let local_data = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "# a\n").unwrap();
        let dirs = AppDirs::from_base(local_data.path());
        naoi_store::AppSettings {
            remote_hosts: vec![naoi_store::RemoteHostSettings {
                target: target.clone(),
                server_path: Some(server_path),
                port_forwards: Vec::new(),
            }],
            ..Default::default()
        }
        .save(&dirs)
        .unwrap();
        let creds = Arc::new(MemoryCredentialStore::new());
        let (handle, app) = open_naoi_window_with_services(cx, dirs, creds);

        let folder = blog.path().to_string_lossy().into_owned();
        cx.update(|cx| {
            app.update(cx, |a, cx| {
                a.begin_remote_connect(target.clone(), folder, None, None, cx)
            })
        });
        pump(cx, handle, &app, "ssh connection", |a, _| {
            a.is_remote_connected() && a.selected_folder().is_some()
        });
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| this.open_article("a.md", Some(window), cx));
        })
        .unwrap();
        pump(cx, handle, &app, "article", |a, _| {
            a.current_article_rel_path() == Some("a.md")
        });
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.insert_markdown_at(end, "over ssh\n", cx);
                });
                this.flush_current_article_save(cx);
                this.tag_current_article("ssh", None, cx).unwrap();
            });
        })
        .unwrap();
        pump(cx, handle, &app, "save and tag over ssh", |a, _| {
            fs::read_to_string(blog.path().join("a.md"))
                .unwrap()
                .contains("over ssh")
                && !a.timeline_sections().is_empty()
        });
        cx.update(|cx| app.update(cx, |this, cx| this.disconnect_remote(cx)));
    }

    /// Opens a remote folder with one article and drops the connection.
    fn dropped_remote_with_edit(
        cx: &mut TestAppContext,
    ) -> (
        WindowHandle<Root>,
        Entity<NaoiApp>,
        tempfile::TempDir,
        Vec<tempfile::TempDir>,
    ) {
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        let local_data = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("a.md"), "---\ntitle: A\n---\nbody\n").unwrap();
        let slot: SharedTransport = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connector = loopback_connector(remote_data.path(), Arc::clone(&slot), seen);
        let (handle, app) =
            open_remote_test_window(cx, AppDirs::from_base(local_data.path()), connector);
        connect_remote_and_wait(cx, handle, &app, blog.path());
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| this.open_article("a.md", Some(window), cx));
        })
        .unwrap();
        pump(cx, handle, &app, "article", |a, _| {
            a.current_article_rel_path() == Some("a.md")
        });
        slot.lock().unwrap().as_ref().unwrap().cut();
        pump(cx, handle, &app, "drop", |a, _| a.is_remote_dropped());
        // Edit while disconnected; the autosave path must keep the text.
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.insert_markdown_at(end, "offline edit\n", cx);
                });
                this.flush_current_article_save(cx);
            });
        })
        .unwrap();
        (handle, app, blog, vec![remote_data, local_data])
    }

    #[gpui_kit::test]
    fn remote_reconnect_writes_back_buffer_and_close_keeps_it(cx: &mut TestAppContext) {
        let (handle, app, blog, _keep) = dropped_remote_with_edit(cx);
        // Closing the bar does not discard the buffer.
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("remote-dropped-close-btn", cx);
            window.render_frame(cx);
            assert!(window.try_find("remote-dropped-bar").is_none());
        })
        .unwrap();
        cx.update(|cx| {
            assert!(app.read(cx).editor().read(cx).text().contains("offline edit"));
            assert!(app.read(cx).selected_folder().is_some());
        });
        assert!(
            !fs::read_to_string(blog.path().join("a.md"))
                .unwrap()
                .contains("offline edit")
        );

        cx.update(|cx| app.update(cx, |this, cx| this.reconnect_remote(cx)));
        pump(cx, handle, &app, "buffer written back", |a, _| {
            a.is_remote_connected()
                && fs::read_to_string(blog.path().join("a.md"))
                    .unwrap()
                    .contains("offline edit")
        });
        assert!(!cx.update(|cx| app.read(cx).has_external_conflict()));
    }

    #[gpui_kit::test]
    fn remote_reconnect_with_remote_change_shows_conflict_bar(cx: &mut TestAppContext) {
        let (handle, app, blog, _keep) = dropped_remote_with_edit(cx);
        let theirs = "---\ntitle: A\n---\nchanged remotely\n";
        fs::write(blog.path().join("a.md"), theirs).unwrap();
        cx.update(|cx| app.update(cx, |this, cx| this.reconnect_remote(cx)));
        pump(cx, handle, &app, "conflict bar", |a, _| a.has_external_conflict());
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("conflict-bar").visible());
            assert!(app.read(cx).editor().read(cx).text().contains("offline edit"));
        })
        .unwrap();
        // Neither side was overwritten yet.
        assert_eq!(fs::read_to_string(blog.path().join("a.md")).unwrap(), theirs);
        cx.update_window(handle.into(), |_, window, cx| {
            window.click("conflict-keep-btn", cx);
        })
        .unwrap();
        pump(cx, handle, &app, "local text written", |_, _| {
            fs::read_to_string(blog.path().join("a.md"))
                .unwrap()
                .contains("offline edit")
        });
    }

    #[gpui_kit::test]
    fn remote_saves_keep_inferred_date_and_do_not_rescan_each_time(cx: &mut TestAppContext) {
        let blog = tempfile::tempdir().unwrap();
        let remote_data = tempfile::tempdir().unwrap();
        let local_data = tempfile::tempdir().unwrap();
        fs::write(blog.path().join("nodate.md"), "no front matter\n").unwrap();
        let slot: SharedTransport = Arc::new(Mutex::new(None));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connector = loopback_connector(remote_data.path(), slot, seen);
        let (handle, app) =
            open_remote_test_window(cx, AppDirs::from_base(local_data.path()), connector);
        connect_remote_and_wait(cx, handle, &app, blog.path());
        cx.update_window(handle.into(), |_, window, cx| {
            app.update(cx, |this, cx| this.open_article("nodate.md", Some(window), cx));
        })
        .unwrap();
        pump(cx, handle, &app, "article", |a, _| {
            a.current_article_rel_path() == Some("nodate.md")
        });
        let before = cx.update(|cx| app.read(cx).current_meta_date());
        assert!(before.is_some());
        thread::sleep(Duration::from_millis(1100));
        cx.update_window(handle.into(), |_, _, cx| {
            app.update(cx, |this, cx| {
                this.editor().update(cx, |ed, cx| {
                    let end = ed.text().len();
                    ed.insert_markdown_at(end, "more\n", cx);
                });
                this.flush_current_article_save(cx);
            });
        })
        .unwrap();
        pump(cx, handle, &app, "saved", |_, _| {
            fs::read_to_string(blog.path().join("nodate.md"))
                .unwrap()
                .contains("more")
        });
        assert_eq!(cx.update(|cx| app.read(cx).current_meta_date()), before);
    }
}
