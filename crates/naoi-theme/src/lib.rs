use std::borrow::Cow;

use anyhow::{Context, bail};
use gpui_kit::{App, Global, Hsla, SharedString, px, rgba};
use serde::{Deserialize, Serialize};

const DAY_THEME_JSON: &str = include_str!("../themes/day.json");
const NIGHT_THEME_JSON: &str = include_str!("../themes/night.json");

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
    pub bg_editor: String,
    pub bg_surface: String,
    pub bg_overlay: String,
    pub bg_hover: String,
    pub border: String,
    pub text: String,
    pub text_muted: String,
    pub accent: String,
    pub selection: String,
    pub shadow_overlay: String,
    #[serde(default = "default_alert_note")]
    pub alert_note: String,
    #[serde(default = "default_alert_tip")]
    pub alert_tip: String,
    #[serde(default = "default_alert_important")]
    pub alert_important: String,
    #[serde(default = "default_alert_warning")]
    pub alert_warning: String,
    #[serde(default = "default_alert_caution")]
    pub alert_caution: String,
    #[serde(default = "default_diff_added")]
    pub diff_added: String,
    #[serde(default = "default_diff_modified")]
    pub diff_modified: String,
    #[serde(default = "default_diff_deleted")]
    pub diff_deleted: String,
}

fn default_alert_note() -> String {
    "#5E8C8A".to_string()
}

fn default_alert_tip() -> String {
    "#6E8F6B".to_string()
}

fn default_alert_important() -> String {
    "#C8743C".to_string()
}

fn default_alert_warning() -> String {
    "#C98A3B".to_string()
}

fn default_alert_caution() -> String {
    "#B8584A".to_string()
}

fn default_diff_added() -> String {
    "#6E8F6B".to_string()
}

fn default_diff_modified() -> String {
    "#C98A3B".to_string()
}

