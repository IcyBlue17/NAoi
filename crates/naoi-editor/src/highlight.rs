use gpui_kit::{Hsla, rgba};
use std::ops::Range;
use std::sync::OnceLock;
use syntect::easy::HighlightLines;
use syntect::highlighting::{Theme, ThemeSet};
use syntect::parsing::SyntaxSet;

struct HighlightEngine {
    syntax_set: SyntaxSet,
    theme_set: ThemeSet,
}

static ENGINE: OnceLock<HighlightEngine> = OnceLock::new();

fn engine() -> &'static HighlightEngine {
    ENGINE.get_or_init(|| HighlightEngine {
        syntax_set: SyntaxSet::load_defaults_newlines(),
        theme_set: ThemeSet::load_defaults(),
    })
}

fn pick_theme(theme_set: &ThemeSet, is_dark: bool) -> Option<&Theme> {
    if is_dark {
        theme_set
            .themes
            .get("base16-mocha.dark")
            .or_else(|| theme_set.themes.get("base16-ocean.dark"))
            .or_else(|| theme_set.themes.values().next())
    } else {
        theme_set
            .themes
            .get("Solarized (light)")
            .or_else(|| theme_set.themes.get("InspiredGitHub"))
            .or_else(|| theme_set.themes.get("base16-ocean.light"))
            .or_else(|| theme_set.themes.values().next())
    }
}

/// Highlights lines of a fenced code block into per-line byte color spans.
pub(crate) fn highlight_code_lines(
    lang: Option<&str>,
    lines: &[&str],
    is_dark: bool,
    fallback_color: Hsla,
) -> Vec<Vec<(Range<usize>, Hsla)>> {
    let eng = engine();
    let syntax = lang
        .and_then(|info| info.split_whitespace().next())
        .filter(|token| !token.is_empty())
        .and_then(|token| eng.syntax_set.find_syntax_by_token(token))
        .unwrap_or_else(|| eng.syntax_set.find_syntax_plain_text());

    let Some(theme) = pick_theme(&eng.theme_set, is_dark) else {
        return lines
            .iter()
            .map(|l| {
                if l.is_empty() {
                    Vec::new()
                } else {
                    vec![(0..l.len(), fallback_color)]
                }
            })
            .collect();
    };

    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut out = Vec::with_capacity(lines.len());

    for &line in lines {
        if line.is_empty() {
            let _ = highlighter.highlight_line("\n", &eng.syntax_set);
            out.push(Vec::new());
            continue;
        }
        let mut with_nl = String::with_capacity(line.len() + 1);
        with_nl.push_str(line);
        with_nl.push('\n');

        match highlighter.highlight_line(&with_nl, &eng.syntax_set) {
            Ok(regions) => {
                let mut spans = Vec::new();
                let mut offset = 0usize;
                for (style, text) in regions {
                    let next = (offset + text.len()).min(line.len());
                    if next > offset {
                        let fg = style.foreground;
                        let packed = ((fg.r as u32) << 24)
                            | ((fg.g as u32) << 16)
                            | ((fg.b as u32) << 8)
                            | (fg.a as u32);
                        let color: Hsla = rgba(packed).into();
                        spans.push((offset..next, color));
                    }
                    offset = next;
                    if offset >= line.len() {
                        break;
                    }
                }
                if offset < line.len() {
                    spans.push((offset..line.len(), fallback_color));
                }
                out.push(spans);
            }
            Err(_) => {
                out.push(vec![(0..line.len(), fallback_color)]);
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;

    #[test]
    fn syntect_highlights_rust_keywords_with_distinct_colors() {
        let fallback: Hsla = rgb(0x3B3530).into();
        let lines = vec!["fn main() {", "    let x = 42;", "}"];
        let highlighted = highlight_code_lines(Some("rust"), &lines, false, fallback);
        assert_eq!(highlighted.len(), 3);
        let first_line = &highlighted[0];
        assert!(first_line.len() >= 2);
        let covered: usize = first_line.iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, lines[0].len());
        let unique_colors: std::collections::HashSet<u32> = first_line
            .iter()
            .map(|(_, c)| {
                let r: gpui_kit::Rgba = (*c).into();
                ((r.r * 255.0) as u32) << 16
                    | ((r.g * 255.0) as u32) << 8
                    | ((r.b * 255.0) as u32)
            })
            .collect();
        assert!(unique_colors.len() >= 2);
    }

    #[test]
    fn syntect_falls_back_gracefully_for_unknown_language() {
        let fallback: Hsla = rgb(0xE8DFD3).into();
        let lines = vec!["plain text line"];
        let highlighted = highlight_code_lines(Some("nonexistent_lang_xyz"), &lines, true, fallback);
        assert_eq!(highlighted.len(), 1);
        let covered: usize = highlighted[0].iter().map(|(r, _)| r.len()).sum();
        assert_eq!(covered, lines[0].len());
    }
}
