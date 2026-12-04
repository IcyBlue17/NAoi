use std::collections::HashMap;
use std::fmt::Write as _;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, LinkType, Parser, Tag, TagEnd,
};

use crate::frontmatter::{extract_meta_from_doc, split_front_matter};
use crate::parser::naoi_cmark_options;

#[derive(Clone, Copy)]
struct ExportPalette {
    bg_editor: &'static str,
    bg_surface: &'static str,
    border: &'static str,
    text: &'static str,
    text_muted: &'static str,
    accent: &'static str,
    alert_note: &'static str,
    alert_tip: &'static str,
    alert_important: &'static str,
    alert_warning: &'static str,
    alert_caution: &'static str,
}

const DAY_PALETTE: ExportPalette = ExportPalette {
    bg_editor: "#FAF6EF",
    bg_surface: "#F2ECE1",
    border: "#E3DACB",
    text: "#3B3530",
    text_muted: "#9A8F84",
    accent: "#C8743C",
    alert_note: "#5E8C8A",
    alert_tip: "#6E8F6B",
    alert_important: "#C8743C",
    alert_warning: "#C98A3B",
    alert_caution: "#B8584A",
};

const NIGHT_PALETTE: ExportPalette = ExportPalette {
    bg_editor: "#2A2420",
    bg_surface: "#221D1A",
    border: "#3A322D",
    text: "#E8DFD3",
    text_muted: "#8C8077",
    accent: "#E0A06A",
    alert_note: "#7FA8A5",
    alert_tip: "#88AA84",
    alert_important: "#E0A06A",
    alert_warning: "#DFA659",
    alert_caution: "#D67668",
};

fn palette_for_mode(mode: &str) -> ExportPalette {
    if mode.eq_ignore_ascii_case("night") {
        NIGHT_PALETTE
    } else {
        DAY_PALETTE
    }
}

/// Exports a Markdown document (stripping Front Matter) into a complete standalone HTML5
/// document styled with the NAoi warm Day or Night palette.
pub fn export_html(doc: &str, palette_mode: &str) -> String {
    let palette = palette_for_mode(palette_mode);
    let meta = extract_meta_from_doc(doc);
    let title = meta.title.as_deref().unwrap_or("NAoi Document");
    let body_start = split_front_matter(doc).map_or(0, |fm| fm.body_start);
    let body = &doc[body_start..];

    let mut body_html = String::new();
    render_html_events(Parser::new_ext(body, naoi_cmark_options()), false, &palette, &mut body_html);

    let mut escaped_title = String::new();
    push_escaped_html(&mut escaped_title, title);

    let css = build_standalone_css(&palette);
    format!(
        "<!DOCTYPE html>\n<html lang=\"zh-CN\">\n<head>\n<meta charset=\"utf-8\" />\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1.0\" />\n<title>{escaped_title}</title>\n<style>\n{css}\n</style>\n</head>\n<body>\n<article class=\"naoi-article\">\n{body_html}</article>\n</body>\n</html>\n"
    )
}

/// Exports a Markdown document (stripping Front Matter) as an inline-styled HTML fragment
/// suitable for pasting into rich-text editors such as WeChat Official Accounts and Zhihu.
pub fn export_rich_html(doc: &str) -> String {
    let body_start = split_front_matter(doc).map_or(0, |fm| fm.body_start);
    let body = &doc[body_start..];
    let palette = DAY_PALETTE;

    let mut inner_html = String::new();
    render_html_events(
        Parser::new_ext(body, naoi_cmark_options()),
        true,
        &palette,
        &mut inner_html,
    );

    format!(
        "<section style=\"font-family: 'Source Han Serif SC', 'Noto Serif CJK SC', Georgia, -apple-system, BlinkMacSystemFont, sans-serif; font-size: 16px; line-height: 1.8; color: {}; background-color: {}; padding: 16px;\">\n{inner_html}</section>",
        palette.text, palette.bg_editor
    )
}

