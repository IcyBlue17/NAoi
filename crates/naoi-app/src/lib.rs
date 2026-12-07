pub mod app;
pub mod crash_log;
pub mod library;
pub mod links;
pub mod menus;
pub mod settings;
pub mod settings_view;
pub mod thumbs;
pub mod ui;
pub mod updater;

use anyhow::{Context, bail};
use gpui_kit::{App, TitlebarOptions, WindowBounds, WindowOptions, point, px, size};
use naoi_theme::NaoiTheme;
use std::borrow::Cow;

pub use app::{NaoiApp, actions, register_keybindings};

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
    register_keybindings(cx);
    Ok(())
}

pub fn default_window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, size(px(820.0), px(680.0)), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("NAoi".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.0), px(12.0))),
        }),
        window_min_size: Some(size(px(560.0), px(480.0))),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests;
