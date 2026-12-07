use std::borrow::Cow;

use anyhow::{Context, bail};
use gpui_kit::{App, Global, Hsla, SharedString, px, rgba};
use serde::{Deserialize, Serialize};

const DAY_THEME_JSON: &str = include_str!("../themes/day.json");
const NIGHT_THEME_JSON: &str = include_str!("../themes/night.json");

pub const UI_FONT_FAMILY: &str = "JetBrains Mono";
pub const UI_FONT_SIZE_PX: f32 = 13.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    #[serde(alias = "day")]
    Day,
    #[serde(alias = "night")]
    Night,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeColors {
    /// Window background.
    pub bg: String,
    /// Cards, inputs and list rows.
    pub bg_surface: String,
    pub bg_hover: String,
    pub border: String,
    pub text: String,
    pub text_muted: String,
    pub accent: String,
    /// Text drawn on top of `accent`.
    pub accent_text: String,
    pub selection: String,
    pub shadow_overlay: String,
    pub success: String,
    pub danger: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NaoiTheme {
    pub name: String,
    pub mode: ThemeMode,
    pub colors: ThemeColors,
}

impl Default for NaoiTheme {
    fn default() -> Self {
        Self::day()
    }
}

impl Global for NaoiTheme {}

#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPalette {
    pub mode: ThemeMode,
    pub bg: Hsla,
    pub bg_surface: Hsla,
    pub bg_hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_text: Hsla,
    pub selection: Hsla,
    pub shadow_overlay: Hsla,
    pub success: Hsla,
    pub danger: Hsla,
    pub font_family: SharedString,
}

impl NaoiTheme {
    pub fn day() -> Self {
        Self::from_json_str(DAY_THEME_JSON).expect("built-in day theme JSON must be valid")
    }

    pub fn night() -> Self {
        Self::from_json_str(NIGHT_THEME_JSON).expect("built-in night theme JSON must be valid")
    }

    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Day => Self::day(),
            ThemeMode::Night => Self::night(),
        }
    }

    pub fn from_json_str(json: &str) -> anyhow::Result<Self> {
        let theme: Self = serde_json::from_str(json).context("failed to parse theme JSON")?;
        theme.resolve_palette()?;
        Ok(theme)
    }

    pub fn palette(&self) -> ResolvedPalette {
        self.resolve_palette()
            .expect("theme colors must be valid hex values")
    }

    fn resolve_palette(&self) -> anyhow::Result<ResolvedPalette> {
        let c = &self.colors;
        let parse = |name: &str, value: &str| {
            parse_hex_hsla(value).with_context(|| format!("invalid {name} hex color"))
        };
        Ok(ResolvedPalette {
            mode: self.mode,
            bg: parse("bg", &c.bg)?,
            bg_surface: parse("bg_surface", &c.bg_surface)?,
            bg_hover: parse("bg_hover", &c.bg_hover)?,
            border: parse("border", &c.border)?,
            text: parse("text", &c.text)?,
            text_muted: parse("text_muted", &c.text_muted)?,
            accent: parse("accent", &c.accent)?,
            accent_text: parse("accent_text", &c.accent_text)?,
            selection: parse("selection", &c.selection)?,
            shadow_overlay: parse("shadow_overlay", &c.shadow_overlay)?,
            success: parse("success", &c.success)?,
            danger: parse("danger", &c.danger)?,
            font_family: SharedString::new_static(UI_FONT_FAMILY),
        })
    }

    pub fn apply(&self, cx: &mut App) {
        let palette = self.palette();
        cx.set_global(self.clone());
        apply_component_theme(&palette, cx);
    }

    pub fn active(cx: &App) -> Self {
        cx.try_global::<Self>().cloned().unwrap_or_else(Self::day)
    }
}