fn build_standalone_css(p: &ExportPalette) -> String {
    format!(
        r#"body {{
  margin: 0;
  padding: 40px 24px;
  background-color: {bg_editor};
  color: {text};
  font-family: "Source Han Serif SC", "Noto Serif CJK SC", Georgia, "PingFang SC", serif;
  font-size: 17px;
  line-height: 1.8;
}}
.naoi-article {{
  max-width: 680px;
  margin: 0 auto;
}}
h1, h2, h3, h4, h5, h6 {{
  color: {text};
  line-height: 1.35;
  margin-top: 1.6em;
  margin-bottom: 0.6em;
  font-weight: 600;
}}
h1 {{ font-size: 1.9em; }}
h2 {{ font-size: 1.5em; }}
h3 {{ font-size: 1.25em; }}
p {{
  margin: 0 0 1em 0;
}}
a {{
  color: {accent};
  text-decoration: underline;
  text-underline-offset: 3px;
}}
code {{
  font-family: "JetBrains Mono", ui-monospace, SFMono-Regular, Menlo, monospace;
  font-size: 0.88em;
  background-color: {bg_surface};
  padding: 0.15em 0.35em;
  border-radius: 3px;
}}
pre {{
  background-color: {bg_surface};
  border: 1px solid {border};
  border-radius: 4px;
  padding: 14px 16px;
  overflow-x: auto;
  line-height: 1.55;
}}
pre code {{
  background-color: transparent;
  padding: 0;
  border-radius: 0;
}}
blockquote {{
  margin: 1.2em 0;
  padding: 0.6em 1em;
  border-left: 3px solid {border};
  background-color: {bg_surface};
  color: {text};
}}
blockquote.markdown-alert {{
  padding: 0.7em 1em;
}}
blockquote .markdown-alert-title {{
  margin: 0 0 0.35em 0;
  font-weight: 600;
  font-size: 0.92em;
}}
blockquote.markdown-alert-note {{ border-left-color: {alert_note}; }}
blockquote.markdown-alert-note .markdown-alert-title {{ color: {alert_note}; }}
blockquote.markdown-alert-tip {{ border-left-color: {alert_tip}; }}
blockquote.markdown-alert-tip .markdown-alert-title {{ color: {alert_tip}; }}
blockquote.markdown-alert-important {{ border-left-color: {alert_important}; }}
blockquote.markdown-alert-important .markdown-alert-title {{ color: {alert_important}; }}
blockquote.markdown-alert-warning {{ border-left-color: {alert_warning}; }}
blockquote.markdown-alert-warning .markdown-alert-title {{ color: {alert_warning}; }}
blockquote.markdown-alert-caution {{ border-left-color: {alert_caution}; }}
blockquote.markdown-alert-caution .markdown-alert-title {{ color: {alert_caution}; }}
table {{
  width: 100%;
  border-collapse: collapse;
  margin: 1.2em 0;
  font-size: 0.95em;
}}
th, td {{
  border: 1px solid {border};
  padding: 8px 12px;
}}
th {{
  background-color: {bg_surface};
  font-weight: 600;
}}
hr {{
  border: none;
  border-top: 1px solid {border};
  margin: 1.8em 0;
}}
img {{
  max-width: 100%;
  height: auto;
  border-radius: 4px;
}}
ul, ol {{
  padding-left: 1.5em;
  margin: 0 0 1em 0;
}}
.footnote-definition {{
  font-size: 0.9em;
  color: {text_muted};
  border-top: 1px solid {border};
  padding-top: 0.6em;
  margin-top: 1.2em;
}}
.math {{
  font-family: "JetBrains Mono", ui-monospace, monospace;
}}
.math-display {{
  display: block;
  text-align: center;
  margin: 1em 0;
}}"#,
        bg_editor = p.bg_editor,
        bg_surface = p.bg_surface,
        border = p.border,
        text = p.text,
        text_muted = p.text_muted,
        accent = p.accent,
        alert_note = p.alert_note,
        alert_tip = p.alert_tip,
        alert_important = p.alert_important,
        alert_warning = p.alert_warning,
        alert_caution = p.alert_caution,
    )
}

enum TableSection {
    Head,
    Body,
}

struct HtmlRenderer<'out, I> {
    iter: I,
    inline_styles: bool,
    palette: ExportPalette,
    out: &'out mut String,
    in_non_writing_block: bool,
    table_section: TableSection,
    table_alignments: Vec<Alignment>,
    table_cell_idx: usize,
    footnote_numbers: HashMap<String, usize>,
}

