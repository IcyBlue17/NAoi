use gpui_kit::{AppContext as _, QuitMode};
use naoi_app::{NaoiApp, default_window_options, init_app, verify_jetbrains_mono_loaded};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

fn main() {
    naoi_app::crash_log::install();
    let smoke_test = std::env::args().any(|arg| arg == "--smoke-test");

    if smoke_test {
        let passed = Arc::new(AtomicBool::new(false));
        let error_slot = Arc::new(Mutex::new(None::<String>));
        let passed_cb = passed.clone();
        let error_cb = error_slot.clone();

        gpui_kit::application()
            .with_quit_mode(QuitMode::Explicit)
            .run(move |cx| {
                if let Err(err) = init_app(cx) {
                    record_smoke_error(&error_cb, cx, err);
                    return;
                }

                if let Err(err) = verify_jetbrains_mono_loaded(cx) {
                    record_smoke_error(&error_cb, cx, err);
                    return;
                }

                let opened = gpui_kit::open_window(default_window_options(cx), cx, |window, cx| {
                    cx.new(|cx| NaoiApp::new(window, cx))
                });

                let (window, app) = match opened {
                    Ok(pair) => pair,
                    Err(err) => {
                        record_smoke_error(&error_cb, cx, err);
                        return;
                    }
                };

                let passed_task = passed_cb.clone();
                let error_task = error_cb.clone();
                cx.spawn(async move |cx| {
                    let first_frame = window.update(cx, |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                        let _ = app.read(cx).items().len();
                    });

                    if let Err(err) = first_frame {
                        if let Ok(mut guard) = error_task.lock() {
                            *guard = Some(format!("smoke test first frame failed: {err:#}"));
                        }
                        cx.update(|cx| cx.quit());
                        return;
                    }

                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;

                    let close_res = window.update(cx, |_, window, _| {
                        window.remove_window();
                    });

                    match close_res {
                        Ok(()) => {
                            passed_task.store(true, Ordering::SeqCst);
                        }
                        Err(err) => {
                            if let Ok(mut guard) = error_task.lock() {
                                *guard = Some(format!("smoke test window close failed: {err:#}"));
                            }
                        }
                    }

                    cx.update(|cx| cx.quit());
                })
                .detach();
            });

        if !passed.load(Ordering::SeqCst) {
            if let Ok(guard) = error_slot.lock()
                && let Some(msg) = guard.as_ref()
            {
                eprintln!("smoke test failed: {msg}");
            } else {
                eprintln!("smoke test did not complete");
            }
            std::process::exit(1);
        }
        return;
    }

    gpui_kit::application().run(|cx| {
        init_app(cx).expect("failed to initialize NAoi application");
        gpui_kit::open_window(default_window_options(cx), cx, |window, cx| {
            cx.new(|cx| NaoiApp::new(window, cx))
        })
        .expect("failed to open NAoi main window");
    });
}

fn record_smoke_error(
    error_slot: &Arc<Mutex<Option<String>>>,
    cx: &gpui_kit::App,
    err: anyhow::Error,
) {
    if let Ok(mut guard) = error_slot.lock() {
        *guard = Some(format!("{err:#}"));
    }
    cx.quit();
}