fn apply_component_theme(palette: &ResolvedPalette, cx: &mut App) {
    if !cx.has_global::<gpui_kit::component::Theme>() {
        return;
    }

    let component_mode = match palette.mode {
        ThemeMode::Day => gpui_kit::component::ThemeMode::Light,
        ThemeMode::Night => gpui_kit::component::ThemeMode::Dark,
    };

    // Switch mode before assigning custom colors because Theme::update reloads
    // the default theme for a mode when theme.mode changes inside the closure.
    if gpui_kit::component::Theme::global(cx).mode != component_mode {
        gpui_kit::component::Theme::change(component_mode, None, cx);
    }

    gpui_kit::component::Theme::update(cx, |theme| {
        theme.font_family = palette.font_family.clone();
        theme.mono_font_family = palette.font_family.clone();
        theme.mono_font_size = px(UI_FONT_SIZE_PX);

        theme.colors.background = palette.bg;
        theme.colors.foreground = palette.text;
        theme.colors.muted = palette.bg_hover;
        theme.colors.muted_foreground = palette.text_muted;
        theme.colors.border = palette.border;
        theme.colors.input = palette.border;
        theme.colors.popover = palette.bg_surface;
        theme.colors.popover_foreground = palette.text;
        theme.colors.accent = palette.bg_hover;
        theme.colors.accent_foreground = palette.text;
        theme.colors.primary = palette.accent;
        theme.colors.primary_foreground = palette.accent_text;
        theme.colors.primary_hover = palette.accent;
        theme.colors.primary_active = palette.accent;
        theme.colors.secondary = palette.bg_surface;
        theme.colors.secondary_foreground = palette.text;
        theme.colors.secondary_hover = palette.bg_hover;
        theme.colors.secondary_active = palette.bg_hover;
        theme.colors.button = palette.bg_surface;
        theme.colors.button_foreground = palette.text;
        theme.colors.button_hover = palette.bg_hover;
        theme.colors.button_active = palette.bg_hover;
        theme.colors.button_primary = palette.accent;
        theme.colors.button_primary_foreground = palette.accent_text;
        theme.colors.button_primary_hover = palette.accent;
        theme.colors.button_primary_active = palette.accent;
        theme.colors.button_secondary = palette.bg_surface;
        theme.colors.button_secondary_foreground = palette.text;
        theme.colors.button_secondary_hover = palette.bg_hover;
        theme.colors.button_secondary_active = palette.bg_hover;
        theme.colors.group_box = palette.bg_surface;
        theme.colors.group_box_foreground = palette.text;
        theme.colors.selection = palette.selection;
        theme.colors.sidebar = palette.bg;
        theme.colors.sidebar_foreground = palette.text;
        theme.colors.sidebar_border = palette.border;
        theme.colors.sidebar_accent = palette.bg_hover;
        theme.colors.sidebar_accent_foreground = palette.text;
        theme.colors.sidebar_primary = palette.accent;
        theme.colors.sidebar_primary_foreground = palette.accent_text;
        theme.colors.title_bar = palette.bg;
        theme.colors.title_bar_border = palette.border;
        theme.colors.status_bar = palette.bg;
        theme.colors.status_bar_border = palette.border;
        theme.colors.tab_bar = palette.bg;
        theme.colors.tab_active = palette.bg_surface;
        theme.colors.tab_foreground = palette.text_muted;
        theme.colors.tab_active_foreground = palette.text;
        theme.colors.list = palette.bg_surface;
        theme.colors.list_hover = palette.bg_hover;
        theme.colors.list_active = palette.selection;
        theme.colors.list_active_border = palette.accent;
        theme.colors.list_highlight_foreground = palette.accent;
        theme.colors.link = palette.accent;
        theme.colors.link_hover = palette.accent;
        theme.colors.link_active = palette.accent;
        theme.colors.scrollbar = palette.bg.alpha(0.0);
        theme.colors.scrollbar_thumb = palette.text_muted.alpha(0.35);
        theme.colors.scrollbar_thumb_hover = palette.text_muted.alpha(0.55);
        theme.colors.drag_border = palette.accent;
        theme.colors.drop_target = palette.selection;
        theme.colors.overlay = palette.shadow_overlay;
        theme.colors.window_border = palette.border;
        theme.colors.caret = palette.accent;
        theme.colors.ring = palette.accent;
        theme.colors.danger = palette.danger;
        theme.colors.success = palette.success;
    });
}

pub fn register_fonts(cx: &App, fonts: Vec<Cow<'static, [u8]>>) -> anyhow::Result<()> {
    cx.text_system().add_fonts(fonts)
}