fn default_diff_deleted() -> String {
    "#B8584A".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeTypography {
    pub ui_font_family: String,
    pub editor_font_family: String,
    pub cjk_fallback_fonts: Vec<String>,
    pub ui_font_size_px: f32,
    pub editor_font_size_px: f32,
    pub editor_line_height: f32,
}

impl Default for ThemeTypography {
    fn default() -> Self {
        Self {
            ui_font_family: "JetBrains Mono".to_string(),
            editor_font_family: "JetBrains Mono".to_string(),
            cjk_fallback_fonts: vec![
                "LXGW WenKai".to_string(),
                "霞鹜文楷".to_string(),
                "Source Han Serif SC".to_string(),
                "思源宋体".to_string(),
                "PingFang SC".to_string(),
                "Noto Sans CJK SC".to_string(),
            ],
            ui_font_size_px: 13.0,
            editor_font_size_px: 17.0,
            editor_line_height: 1.8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NaoiTheme {
    pub name: String,
    pub mode: ThemeMode,
    pub colors: ThemeColors,
    #[serde(default)]
    pub typography: ThemeTypography,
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
    pub bg_editor: Hsla,
    pub bg_surface: Hsla,
    pub bg_overlay: Hsla,
    pub bg_hover: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub selection: Hsla,
    pub shadow_overlay: Hsla,
    pub alert_note: Hsla,
    pub alert_tip: Hsla,
    pub alert_important: Hsla,
    pub alert_warning: Hsla,
    pub alert_caution: Hsla,
    pub diff_added: Hsla,
    pub diff_modified: Hsla,
    pub diff_deleted: Hsla,
    pub ui_font_family: SharedString,
    pub editor_font_family: SharedString,
    pub ui_font_size_px: f32,
    pub editor_font_size_px: f32,
    pub editor_line_height: f32,
}

impl NaoiTheme {
    pub fn day() -> Self {
        Self::from_json_str(DAY_THEME_JSON).expect("built-in day theme JSON must be valid")
    }

    pub fn night() -> Self {
        Self::from_json_str(NIGHT_THEME_JSON).expect("built-in night theme JSON must be valid")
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
        Ok(ResolvedPalette {
            mode: self.mode,
            bg_editor: parse_hex_hsla(&self.colors.bg_editor)
                .context("invalid bg_editor hex color")?,
            bg_surface: parse_hex_hsla(&self.colors.bg_surface)
                .context("invalid bg_surface hex color")?,
            bg_overlay: parse_hex_hsla(&self.colors.bg_overlay)
                .context("invalid bg_overlay hex color")?,
            bg_hover: parse_hex_hsla(&self.colors.bg_hover)
                .context("invalid bg_hover hex color")?,
            border: parse_hex_hsla(&self.colors.border).context("invalid border hex color")?,
            text: parse_hex_hsla(&self.colors.text).context("invalid text hex color")?,
            text_muted: parse_hex_hsla(&self.colors.text_muted)
                .context("invalid text_muted hex color")?,
            accent: parse_hex_hsla(&self.colors.accent).context("invalid accent hex color")?,
            selection: parse_hex_hsla(&self.colors.selection)
                .context("invalid selection hex color")?,
            shadow_overlay: parse_hex_hsla(&self.colors.shadow_overlay)
                .context("invalid shadow_overlay hex color")?,
            alert_note: parse_hex_hsla(&self.colors.alert_note)
                .context("invalid alert_note hex color")?,
            alert_tip: parse_hex_hsla(&self.colors.alert_tip)
                .context("invalid alert_tip hex color")?,
            alert_important: parse_hex_hsla(&self.colors.alert_important)
                .context("invalid alert_important hex color")?,
            alert_warning: parse_hex_hsla(&self.colors.alert_warning)
                .context("invalid alert_warning hex color")?,
            alert_caution: parse_hex_hsla(&self.colors.alert_caution)
                .context("invalid alert_caution hex color")?,
            diff_added: parse_hex_hsla(&self.colors.diff_added)
                .context("invalid diff_added hex color")?,
            diff_modified: parse_hex_hsla(&self.colors.diff_modified)
                .context("invalid diff_modified hex color")?,
            diff_deleted: parse_hex_hsla(&self.colors.diff_deleted)
                .context("invalid diff_deleted hex color")?,
            ui_font_family: SharedString::from(self.typography.ui_font_family.clone()),
            editor_font_family: SharedString::from(self.typography.editor_font_family.clone()),
            ui_font_size_px: self.typography.ui_font_size_px,
            editor_font_size_px: self.typography.editor_font_size_px,
            editor_line_height: self.typography.editor_line_height,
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
        theme.font_family = palette.ui_font_family.clone();
        theme.mono_font_family = palette.editor_font_family.clone();
        theme.mono_font_size = px(palette.ui_font_size_px);

        theme.colors.background = palette.bg_editor;
        theme.colors.foreground = palette.text;
        theme.colors.muted = palette.bg_surface;
        theme.colors.muted_foreground = palette.text_muted;
        theme.colors.border = palette.border;
        theme.colors.input = palette.border;
        theme.colors.popover = palette.bg_overlay;
        theme.colors.popover_foreground = palette.text;
        theme.colors.accent = palette.bg_hover;
        theme.colors.accent_foreground = palette.text;
        theme.colors.primary = palette.accent;
        theme.colors.primary_foreground = palette.bg_editor;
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
        theme.colors.button_primary_foreground = palette.bg_editor;
        theme.colors.button_primary_hover = palette.accent;
        theme.colors.button_primary_active = palette.accent;
        theme.colors.button_secondary = palette.bg_surface;
        theme.colors.button_secondary_foreground = palette.text;
        theme.colors.button_secondary_hover = palette.bg_hover;
        theme.colors.button_secondary_active = palette.bg_hover;
        theme.colors.group_box = palette.bg_surface;
        theme.colors.group_box_foreground = palette.text;
        theme.colors.selection = palette.selection;
        theme.colors.sidebar = palette.bg_surface;
        theme.colors.sidebar_foreground = palette.text;
        theme.colors.sidebar_border = palette.border;
        theme.colors.sidebar_accent = palette.bg_hover;
        theme.colors.sidebar_accent_foreground = palette.text;
        theme.colors.sidebar_primary = palette.accent;
        theme.colors.sidebar_primary_foreground = palette.bg_editor;
        theme.colors.title_bar = palette.bg_surface;
        theme.colors.title_bar_border = palette.border;
        theme.colors.status_bar = palette.bg_surface;
        theme.colors.status_bar_border = palette.border;
        theme.colors.tab_bar = palette.bg_surface;
        theme.colors.tab_active = palette.bg_editor;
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
        theme.colors.scrollbar = palette.bg_editor.alpha(0.0);
        theme.colors.scrollbar_thumb = palette.text_muted.alpha(0.35);
        theme.colors.scrollbar_thumb_hover = palette.text_muted.alpha(0.55);
        theme.colors.drag_border = palette.accent;
        theme.colors.drop_target = palette.selection;
        theme.colors.overlay = palette.shadow_overlay;
        theme.colors.window_border = palette.border;
        theme.colors.caret = palette.accent;
        theme.colors.ring = palette.accent;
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

    #[test]
    fn day_theme_json_parses_expected_values() {
        let day = NaoiTheme::day();
        assert_eq!(day.name, "纸");
        assert_eq!(day.mode, ThemeMode::Day);
        assert_eq!(day.colors.bg_editor, "#FAF6EF");
        assert_eq!(day.colors.bg_surface, "#F2ECE1");
        assert_eq!(day.colors.bg_overlay, "#EFE7DA");
        assert_eq!(day.colors.bg_hover, "#E9DFCF");
        assert_eq!(day.colors.border, "#E3DACB");
        assert_eq!(day.colors.text, "#3B3530");
        assert_eq!(day.colors.text_muted, "#9A8F84");
        assert_eq!(day.colors.accent, "#C8743C");
        assert_eq!(day.colors.selection, "#C8743C2E");
        assert_eq!(day.colors.shadow_overlay, "#503C2814");
        assert_eq!(day.colors.alert_note, "#5E8C8A");
        assert_eq!(day.colors.alert_tip, "#6E8F6B");
        assert_eq!(day.colors.alert_important, "#C8743C");
        assert_eq!(day.colors.alert_warning, "#C98A3B");
        assert_eq!(day.colors.alert_caution, "#B8584A");
        assert_eq!(day.colors.diff_added, "#6E8F6B");
        assert_eq!(day.colors.diff_modified, "#C98A3B");
        assert_eq!(day.colors.diff_deleted, "#B8584A");

        let palette = day.palette();
        assert_eq!(palette.mode, ThemeMode::Day);
        assert_rgba_eq(palette.bg_editor, 0xFAF6EFFF);
        assert_rgba_eq(palette.bg_surface, 0xF2ECE1FF);
        assert_rgba_eq(palette.bg_overlay, 0xEFE7DAFF);
        assert_rgba_eq(palette.bg_hover, 0xE9DFCFFF);
        assert_rgba_eq(palette.border, 0xE3DACBFF);
        assert_rgba_eq(palette.text, 0x3B3530FF);
        assert_rgba_eq(palette.text_muted, 0x9A8F84FF);
        assert_rgba_eq(palette.accent, 0xC8743CFF);
        assert_rgba_eq(palette.selection, 0xC8743C2E);
        assert_rgba_eq(palette.shadow_overlay, 0x503C2814);
        assert_rgba_eq(palette.alert_note, 0x5E8C8AFF);
        assert_rgba_eq(palette.alert_tip, 0x6E8F6BFF);
        assert_rgba_eq(palette.alert_important, 0xC8743CFF);
        assert_rgba_eq(palette.alert_warning, 0xC98A3BFF);
        assert_rgba_eq(palette.alert_caution, 0xB8584AFF);
        assert_rgba_eq(palette.diff_added, 0x6E8F6BFF);
        assert_rgba_eq(palette.diff_modified, 0xC98A3BFF);
        assert_rgba_eq(palette.diff_deleted, 0xB8584AFF);
    }

    #[test]
    fn night_theme_json_parses_and_is_not_pure_black() {
        let night = NaoiTheme::night();
        assert_eq!(night.name, "灯下");
        assert_eq!(night.mode, ThemeMode::Night);
        assert_eq!(night.colors.bg_editor, "#2A2420");
        assert_eq!(night.colors.bg_surface, "#221D1A");
        assert_eq!(night.colors.bg_overlay, "#2F2823");
        assert_eq!(night.colors.bg_hover, "#332B26");
        assert_eq!(night.colors.border, "#3A322D");
        assert_eq!(night.colors.text, "#E8DFD3");
        assert_eq!(night.colors.text_muted, "#8C8077");
        assert_eq!(night.colors.accent, "#E0A06A");
        assert_eq!(night.colors.selection, "#E0A06A38");
        assert_eq!(night.colors.shadow_overlay, "#0A080652");
        assert_eq!(night.colors.alert_note, "#7FA8A5");
        assert_eq!(night.colors.alert_tip, "#88AA84");
        assert_eq!(night.colors.alert_important, "#E0A06A");
        assert_eq!(night.colors.alert_warning, "#DFA659");
        assert_eq!(night.colors.alert_caution, "#D67668");
        assert_eq!(night.colors.diff_added, "#88AA84");
        assert_eq!(night.colors.diff_modified, "#DFA659");
        assert_eq!(night.colors.diff_deleted, "#D67668");

        let palette = night.palette();
        assert_eq!(palette.mode, ThemeMode::Night);
        assert_ne!(night.colors.bg_editor.to_ascii_lowercase(), "#000000");
        let editor_rgb = Rgba::from(palette.bg_editor);
        assert!(editor_rgb.r > 0.05 && editor_rgb.g > 0.05 && editor_rgb.b > 0.05);
        assert_ne!(palette.bg_editor, Hsla::black());
        assert_ne!(palette.bg_surface, Hsla::black());

        assert_rgba_eq(palette.bg_editor, 0x2A2420FF);
        assert_rgba_eq(palette.bg_surface, 0x221D1AFF);
        assert_rgba_eq(palette.bg_overlay, 0x2F2823FF);
        assert_rgba_eq(palette.bg_hover, 0x332B26FF);
        assert_rgba_eq(palette.border, 0x3A322DFF);
        assert_rgba_eq(palette.text, 0xE8DFD3FF);
        assert_rgba_eq(palette.text_muted, 0x8C8077FF);
        assert_rgba_eq(palette.accent, 0xE0A06AFF);
        assert_rgba_eq(palette.selection, 0xE0A06A38);
        assert_rgba_eq(palette.shadow_overlay, 0x0A080652);
        assert_rgba_eq(palette.alert_note, 0x7FA8A5FF);
        assert_rgba_eq(palette.alert_tip, 0x88AA84FF);
        assert_rgba_eq(palette.alert_important, 0xE0A06AFF);
        assert_rgba_eq(palette.alert_warning, 0xDFA659FF);
        assert_rgba_eq(palette.alert_caution, 0xD67668FF);
        assert_rgba_eq(palette.diff_added, 0x88AA84FF);
        assert_rgba_eq(palette.diff_modified, 0xDFA659FF);
        assert_rgba_eq(palette.diff_deleted, 0xD67668FF);
    }

    #[test]
    fn from_json_str_uses_default_typography_and_semantic_colors_when_omitted() {
        let json = r##"{
            "name": "Custom",
            "mode": "Day",
            "colors": {
                "bg_editor": "#FAF6EF",
                "bg_surface": "#F2ECE1",
                "bg_overlay": "#EFE7DA",
                "bg_hover": "#E9DFCF",
                "border": "#E3DACB",
                "text": "#3B3530",
                "text_muted": "#9A8F84",
                "accent": "#C8743C",
                "selection": "#C8743C2E",
                "shadow_overlay": "#503C2814"
            }
        }"##;
        let parsed = NaoiTheme::from_json_str(json).expect("custom JSON should parse");
        assert_eq!(parsed.typography, ThemeTypography::default());
        assert_eq!(parsed.colors.alert_note, "#5E8C8A");
        assert_eq!(parsed.colors.alert_tip, "#6E8F6B");
        assert_eq!(parsed.colors.alert_important, "#C8743C");
        assert_eq!(parsed.colors.alert_warning, "#C98A3B");
        assert_eq!(parsed.colors.alert_caution, "#B8584A");
        assert_eq!(parsed.colors.diff_added, "#6E8F6B");
        assert_eq!(parsed.colors.diff_modified, "#C98A3B");
        assert_eq!(parsed.colors.diff_deleted, "#B8584A");
    }

    #[test]
    fn from_json_str_rejects_invalid_hex() {
        let json = r##"{
            "name": "Broken",
            "mode": "Night",
            "colors": {
                "bg_editor": "#ZZZZZZ",
                "bg_surface": "#221D1A",
                "bg_overlay": "#2F2823",
                "bg_hover": "#332B26",
                "border": "#3A322D",
                "text": "#E8DFD3",
                "text_muted": "#8C8077",
                "accent": "#E0A06A",
                "selection": "#E0A06A38",
                "shadow_overlay": "#0A080652"
            }
        }"##;
        assert!(NaoiTheme::from_json_str(json).is_err());

        let invalid_semantic = r##"{
            "name": "BrokenSemantic",
            "mode": "Day",
            "colors": {
                "bg_editor": "#FAF6EF",
                "bg_surface": "#F2ECE1",
                "bg_overlay": "#EFE7DA",
                "bg_hover": "#E9DFCF",
                "border": "#E3DACB",
                "text": "#3B3530",
                "text_muted": "#9A8F84",
                "accent": "#C8743C",
                "selection": "#C8743C2E",
                "shadow_overlay": "#503C2814",
                "alert_note": "#GGGGGG"
            }
        }"##;
        assert!(NaoiTheme::from_json_str(invalid_semantic).is_err());
    }

    #[test]
    fn parse_hex_hsla_handles_6_and_8_digit_hex_and_alpha() {
        let opaque = parse_hex_hsla("#faf6ef").expect("6-digit hex should parse");
        assert_rgba_eq(opaque, 0xFAF6EFFF);
        assert!((opaque.a - 1.0).abs() < 1e-6);

        let day_selection = parse_hex_hsla("#C8743C2E").expect("8-digit day selection should parse");
        assert_rgba_eq(day_selection, 0xC8743C2E);
        assert!((day_selection.a - (0x2E as f32 / 255.0)).abs() < 1e-5);

        let night_selection =
            parse_hex_hsla("#E0A06A38").expect("8-digit night selection should parse");
        assert_rgba_eq(night_selection, 0xE0A06A38);
        assert!((night_selection.a - (0x38 as f32 / 255.0)).abs() < 1e-5);

        let day_shadow = parse_hex_hsla("  #503C2814 ").expect("trimmed hex should parse");
        assert_rgba_eq(day_shadow, 0x503C2814);
        assert!((day_shadow.a - (0x14 as f32 / 255.0)).abs() < 1e-5);
    }

    #[test]
    fn parse_hex_hsla_rejects_invalid_hex() {
        for invalid in [
            "",
            "#",
            "#12345",
            "#1234567",
            "#123456789",
            "#GGGGGG",
            "+12345",
            "not-a-color",
        ] {
            assert!(parse_hex_hsla(invalid).is_err(), "expected err for {invalid}");
        }
    }

    #[test]
    fn typography_defaults_match_specification() {
        let typo = ThemeTypography::default();
        assert_eq!(typo.ui_font_family, "JetBrains Mono");
        assert_eq!(typo.editor_font_family, "JetBrains Mono");
        assert_eq!(
            typo.cjk_fallback_fonts,
            vec![
                "LXGW WenKai",
                "霞鹜文楷",
                "Source Han Serif SC",
                "思源宋体",
                "PingFang SC",
                "Noto Sans CJK SC",
            ]
        );
        assert!((typo.ui_font_size_px - 13.0).abs() < f32::EPSILON);
        assert!((typo.editor_font_size_px - 17.0).abs() < f32::EPSILON);
        assert!((typo.editor_line_height - 1.8).abs() < f32::EPSILON);

        let palette = NaoiTheme::day().palette();
        assert_eq!(palette.ui_font_family, SharedString::from("JetBrains Mono"));
        assert_eq!(
            palette.editor_font_family,
            SharedString::from("JetBrains Mono")
        );
        assert!((palette.ui_font_size_px - 13.0).abs() < f32::EPSILON);
        assert!((palette.editor_font_size_px - 17.0).abs() < f32::EPSILON);
        assert!((palette.editor_line_height - 1.8).abs() < f32::EPSILON);
    }

    #[gpui_kit::test]
    fn apply_and_active_track_global_theme_without_component_init(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(NaoiTheme::active(cx), NaoiTheme::day());

            let night = NaoiTheme::night();
            night.apply(cx);
            assert_eq!(NaoiTheme::active(cx), night);

            let day = NaoiTheme::day();
            day.apply(cx);
            assert_eq!(NaoiTheme::active(cx), day);
        });
    }

    #[gpui_kit::test]
    fn apply_updates_component_and_base_themes_when_initialized(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            register_fonts(cx, Vec::new()).expect("empty font list should succeed");

            let night = NaoiTheme::night();
            let night_palette = night.palette();
            night.apply(cx);

            assert_eq!(NaoiTheme::active(cx), night);
            let comp = gpui_kit::component::Theme::global(cx);
            assert_eq!(comp.mode, gpui_kit::component::ThemeMode::Dark);
            assert_eq!(comp.colors.background, night_palette.bg_editor);
            assert_eq!(comp.colors.sidebar, night_palette.bg_surface);
            assert_eq!(comp.colors.border, night_palette.border);
            assert_eq!(comp.colors.foreground, night_palette.text);
            assert_eq!(comp.colors.primary, night_palette.accent);
            assert_eq!(comp.colors.selection, night_palette.selection);
            assert_eq!(comp.font_family, SharedString::from("JetBrains Mono"));
            assert_eq!(
                gpui_kit::base::Theme::global(cx).tokens.colors.background,
                night_palette.bg_editor
            );

            let day = NaoiTheme::day();
            let day_palette = day.palette();
            day.apply(cx);

            assert_eq!(NaoiTheme::active(cx), day);
            let comp = gpui_kit::component::Theme::global(cx);
            assert_eq!(comp.mode, gpui_kit::component::ThemeMode::Light);
            assert_eq!(comp.colors.background, day_palette.bg_editor);
            assert_eq!(comp.colors.sidebar, day_palette.bg_surface);
            assert_eq!(comp.colors.border, day_palette.border);
            assert_eq!(comp.colors.foreground, day_palette.text);
            assert_eq!(comp.colors.primary, day_palette.accent);
            assert_eq!(comp.colors.selection, day_palette.selection);
            assert_eq!(
                gpui_kit::base::Theme::global(cx).tokens.colors.background,
                day_palette.bg_editor
            );
        });
    }
}
