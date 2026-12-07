// Text put on the clipboard for an uploaded image.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LinkFormat {
    #[default]
    Markdown,
    Url,
    Html,
}

impl LinkFormat {
    pub const ALL: [LinkFormat; 3] = [Self::Markdown, Self::Url, Self::Html];

    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Url => "URL",
            Self::Html => "HTML",
        }
    }
}

/// Formats one link. `alt` is used for Markdown and HTML.
pub fn format_link(format: LinkFormat, url: &str, alt: &str) -> String {
    match format {
        LinkFormat::Markdown => {
            let alt = alt.replace('\\', "").replace(['[', ']'], "");
            let url = url.replace(' ', "%20").replace(')', "%29");
            format!("![{alt}]({url})")
        }
        LinkFormat::Url => url.to_string(),
        LinkFormat::Html => format!(
            "<img src=\"{}\" alt=\"{}\">",
            escape_html_attr(url),
            escape_html_attr(alt)
        ),
    }
}

/// Formats several links, one per line.
pub fn format_links<'a>(
    format: LinkFormat,
    items: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> String {
    items
        .into_iter()
        .map(|(url, alt)| format_link(format, url, alt))
        .collect::<Vec<_>>()
        .join("\n")
}

fn escape_html_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Alt text for a file name: the name without extension, as typed.
pub fn alt_from_name(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem.to_string(),
        _ => file.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown() {
        assert_eq!(
            format_link(LinkFormat::Markdown, "https://cdn.x/a.webp", "封面"),
            "![封面](https://cdn.x/a.webp)"
        );
        assert_eq!(
            format_link(LinkFormat::Markdown, "https://cdn.x/a (1).png", "a [b]"),
            "![a b](https://cdn.x/a%20(1%29.png)"
        );
    }

    #[test]
    fn url_and_html() {
        assert_eq!(
            format_link(LinkFormat::Url, "https://x/a.png", "a"),
            "https://x/a.png"
        );
        assert_eq!(
            format_link(LinkFormat::Html, "https://x/a.png?b=1&c=2", "say \"hi\""),
            "<img src=\"https://x/a.png?b=1&amp;c=2\" alt=\"say &quot;hi&quot;\">"
        );
    }

    #[test]
    fn several_links_one_per_line() {
        let text = format_links(LinkFormat::Url, [("u1", "a"), ("u2", "b")]);
        assert_eq!(text, "u1\nu2");
    }

    #[test]
    fn alt_text() {
        assert_eq!(alt_from_name("Screen Shot.png"), "Screen Shot");
        assert_eq!(
            alt_from_name("2026/03/cover-1a2b3c4d.webp"),
            "cover-1a2b3c4d"
        );
        assert_eq!(alt_from_name(".hidden"), ".hidden");
        assert_eq!(alt_from_name(""), "");
    }
}