pub fn parse_hex_hsla(hex: &str) -> anyhow::Result<Hsla> {
    let trimmed = hex.trim();
    let raw = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !raw.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        bail!("hex color contains non-hex characters: {hex}");
    }

    let packed = match raw.len() {
        6 => {
            let rgb = u32::from_str_radix(raw, 16)
                .with_context(|| format!("failed to parse 6-digit hex color: {hex}"))?;
            (rgb << 8) | 0xFF
        }
        8 => u32::from_str_radix(raw, 16)
            .with_context(|| format!("failed to parse 8-digit hex color: {hex}"))?,
        _ => bail!("hex color must have 6 or 8 hex digits: {hex}"),
    };

    Ok(rgba(packed).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Rgba, TestAppContext};

    fn assert_rgba_eq(actual: Hsla, expected_rgba: u32) {
        let converted = Rgba::from(actual);
        let expected = rgba(expected_rgba);
        assert!((converted.r - expected.r).abs() < 0.01);
        assert!((converted.g - expected.g).abs() < 0.01);
        assert!((converted.b - expected.b).abs() < 0.01);
        assert!((converted.a - expected.a).abs() < 0.005);
    }

    /// Hue in degrees of a colour, to check the palette leans cool (blue) rather than warm.
    fn hue_degrees(c: Hsla) -> f32 {
        c.h * 360.0
    }

    #[test]
    fn built_in_themes_parse() {
        let day = NaoiTheme::day();
        assert_eq!(day.mode, ThemeMode::Day);
        assert_rgba_eq(day.palette().accent, 0x3567D6FF);
        let night = NaoiTheme::night();
        assert_eq!(night.mode, ThemeMode::Night);
        assert_rgba_eq(night.palette().bg, 0x15171CFF);
        assert_eq!(NaoiTheme::for_mode(ThemeMode::Night), night);
    }

    #[test]
    fn palettes_are_cool_toned() {
        for theme in [NaoiTheme::day(), NaoiTheme::night()] {
            let p = theme.palette();
            for (name, color) in [("accent", p.accent), ("bg", p.bg), ("border", p.border)] {
                let hue = hue_degrees(color);
                assert!(
                    (180.0..=260.0).contains(&hue),
                    "{} {name} hue {hue} is not in the blue range",
                    theme.name
                );
            }
        }
    }

    #[test]
    fn night_background_is_not_pure_black() {
        let p = NaoiTheme::night().palette();
        let rgb = Rgba::from(p.bg);
        assert!(rgb.r > 0.05 && rgb.g > 0.05 && rgb.b > 0.05);
    }

    #[test]
    fn parse_hex_hsla_handles_6_and_8_digits() {
        assert_rgba_eq(parse_hex_hsla("#f5f6f8").unwrap(), 0xF5F6F8FF);
        let sel = parse_hex_hsla(" #3567D61F ").unwrap();
        assert!((sel.a - (0x1F as f32 / 255.0)).abs() < 1e-5);
        for invalid in ["", "#", "#12345", "#1234567", "#GGGGGG", "not-a-color"] {
            assert!(
                parse_hex_hsla(invalid).is_err(),
                "expected err for {invalid}"
            );
        }
    }

    #[test]
    fn from_json_str_rejects_invalid_hex() {
        let json = DAY_THEME_JSON.replace("#F5F6F8", "#ZZZZZZ");
        assert!(NaoiTheme::from_json_str(&json).is_err());
    }

    #[gpui_kit::test]
    fn apply_updates_component_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(NaoiTheme::active(cx), NaoiTheme::day());
            gpui_kit::init(cx);
            let night = NaoiTheme::night();
            let p = night.palette();
            night.apply(cx);
            assert_eq!(NaoiTheme::active(cx), night);
            let comp = gpui_kit::component::Theme::global(cx);
            assert_eq!(comp.mode, gpui_kit::component::ThemeMode::Dark);
            assert_eq!(comp.colors.background, p.bg);
            assert_eq!(comp.colors.primary, p.accent);

            NaoiTheme::day().apply(cx);
            let comp = gpui_kit::component::Theme::global(cx);
            assert_eq!(comp.mode, gpui_kit::component::ThemeMode::Light);
        });
    }
}