fn render_html_events<'a, I>(
    iter: I,
    inline_styles: bool,
    palette: &ExportPalette,
    out: &mut String,
) where
    I: Iterator<Item = Event<'a>>,
{
    let mut renderer = HtmlRenderer {
        iter,
        inline_styles,
        palette: *palette,
        out,
        in_non_writing_block: false,
        table_section: TableSection::Head,
        table_alignments: Vec::new(),
        table_cell_idx: 0,
        footnote_numbers: HashMap::new(),
    };
    renderer.run();
}

impl<'a, 'out, I> HtmlRenderer<'out, I>
where
    I: Iterator<Item = Event<'a>>,
{
    fn run(&mut self) {
        while let Some(event) = self.iter.next() {
            match event {
                Event::Start(tag) => self.start_tag(tag),
                Event::End(tag_end) => self.end_tag(tag_end),
                Event::Text(text) => {
                    if !self.in_non_writing_block {
                        push_escaped_html(self.out, &text);
                    }
                }
                Event::Code(code) => {
                    if self.inline_styles {
                        let _ = write!(
                            self.out,
                            "<code style=\"font-family: 'JetBrains Mono', Menlo, monospace; font-size: 0.88em; background-color: {}; color: {}; padding: 2px 5px; border-radius: 3px;\">",
                            self.palette.bg_surface, self.palette.text
                        );
                    } else {
                        self.out.push_str("<code>");
                    }
                    push_escaped_html(self.out, &code);
                    self.out.push_str("</code>");
                }
                Event::InlineMath(tex) => {
                    if self.inline_styles {
                        let _ = write!(
                            self.out,
                            "<span style=\"font-family: 'JetBrains Mono', Menlo, monospace; color: {};\">",
                            self.palette.text
                        );
                    } else {
                        self.out.push_str("<span class=\"math math-inline\">");
                    }
                    push_escaped_html(self.out, &tex);
                    self.out.push_str("</span>");
                }
                Event::DisplayMath(tex) => {
                    if self.inline_styles {
                        let _ = write!(
                            self.out,
                            "<div style=\"font-family: 'JetBrains Mono', Menlo, monospace; text-align: center; margin: 1em 0; color: {};\">",
                            self.palette.text
                        );
                        push_escaped_html(self.out, &tex);
                        self.out.push_str("</div>");
                    } else {
                        self.out.push_str("<span class=\"math math-display\">");
                        push_escaped_html(self.out, &tex);
                        self.out.push_str("</span>");
                    }
                }
                Event::Html(html) | Event::InlineHtml(html) => {
                    self.out.push_str(&html);
                }
                Event::SoftBreak => {
                    self.out.push('\n');
                }
                Event::HardBreak => {
                    self.out.push_str("<br />\n");
                }
                Event::Rule => {
                    if self.inline_styles {
                        let _ = writeln!(
                            self.out,
                            "<hr style=\"border: none; border-top: 1px solid {}; margin: 1.6em 0;\" />",
                            self.palette.border
                        );
                    } else {
                        self.out.push_str("<hr />\n");
                    }
                }
                Event::FootnoteReference(label) => {
                    let num = self.footnote_number(&label);
                    if self.inline_styles {
                        let _ = write!(
                            self.out,
                            "<sup style=\"color: {}; font-size: 0.78em;\">[{}]</sup>",
                            self.palette.accent, num
                        );
                    } else {
                        self.out.push_str("<sup class=\"footnote-reference\"><a href=\"#");
                        push_escaped_attr(self.out, &label);
                        let _ = write!(self.out, "\">{num}</a></sup>");
                    }
                }
                Event::TaskListMarker(checked) => {
                    if checked {
                        self.out
                            .push_str("<input disabled=\"\" type=\"checkbox\" checked=\"\" /> ");
                    } else {
                        self.out
                            .push_str("<input disabled=\"\" type=\"checkbox\" /> ");
                    }
                }
            }
        }
    }

    fn footnote_number(&mut self, label: &str) -> usize {
        if let Some(&n) = self.footnote_numbers.get(label) {
            n
        } else {
            let next = self.footnote_numbers.len() + 1;
            self.footnote_numbers.insert(label.to_string(), next);
            next
        }
    }

    fn alert_style(&self, kind: BlockQuoteKind) -> (&'static str, &'static str, &'static str) {
        match kind {
            BlockQuoteKind::Note => ("markdown-alert-note", "Note", self.palette.alert_note),
            BlockQuoteKind::Tip => ("markdown-alert-tip", "Tip", self.palette.alert_tip),
            BlockQuoteKind::Important => (
                "markdown-alert-important",
                "Important",
                self.palette.alert_important,
            ),
            BlockQuoteKind::Warning => (
                "markdown-alert-warning",
                "Warning",
                self.palette.alert_warning,
            ),
            BlockQuoteKind::Caution => (
                "markdown-alert-caution",
                "Caution",
                self.palette.alert_caution,
            ),
        }
    }

    fn start_tag(&mut self, tag: Tag<'a>) {
        match tag {
            Tag::MetadataBlock(_) => {
                self.in_non_writing_block = true;
            }
            Tag::HtmlBlock => {}
            Tag::Paragraph => {
                if self.inline_styles {
                    self.out
                        .push_str("<p style=\"margin: 0 0 1em 0; line-height: 1.8;\">");
                } else {
                    self.out.push_str("<p>");
                }
            }
            Tag::Heading {
                level,
                id,
                classes,
                attrs,
            } => {
                if self.inline_styles {
                    let size = match level {
                        pulldown_cmark::HeadingLevel::H1 => "1.75em",
                        pulldown_cmark::HeadingLevel::H2 => "1.45em",
                        pulldown_cmark::HeadingLevel::H3 => "1.22em",
                        pulldown_cmark::HeadingLevel::H4 => "1.08em",
                        _ => "1em",
                    };
                    let _ = write!(
                        self.out,
                        "<{level} style=\"color: {}; font-size: {size}; font-weight: 600; line-height: 1.35; margin: 1.4em 0 0.6em 0;\">",
                        self.palette.text
                    );
                } else {
                    let _ = write!(self.out, "<{level}");
                    if let Some(id) = id {
                        self.out.push_str(" id=\"");
                        push_escaped_attr(self.out, &id);
                        self.out.push('"');
                    }
                    if !classes.is_empty() {
                        self.out.push_str(" class=\"");
                        for (idx, cls) in classes.iter().enumerate() {
                            if idx > 0 {
                                self.out.push(' ');
                            }
                            push_escaped_attr(self.out, cls);
                        }
                        self.out.push('"');
                    }
                    for (k, v) in attrs {
                        self.out.push(' ');
                        push_escaped_attr(self.out, &k);
                        self.out.push_str("=\"");
                        if let Some(val) = v {
                            push_escaped_attr(self.out, &val);
                        }
                        self.out.push('"');
                    }
                    self.out.push('>');
                }
            }
            Tag::BlockQuote(None) => {
                if self.inline_styles {
                    let _ = writeln!(
                        self.out,
                        "<blockquote style=\"margin: 1em 0; padding: 0.6em 1em; border-left: 3px solid {}; background-color: {}; color: {};\">",
                        self.palette.border, self.palette.bg_surface, self.palette.text
                    );
                } else {
                    self.out.push_str("<blockquote>\n");
                }
            }
            Tag::BlockQuote(Some(kind)) => {
                let (cls, label, color) = self.alert_style(kind);
                if self.inline_styles {
                    let _ = writeln!(
                        self.out,
                        "<blockquote style=\"margin: 1em 0; padding: 0.7em 1em; border-left: 3px solid {color}; background-color: {}; color: {};\">",
                        self.palette.bg_surface, self.palette.text
                    );
                    let _ = writeln!(
                        self.out,
                        "<p style=\"margin: 0 0 0.35em 0; font-weight: 600; color: {color};\">{label}</p>"
                    );
                } else {
                    let _ = writeln!(
                        self.out,
                        "<blockquote class=\"markdown-alert {cls}\">\n<p class=\"markdown-alert-title\">{label}</p>"
                    );
                }
            }
            Tag::CodeBlock(kind) => {
                if self.inline_styles {
                    let _ = write!(
                        self.out,
                        "<pre style=\"background-color: {}; border: 1px solid {}; border-radius: 4px; padding: 12px 14px; overflow-x: auto; font-family: 'JetBrains Mono', Menlo, monospace; font-size: 0.88em; line-height: 1.55; margin: 1em 0;\"><code style=\"background-color: transparent; padding: 0;\">",
                        self.palette.bg_surface, self.palette.border
                    );
                } else {
                    match kind {
                        CodeBlockKind::Fenced(info) => {
                            let lang = info.split_whitespace().next().unwrap_or("");
                            if lang.is_empty() {
                                self.out.push_str("<pre><code>");
                            } else {
                                self.out.push_str("<pre><code class=\"language-");
                                push_escaped_attr(self.out, lang);
                                self.out.push_str("\">");
                            }
                        }
                        CodeBlockKind::Indented => self.out.push_str("<pre><code>"),
                    }
                }
            }
            Tag::Table(alignments) => {
                self.table_alignments = alignments;
                if self.inline_styles {
                    let _ = writeln!(
                        self.out,
                        "<table style=\"width: 100%; border-collapse: collapse; margin: 1em 0; font-size: 0.95em;\">"
                    );
                } else {
                    self.out.push_str("<table>\n");
                }
            }
            Tag::TableHead => {
                self.table_section = TableSection::Head;
                self.table_cell_idx = 0;
                self.out.push_str("<thead><tr>");
            }
            Tag::TableRow => {
                self.table_cell_idx = 0;
                self.out.push_str("<tr>");
            }
            Tag::TableCell => {
                let tag_name = match self.table_section {
                    TableSection::Head => "th",
                    TableSection::Body => "td",
                };
                let align_css = match self.table_alignments.get(self.table_cell_idx) {
                    Some(Alignment::Left) => "text-align: left;",
                    Some(Alignment::Center) => "text-align: center;",
                    Some(Alignment::Right) => "text-align: right;",
                    _ => "",
                };
                if self.inline_styles {
                    let bg = if matches!(self.table_section, TableSection::Head) {
                        format!(" background-color: {}; font-weight: 600;", self.palette.bg_surface)
                    } else {
                        String::new()
                    };
                    let _ = write!(
                        self.out,
                        "<{tag_name} style=\"border: 1px solid {}; padding: 8px 12px;{bg} {align_css}\">",
                        self.palette.border
                    );
                } else if align_css.is_empty() {
                    let _ = write!(self.out, "<{tag_name}>");
                } else {
                    let _ = write!(self.out, "<{tag_name} style=\"{align_css}\">");
                }
            }
            Tag::List(Some(1)) => {
                if self.inline_styles {
                    self.out
                        .push_str("<ol style=\"padding-left: 1.5em; margin: 0 0 1em 0;\">\n");
                } else {
                    self.out.push_str("<ol>\n");
                }
            }
            Tag::List(Some(start)) => {
                if self.inline_styles {
                    let _ = writeln!(
                        self.out,
                        "<ol start=\"{start}\" style=\"padding-left: 1.5em; margin: 0 0 1em 0;\">"
                    );
                } else {
                    let _ = writeln!(self.out, "<ol start=\"{start}\">");
                }
            }
            Tag::List(None) => {
                if self.inline_styles {
                    self.out
                        .push_str("<ul style=\"padding-left: 1.5em; margin: 0 0 1em 0;\">\n");
                } else {
                    self.out.push_str("<ul>\n");
                }
            }
            Tag::Item => {
                if self.inline_styles {
                    self.out.push_str("<li style=\"margin: 0.25em 0;\">");
                } else {
                    self.out.push_str("<li>");
                }
            }
            Tag::Emphasis => self.out.push_str("<em>"),
            Tag::Strong => self.out.push_str("<strong>"),
            Tag::Strikethrough => self.out.push_str("<del>"),
            Tag::Superscript => self.out.push_str("<sup>"),
            Tag::Subscript => self.out.push_str("<sub>"),
            Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            } => {
                self.out.push_str("<a href=\"");
                if link_type == LinkType::Email {
                    self.out.push_str("mailto:");
                }
                push_escaped_attr(self.out, &dest_url);
                if !title.is_empty() {
                    self.out.push_str("\" title=\"");
                    push_escaped_attr(self.out, &title);
                }
                if self.inline_styles {
                    let _ = write!(
                        self.out,
                        "\" style=\"color: {}; text-decoration: underline;\">",
                        self.palette.accent
                    );
                } else {
                    self.out.push_str("\">");
                }
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                let alt = self.consume_raw_text();
                self.out.push_str("<img src=\"");
                push_escaped_attr(self.out, &dest_url);
                self.out.push_str("\" alt=\"");
                push_escaped_attr(self.out, &alt);
                if !title.is_empty() {
                    self.out.push_str("\" title=\"");
                    push_escaped_attr(self.out, &title);
                }
                if self.inline_styles {
                    self.out.push_str("\" style=\"max-width: 100%; height: auto; border-radius: 4px;\" />");
                } else {
                    self.out.push_str("\" />");
                }
            }
            Tag::FootnoteDefinition(label) => {
                let num = self.footnote_number(&label);
                if self.inline_styles {
                    let _ = write!(
                        self.out,
                        "<div style=\"font-size: 0.9em; color: {}; border-top: 1px solid {}; padding-top: 0.5em; margin-top: 1em;\"><sup style=\"color: {}; margin-right: 4px;\">{}</sup>",
                        self.palette.text_muted, self.palette.border, self.palette.accent, num
                    );
                } else {
                    self.out.push_str("<div class=\"footnote-definition\" id=\"");
                    push_escaped_attr(self.out, &label);
                    let _ = write!(
                        self.out,
                        "\"><sup class=\"footnote-definition-label\">{num}</sup>"
                    );
                }
            }
            Tag::DefinitionList | Tag::DefinitionListTitle | Tag::DefinitionListDefinition => {}
        }
    }

    fn end_tag(&mut self, tag_end: TagEnd) {
        match tag_end {
            TagEnd::MetadataBlock(_) => self.in_non_writing_block = false,
            TagEnd::HtmlBlock => {}
            TagEnd::Paragraph => self.out.push_str("</p>\n"),
            TagEnd::Heading(level) => {
                let _ = writeln!(self.out, "</{level}>");
            }
            TagEnd::BlockQuote(_) => self.out.push_str("</blockquote>\n"),
            TagEnd::CodeBlock => {
                self.out.push_str("</code></pre>\n");
            }
            TagEnd::Table => self.out.push_str("</tbody></table>\n"),
            TagEnd::TableHead => {
                self.out.push_str("</tr></thead><tbody>\n");
                self.table_section = TableSection::Body;
            }
            TagEnd::TableRow => self.out.push_str("</tr>\n"),
            TagEnd::TableCell => {
                match self.table_section {
                    TableSection::Head => self.out.push_str("</th>"),
                    TableSection::Body => self.out.push_str("</td>"),
                }
                self.table_cell_idx += 1;
            }
            TagEnd::List(true) => self.out.push_str("</ol>\n"),
            TagEnd::List(false) => self.out.push_str("</ul>\n"),
            TagEnd::Item => self.out.push_str("</li>\n"),
            TagEnd::Emphasis => self.out.push_str("</em>"),
            TagEnd::Strong => self.out.push_str("</strong>"),
            TagEnd::Strikethrough => self.out.push_str("</del>"),
            TagEnd::Superscript => self.out.push_str("</sup>"),
            TagEnd::Subscript => self.out.push_str("</sub>"),
            TagEnd::Link => self.out.push_str("</a>"),
            TagEnd::Image => {}
            TagEnd::FootnoteDefinition => self.out.push_str("</div>\n"),
            TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
    }

    fn consume_raw_text(&mut self) -> String {
        let mut buf = String::new();
        let mut depth = 0usize;
        for event in self.iter.by_ref() {
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                }
                Event::Text(t) | Event::Code(t) | Event::InlineHtml(t) => buf.push_str(&t),
                Event::InlineMath(t) => {
                    buf.push('$');
                    buf.push_str(&t);
                    buf.push('$');
                }
                Event::DisplayMath(t) => {
                    buf.push_str("$$");
                    buf.push_str(&t);
                    buf.push_str("$$");
                }
                Event::SoftBreak | Event::HardBreak | Event::Rule => buf.push(' '),
                Event::FootnoteReference(l) => {
                    let _ = write!(buf, "[{l}]");
                }
                Event::TaskListMarker(checked) => {
                    buf.push_str(if checked { "[x]" } else { "[ ]" });
                }
                Event::Html(_) => {}
            }
        }
        buf
    }
}

fn push_escaped_html(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
}

fn push_escaped_attr(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
}
