use std::collections::BTreeMap;
use std::ops::Range;

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag,
    TagEnd,
};
use serde::{Deserialize, Serialize};

use crate::frontmatter::split_front_matter;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlertKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl From<BlockQuoteKind> for AlertKind {
    fn from(kind: BlockQuoteKind) -> Self {
        match kind {
            BlockQuoteKind::Note => Self::Note,
            BlockQuoteKind::Tip => Self::Tip,
            BlockQuoteKind::Important => Self::Important,
            BlockQuoteKind::Warning => Self::Warning,
            BlockQuoteKind::Caution => Self::Caution,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TableAlignment {
    None,
    Left,
    Center,
    Right,
}

impl From<Alignment> for TableAlignment {
    fn from(value: Alignment) -> Self {
        match value {
            Alignment::None => Self::None,
            Alignment::Left => Self::Left,
            Alignment::Center => Self::Center,
            Alignment::Right => Self::Right,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableCellSpan {
    pub range: Range<usize>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableRowSpan {
    pub range: Range<usize>,
    pub is_header: bool,
    pub cells: Vec<TableCellSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Block {
    Heading {
        level: u8,
        range: Range<usize>,
        marker_range: Range<usize>,
        text_range: Range<usize>,
    },
    Paragraph {
        range: Range<usize>,
    },
    BlockQuote {
        range: Range<usize>,
        alert: Option<AlertKind>,
        marker_ranges: Vec<Range<usize>>,
    },
    CodeBlock {
        range: Range<usize>,
        lang: Option<String>,
        code_range: Range<usize>,
        fence_ranges: Vec<Range<usize>>,
    },
    Table {
        range: Range<usize>,
        alignments: Vec<TableAlignment>,
        rows: Vec<TableRowSpan>,
    },
    ListItem {
        range: Range<usize>,
        ordered: bool,
        task_checkbox: Option<(Range<usize>, bool)>,
    },
    ThematicBreak {
        range: Range<usize>,
    },
    MathBlock {
        range: Range<usize>,
        content_range: Range<usize>,
    },
    FootnoteDef {
        range: Range<usize>,
        label: String,
    },
}

impl Block {
    pub fn range(&self) -> &Range<usize> {
        match self {
            Self::Heading { range, .. }
            | Self::Paragraph { range }
            | Self::BlockQuote { range, .. }
            | Self::CodeBlock { range, .. }
            | Self::Table { range, .. }
            | Self::ListItem { range, .. }
            | Self::ThematicBreak { range }
            | Self::MathBlock { range, .. }
            | Self::FootnoteDef { range, .. } => range,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Inline {
    Bold {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
    Italic {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
    Strikethrough {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
    InlineCode {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
    Link {
        full_range: Range<usize>,
        text_range: Range<usize>,
        url: String,
        title: String,
        marker_ranges: Vec<Range<usize>>,
    },
    Image {
        full_range: Range<usize>,
        alt: String,
        src: String,
        title: String,
        marker_ranges: Vec<Range<usize>>,
    },
    InlineMath {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
    FootnoteRef {
        full_range: Range<usize>,
        label: String,
    },
    Superscript {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
    Subscript {
        full_range: Range<usize>,
        content_range: Range<usize>,
        marker_ranges: Vec<Range<usize>>,
    },
}

impl Inline {
    pub fn full_range(&self) -> &Range<usize> {
        match self {
            Self::Bold { full_range, .. }
            | Self::Italic { full_range, .. }
            | Self::Strikethrough { full_range, .. }
            | Self::InlineCode { full_range, .. }
            | Self::Link { full_range, .. }
            | Self::Image { full_range, .. }
            | Self::InlineMath { full_range, .. }
            | Self::FootnoteRef { full_range, .. }
            | Self::Superscript { full_range, .. }
            | Self::Subscript { full_range, .. } => full_range,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadingOutline {
    pub level: u8,
    pub title: String,
    pub byte_offset: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedDocument {
    pub body_start: usize,
    pub blocks: Vec<Block>,
    pub inlines: Vec<Inline>,
    pub headings: Vec<HeadingOutline>,
    pub footnotes: BTreeMap<String, String>,
}

/// Returns the pulldown-cmark option set configured for NAoi.
pub fn naoi_cmark_options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_GFM
        | Options::ENABLE_MATH
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
        | Options::ENABLE_PLUSES_DELIMITED_METADATA_BLOCKS
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT
        | Options::ENABLE_HEADING_ATTRIBUTES
}

struct OpenHeading {
    block_idx: usize,
    level: u8,
    byte_offset: usize,
    text: String,
}

struct OpenParagraph {
    block_idx: usize,
    range: Range<usize>,
    has_non_math_content: bool,
    display_math_ranges: Vec<(Range<usize>, Range<usize>)>,
}

struct OpenList {
    ordered: bool,
}

struct OpenListItem {
    block_idx: usize,
    range: Range<usize>,
    ordered: bool,
    task_checkbox: Option<(Range<usize>, bool)>,
}

struct OpenTable {
    block_idx: usize,
    range: Range<usize>,
    alignments: Vec<TableAlignment>,
    rows: Vec<TableRowSpan>,
}

struct OpenTableRow {
    range: Range<usize>,
    is_header: bool,
    cells: Vec<TableCellSpan>,
}

struct OpenTableCell {
    range: Range<usize>,
    text: String,
}

struct OpenFootnote {
    label: String,
    text: String,
}

enum OpenInline {
    Bold {
        inline_idx: usize,
        range: Range<usize>,
    },
    Italic {
        inline_idx: usize,
        range: Range<usize>,
    },
    Strikethrough {
        inline_idx: usize,
        range: Range<usize>,
    },
    Superscript {
        inline_idx: usize,
        range: Range<usize>,
    },
    Subscript {
        inline_idx: usize,
        range: Range<usize>,
    },
    Link {
        inline_idx: usize,
        range: Range<usize>,
        link_type: LinkType,
        url: String,
        title: String,
    },
    Image {
        inline_idx: usize,
        range: Range<usize>,
        src: String,
        title: String,
        alt: String,
    },
}

/// Parses a full Markdown document (preserving Front Matter offset) into structured
/// blocks, inlines, heading outlines, and footnote previews using absolute byte offsets.
pub fn parse_document(doc: &str) -> ParsedDocument {
    let body_start = split_front_matter(doc).map_or(0, |fm| fm.body_start);
    parse_body_with_offset(doc, body_start)
}

/// Parses a Markdown body starting at `body_start` inside `full_doc`, producing absolute
/// byte offsets into `full_doc`.
pub fn parse_body_with_offset(full_doc: &str, body_start: usize) -> ParsedDocument {
    let body = &full_doc[body_start..];
    let mut parsed = ParsedDocument {
        body_start,
        ..Default::default()
    };

    let mut heading_stack: Vec<OpenHeading> = Vec::new();
    let mut para_stack: Vec<OpenParagraph> = Vec::new();
    let mut list_stack: Vec<OpenList> = Vec::new();
    let mut list_item_stack: Vec<OpenListItem> = Vec::new();
    let mut table_stack: Vec<OpenTable> = Vec::new();
    let mut table_row_stack: Vec<OpenTableRow> = Vec::new();
    let mut table_cell_stack: Vec<OpenTableCell> = Vec::new();
    let mut footnote_stack: Vec<OpenFootnote> = Vec::new();
    let mut inline_stack: Vec<OpenInline> = Vec::new();
    let mut in_code_block = false;
    let mut in_metadata_block = false;

    for (event, rel_range) in Parser::new_ext(body, naoi_cmark_options()).into_offset_iter() {
        let abs_range = (rel_range.start + body_start)..(rel_range.end + body_start);

        if in_metadata_block {
            if matches!(event, Event::End(TagEnd::MetadataBlock(_))) {
                in_metadata_block = false;
            }
            continue;
        }

        match event {
            Event::Start(tag) => match tag {
                Tag::MetadataBlock(_) => {
                    in_metadata_block = true;
                }
                Tag::Heading { level, .. } => {
                    let level_num = heading_level_to_u8(level);
                    let (marker_range, text_range) =
                        compute_heading_ranges(full_doc, abs_range.clone());
                    let idx = parsed.blocks.len();
                    parsed.blocks.push(Block::Heading {
                        level: level_num,
                        range: abs_range.clone(),
                        marker_range,
                        text_range,
                    });
                    heading_stack.push(OpenHeading {
                        block_idx: idx,
                        level: level_num,
                        byte_offset: abs_range.start,
                        text: String::new(),
                    });
                }
                Tag::Paragraph => {
                    let idx = parsed.blocks.len();
                    parsed.blocks.push(Block::Paragraph {
                        range: abs_range.clone(),
                    });
                    para_stack.push(OpenParagraph {
                        block_idx: idx,
                        range: abs_range,
                        has_non_math_content: false,
                        display_math_ranges: Vec::new(),
                    });
                }
                Tag::BlockQuote(kind) => {
                    let alert = kind.map(AlertKind::from);
                    let marker_ranges = compute_blockquote_markers(full_doc, &abs_range, alert);
                    parsed.blocks.push(Block::BlockQuote {
                        range: abs_range,
                        alert,
                        marker_ranges,
                    });
                }
                Tag::CodeBlock(kind) => {
                    in_code_block = true;
                    let (lang, code_range, fence_ranges) =
                        compute_code_block_ranges(full_doc, &abs_range, &kind);
                    parsed.blocks.push(Block::CodeBlock {
                        range: abs_range,
                        lang,
                        code_range,
                        fence_ranges,
                    });
                }
                Tag::Table(alignments) => {
                    let idx = parsed.blocks.len();
                    let mapped = alignments.into_iter().map(TableAlignment::from).collect();
                    parsed.blocks.push(Block::Table {
                        range: abs_range.clone(),
                        alignments: Vec::new(),
                        rows: Vec::new(),
                    });
                    table_stack.push(OpenTable {
                        block_idx: idx,
                        range: abs_range,
                        alignments: mapped,
                        rows: Vec::new(),
                    });
                }
                Tag::TableHead => {
                    table_row_stack.push(OpenTableRow {
                        range: abs_range,
                        is_header: true,
                        cells: Vec::new(),
                    });
                }
                Tag::TableRow => {
                    table_row_stack.push(OpenTableRow {
                        range: abs_range,
                        is_header: false,
                        cells: Vec::new(),
                    });
                }
                Tag::TableCell => {
                    table_cell_stack.push(OpenTableCell {
                        range: abs_range,
                        text: String::new(),
                    });
                }
                Tag::List(start_num) => {
                    list_stack.push(OpenList {
                        ordered: start_num.is_some(),
                    });
                }
                Tag::Item => {
                    let ordered = list_stack.last().is_some_and(|l| l.ordered);
                    let idx = parsed.blocks.len();
                    parsed.blocks.push(Block::ListItem {
                        range: abs_range.clone(),
                        ordered,
                        task_checkbox: None,
                    });
                    list_item_stack.push(OpenListItem {
                        block_idx: idx,
                        range: abs_range,
                        ordered,
                        task_checkbox: None,
                    });
                }
                Tag::FootnoteDefinition(label) => {
                    let label_str = label.to_string();
                    parsed.blocks.push(Block::FootnoteDef {
                        range: abs_range,
                        label: label_str.clone(),
                    });
                    footnote_stack.push(OpenFootnote {
                        label: label_str,
                        text: String::new(),
                    });
                }
                Tag::Strong => {
                    let idx = parsed.inlines.len();
                    let (content_range, marker_ranges) =
                        compute_symmetric_marker_ranges(full_doc, &abs_range, 2);
                    parsed.inlines.push(Inline::Bold {
                        full_range: abs_range.clone(),
                        content_range,
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Bold {
                        inline_idx: idx,
                        range: abs_range,
                    });
                }
                Tag::Emphasis => {
                    let idx = parsed.inlines.len();
                    let (content_range, marker_ranges) =
                        compute_symmetric_marker_ranges(full_doc, &abs_range, 1);
                    parsed.inlines.push(Inline::Italic {
                        full_range: abs_range.clone(),
                        content_range,
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Italic {
                        inline_idx: idx,
                        range: abs_range,
                    });
                }
                Tag::Strikethrough => {
                    let idx = parsed.inlines.len();
                    let delim_len = detect_tilde_delim_len(&full_doc[abs_range.clone()]);
                    let (content_range, marker_ranges) =
                        compute_symmetric_marker_ranges(full_doc, &abs_range, delim_len);
                    parsed.inlines.push(Inline::Strikethrough {
                        full_range: abs_range.clone(),
                        content_range,
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Strikethrough {
                        inline_idx: idx,
                        range: abs_range,
                    });
                }
                Tag::Superscript => {
                    let idx = parsed.inlines.len();
                    let (content_range, marker_ranges) =
                        compute_symmetric_marker_ranges(full_doc, &abs_range, 1);
                    parsed.inlines.push(Inline::Superscript {
                        full_range: abs_range.clone(),
                        content_range,
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Superscript {
                        inline_idx: idx,
                        range: abs_range,
                    });
                }
                Tag::Subscript => {
                    let idx = parsed.inlines.len();
                    let (content_range, marker_ranges) =
                        compute_symmetric_marker_ranges(full_doc, &abs_range, 1);
                    parsed.inlines.push(Inline::Subscript {
                        full_range: abs_range.clone(),
                        content_range,
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Subscript {
                        inline_idx: idx,
                        range: abs_range,
                    });
                }
                Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    ..
                } => {
                    let idx = parsed.inlines.len();
                    let (text_range, marker_ranges) =
                        compute_link_ranges(full_doc, &abs_range, link_type);
                    let url = dest_url.to_string();
                    let title_str = title.to_string();
                    parsed.inlines.push(Inline::Link {
                        full_range: abs_range.clone(),
                        text_range,
                        url: url.clone(),
                        title: title_str.clone(),
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Link {
                        inline_idx: idx,
                        range: abs_range,
                        link_type,
                        url,
                        title: title_str,
                    });
                }
                Tag::Image {
                    dest_url, title, ..
                } => {
                    let idx = parsed.inlines.len();
                    let marker_ranges = compute_image_marker_ranges(full_doc, &abs_range);
                    let src = dest_url.to_string();
                    let title_str = title.to_string();
                    parsed.inlines.push(Inline::Image {
                        full_range: abs_range.clone(),
                        alt: String::new(),
                        src: src.clone(),
                        title: title_str.clone(),
                        marker_ranges,
                    });
                    inline_stack.push(OpenInline::Image {
                        inline_idx: idx,
                        range: abs_range,
                        src,
                        title: title_str,
                        alt: String::new(),
                    });
                }
                Tag::HtmlBlock
                | Tag::DefinitionList
                | Tag::DefinitionListTitle
                | Tag::DefinitionListDefinition => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    if let Some(open) = heading_stack.pop() {
                        let title = open.text.trim().to_string();
                        parsed.headings.push(HeadingOutline {
                            level: open.level,
                            title,
                            byte_offset: open.byte_offset,
                        });
                        let _ = open.block_idx;
                    }
                }
                TagEnd::Paragraph => {
                    if let Some(open) = para_stack.pop() {
                        if !open.has_non_math_content && open.display_math_ranges.len() == 1 {
                            let (math_range, content_range) = open.display_math_ranges[0].clone();
                            let _ = math_range;
                            parsed.blocks[open.block_idx] = Block::MathBlock {
                                range: open.range,
                                content_range,
                            };
                        } else {
                            for (math_range, content_range) in open.display_math_ranges {
                                parsed.blocks.push(Block::MathBlock {
                                    range: math_range,
                                    content_range,
                                });
                            }
                        }
                    }
                    if let Some(fn_def) = footnote_stack.last_mut()
                        && !fn_def.text.ends_with(char::is_whitespace)
                    {
                        fn_def.text.push(' ');
                    }
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                }
                TagEnd::TableCell => {
                    if let Some(cell) = table_cell_stack.pop()
                        && let Some(row) = table_row_stack.last_mut()
                    {
                        row.cells.push(TableCellSpan {
                            range: cell.range,
                            text: cell.text.trim().to_string(),
                        });
                    }
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    if let Some(row) = table_row_stack.pop()
                        && let Some(table) = table_stack.last_mut()
                    {
                        table.rows.push(TableRowSpan {
                            range: row.range,
                            is_header: row.is_header,
                            cells: row.cells,
                        });
                    }
                }
                TagEnd::Table => {
                    if let Some(table) = table_stack.pop() {
                        parsed.blocks[table.block_idx] = Block::Table {
                            range: table.range,
                            alignments: table.alignments,
                            rows: table.rows,
                        };
                    }
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::Item => {
                    if let Some(item) = list_item_stack.pop() {
                        parsed.blocks[item.block_idx] = Block::ListItem {
                            range: item.range,
                            ordered: item.ordered,
                            task_checkbox: item.task_checkbox,
                        };
                    }
                }
                TagEnd::FootnoteDefinition => {
                    if let Some(fn_def) = footnote_stack.pop() {
                        let preview = fn_def.text.split_whitespace().collect::<Vec<_>>().join(" ");
                        parsed.footnotes.insert(fn_def.label, preview);
                    }
                }
                TagEnd::Strong => {
                    if let Some(OpenInline::Bold { inline_idx, range }) = inline_stack.pop() {
                        let _ = (inline_idx, range);
                    }
                }
                TagEnd::Emphasis => {
                    if let Some(OpenInline::Italic { inline_idx, range }) = inline_stack.pop() {
                        let _ = (inline_idx, range);
                    }
                }
                TagEnd::Strikethrough => {
                    if let Some(OpenInline::Strikethrough { inline_idx, range }) =
                        inline_stack.pop()
                    {
                        let _ = (inline_idx, range);
                    }
                }
                TagEnd::Superscript => {
                    if let Some(OpenInline::Superscript { inline_idx, range }) = inline_stack.pop()
                    {
                        let _ = (inline_idx, range);
                    }
                }
                TagEnd::Subscript => {
                    if let Some(OpenInline::Subscript { inline_idx, range }) = inline_stack.pop()
                    {
                        let _ = (inline_idx, range);
                    }
                }
                TagEnd::Link => {
                    if let Some(OpenInline::Link {
                        inline_idx,
                        range,
                        link_type,
                        url,
                        title,
                    }) = inline_stack.pop()
                    {
                        let _ = (inline_idx, range, link_type, url, title);
                    }
                }
                TagEnd::Image => {
                    if let Some(OpenInline::Image {
                        inline_idx,
                        range,
                        src,
                        title,
                        alt,
                    }) = inline_stack.pop()
                        && let Some(Inline::Image {
                            alt: slot_alt,
                            src: slot_src,
                            title: slot_title,
                            ..
                        }) = parsed.inlines.get_mut(inline_idx)
                    {
                        let _ = range;
                        *slot_alt = alt;
                        *slot_src = src;
                        *slot_title = title;
                    }
                }
                TagEnd::BlockQuote(_)
                | TagEnd::HtmlBlock
                | TagEnd::MetadataBlock(_)
                | TagEnd::DefinitionList
                | TagEnd::DefinitionListTitle
                | TagEnd::DefinitionListDefinition => {}
            },
            Event::Text(text) => {
                if !in_code_block {
                    if let Some(p) = para_stack.last_mut()
                        && !text.trim().is_empty()
                    {
                        p.has_non_math_content = true;
                    }
                    if let Some(h) = heading_stack.last_mut() {
                        h.text.push_str(&text);
                    }
                    if let Some(cell) = table_cell_stack.last_mut() {
                        cell.text.push_str(&text);
                    }
                    if let Some(fn_def) = footnote_stack.last_mut() {
                        fn_def.text.push_str(&text);
                    }
                    for item in inline_stack.iter_mut().rev() {
                        if let OpenInline::Image { alt, .. } = item {
                            alt.push_str(&text);
                            break;
                        }
                    }
                }
            }
            Event::Code(code) => {
                if let Some(p) = para_stack.last_mut() {
                    p.has_non_math_content = true;
                }
                if let Some(h) = heading_stack.last_mut() {
                    h.text.push_str(&code);
                }
                if let Some(cell) = table_cell_stack.last_mut() {
                    cell.text.push_str(&code);
                }
                if let Some(fn_def) = footnote_stack.last_mut() {
                    fn_def.text.push_str(&code);
                }
                for item in inline_stack.iter_mut().rev() {
                    if let OpenInline::Image { alt, .. } = item {
                        alt.push_str(&code);
                        break;
                    }
                }
                let tick_count = detect_backtick_delim_len(&full_doc[abs_range.clone()]);
                let (content_range, marker_ranges) =
                    compute_symmetric_marker_ranges(full_doc, &abs_range, tick_count);
                parsed.inlines.push(Inline::InlineCode {
                    full_range: abs_range,
                    content_range,
                    marker_ranges,
                });
            }
            Event::InlineMath(tex) => {
                if let Some(p) = para_stack.last_mut() {
                    p.has_non_math_content = true;
                }
                if let Some(h) = heading_stack.last_mut() {
                    h.text.push_str(&tex);
                }
                if let Some(cell) = table_cell_stack.last_mut() {
                    cell.text.push_str(&tex);
                }
                if let Some(fn_def) = footnote_stack.last_mut() {
                    fn_def.text.push_str(&tex);
                }
                let (content_range, marker_ranges) =
                    compute_symmetric_marker_ranges(full_doc, &abs_range, 1);
                parsed.inlines.push(Inline::InlineMath {
                    full_range: abs_range,
                    content_range,
                    marker_ranges,
                });
            }
            Event::DisplayMath(_) => {
                let (content_range, _) = compute_symmetric_marker_ranges(full_doc, &abs_range, 2);
                if let Some(p) = para_stack.last_mut() {
                    p.display_math_ranges.push((abs_range, content_range));
                } else {
                    parsed.blocks.push(Block::MathBlock {
                        range: abs_range,
                        content_range,
                    });
                }
            }
            Event::FootnoteReference(label) => {
                if let Some(p) = para_stack.last_mut() {
                    p.has_non_math_content = true;
                }
                parsed.inlines.push(Inline::FootnoteRef {
                    full_range: abs_range,
                    label: label.to_string(),
                });
            }
            Event::Rule => {
                parsed.blocks.push(Block::ThematicBreak { range: abs_range });
            }
            Event::TaskListMarker(checked) => {
                if let Some(item) = list_item_stack.last_mut() {
                    item.task_checkbox = Some((abs_range, checked));
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(h) = heading_stack.last_mut() {
                    h.text.push(' ');
                }
                if let Some(fn_def) = footnote_stack.last_mut() {
                    fn_def.text.push(' ');
                }
            }
            Event::Html(_) | Event::InlineHtml(_) => {
                if let Some(p) = para_stack.last_mut() {
                    p.has_non_math_content = true;
                }
            }
        }
    }

    parsed
}

fn heading_level_to_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn compute_heading_ranges(full_doc: &str, range: Range<usize>) -> (Range<usize>, Range<usize>) {
    let slice = &full_doc[range.clone()];
    let bytes = slice.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && i < 3 && bytes[i] == b' ' {
        i += 1;
    }
    if bytes.get(i) == Some(&b'#') {
        let mut hashes = 0usize;
        while i + hashes < bytes.len() && hashes < 6 && bytes[i + hashes] == b'#' {
            hashes += 1;
        }
        let after_hashes = i + hashes;
        if after_hashes == bytes.len()
            || matches!(
                bytes[after_hashes],
                b' ' | b'\t' | b'\r' | b'\n'
            )
        {
            let mut text_start = after_hashes;
            while text_start < bytes.len() && matches!(bytes[text_start], b' ' | b'\t') {
                text_start += 1;
            }
            let marker_range = range.start..(range.start + text_start);
            let line_end = slice.find('\n').unwrap_or(slice.len()).min(slice.len());
            let line_without_eol = slice[..line_end].trim_end_matches('\r');
            let mut text_end = line_without_eol.len();
            // Strip optional trailing ATX closing hashes preceded by whitespace.
            let trimmed_ws = line_without_eol[text_start.min(text_end)..].trim_end_matches([' ', '\t']);
            let trimmed_hashes = trimmed_ws.trim_end_matches('#');
            if trimmed_hashes.len() < trimmed_ws.len()
                && (trimmed_hashes.is_empty()
                    || trimmed_hashes.ends_with([' ', '\t']))
            {
                let without_closing = trimmed_hashes.trim_end_matches([' ', '\t']);
                text_end = text_start.min(text_end) + without_closing.len();
            } else {
                text_end = text_start.min(text_end) + trimmed_ws.len();
            }
            let abs_text_start = range.start + text_start.min(text_end);
            let abs_text_end = range.start + text_end;
            return (marker_range, abs_text_start..abs_text_end);
        }
    }

    // Setext heading: underline on the final line.
    let trimmed_end = slice.trim_end_matches(['\r', '\n']);
    if let Some(last_nl) = trimmed_end.rfind('\n') {
        let text_part = trimmed_end[..last_nl].trim_end_matches('\r');
        let text_start = range.start + text_part.len() - text_part.trim_start().len();
        let text_end = range.start + text_part.trim_end().len();
        let marker_start = range.start + last_nl + 1;
        let marker_end = range.start + trimmed_end.len();
        return (marker_start..marker_end, text_start..text_end);
    }

    (range.start..range.start, range)
}

fn compute_blockquote_markers(
    full_doc: &str,
    range: &Range<usize>,
    alert: Option<AlertKind>,
) -> Vec<Range<usize>> {
    let slice = &full_doc[range.clone()];
    let mut markers = Vec::new();
    let mut offset = range.start;
    let mut alert_matched = alert.is_none();

    for line in slice.split_inclusive('\n') {
        let line_no_eol = line.trim_end_matches(['\r', '\n']);
        let bytes = line_no_eol.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() && i < 3 && bytes[i] == b' ' {
            i += 1;
        }
        if bytes.get(i) == Some(&b'>') {
            let marker_start = offset + i;
            let mut marker_end = marker_start + 1;
            if bytes.get(i + 1) == Some(&b' ') {
                marker_end += 1;
            }
            markers.push(marker_start..marker_end);

            if !alert_matched {
                let rest = &line_no_eol[(marker_end - offset)..];
                let rest_trimmed = rest.trim_start();
                let ws_len = rest.len() - rest_trimmed.len();
                if let Some(tag_len) = match_alert_tag_len(rest_trimmed) {
                    let tag_start = marker_end + ws_len;
                    markers.push(tag_start..(tag_start + tag_len));
                    alert_matched = true;
                }
            }
        }
        offset += line.len();
    }

    markers
}

fn match_alert_tag_len(s: &str) -> Option<usize> {
    let lower = s.to_ascii_lowercase();
    for tag in ["[!note]", "[!tip]", "[!important]", "[!warning]", "[!caution]"] {
        if lower.starts_with(tag) {
            return Some(tag.len());
        }
    }
    None
}

fn compute_code_block_ranges(
    full_doc: &str,
    range: &Range<usize>,
    kind: &CodeBlockKind<'_>,
) -> (Option<String>, Range<usize>, Vec<Range<usize>>) {
    match kind {
        CodeBlockKind::Indented => (None, range.clone(), Vec::new()),
        CodeBlockKind::Fenced(info) => {
            let trimmed_info = info.trim();
            let lang = if trimmed_info.is_empty() {
                None
            } else {
                Some(trimmed_info.to_string())
            };

            let slice = &full_doc[range.clone()];
            let mut fence_ranges = Vec::new();
            let first_nl = slice.find('\n');
            let opening_end_no_eol = first_nl
                .map(|p| slice[..p].trim_end_matches('\r').len())
                .unwrap_or_else(|| slice.trim_end_matches(['\r', '\n']).len());
            fence_ranges.push(range.start..(range.start + opening_end_no_eol));

            let code_start = first_nl.map_or(range.end, |p| range.start + p + 1);
            let mut code_end = range.end;

            let open_line = &slice[..opening_end_no_eol];
            let open_trimmed = open_line.trim_start();
            let fence_ch = open_trimmed.bytes().next().unwrap_or(b'`');
            let fence_len = open_trimmed
                .bytes()
                .take_while(|&b| b == fence_ch)
                .count()
                .max(3);

            if code_start < range.end {
                let after_open = &full_doc[code_start..range.end];
                let without_trailing_eol = after_open.trim_end_matches(['\r', '\n']);
                let last_line_rel_start = without_trailing_eol
                    .rfind('\n')
                    .map_or(0, |p| p + 1);
                let last_line = &without_trailing_eol[last_line_rel_start..];
                let last_trimmed = last_line.trim_start();
                let leading_spaces = last_line.len() - last_trimmed.len();
                let close_count = last_trimmed
                    .bytes()
                    .take_while(|&b| b == fence_ch)
                    .count();
                if leading_spaces <= 3
                    && close_count >= fence_len
                    && last_trimmed[close_count..].trim().is_empty()
                {
                    let close_abs_start = code_start + last_line_rel_start;
                    let close_abs_end = code_start + without_trailing_eol.len();
                    fence_ranges.push(close_abs_start..close_abs_end);
                    code_end = close_abs_start;
                }
            }

            let code_range = code_start..code_end.max(code_start);
            (lang, code_range, fence_ranges)
        }
    }
}

fn detect_tilde_delim_len(slice: &str) -> usize {
    if slice.starts_with("~~") && slice.ends_with("~~") && slice.len() >= 4 {
        2
    } else {
        1
    }
}

fn detect_backtick_delim_len(slice: &str) -> usize {
    let open = slice.bytes().take_while(|&b| b == b'`').count();
    let close = slice.bytes().rev().take_while(|&b| b == b'`').count();
    let n = open.min(close);
    if n > 0 && slice.len() >= n * 2 { n } else { 0 }
}

fn compute_symmetric_marker_ranges(
    full_doc: &str,
    range: &Range<usize>,
    delim_len: usize,
) -> (Range<usize>, Vec<Range<usize>>) {
    if delim_len == 0 || range.len() < delim_len * 2 {
        return (range.clone(), Vec::new());
    }
    let slice = &full_doc[range.clone()];
    let open_end = range.start + delim_len;
    let close_start = range.end - delim_len;
    if !full_doc.is_char_boundary(open_end) || !full_doc.is_char_boundary(close_start) {
        let _ = slice;
        return (range.clone(), Vec::new());
    }
    (
        open_end..close_start,
        vec![range.start..open_end, close_start..range.end],
    )
}

fn compute_link_ranges(
    full_doc: &str,
    range: &Range<usize>,
    link_type: LinkType,
) -> (Range<usize>, Vec<Range<usize>>) {
    let slice = &full_doc[range.clone()];
    if matches!(link_type, LinkType::Autolink | LinkType::Email) {
        if slice.starts_with('<') && slice.ends_with('>') && slice.len() >= 2 {
            let text_range = (range.start + 1)..(range.end - 1);
            let markers = vec![range.start..(range.start + 1), (range.end - 1)..range.end];
            return (text_range, markers);
        }
        return (range.clone(), Vec::new());
    }

    if slice.starts_with('[')
        && let Some(close_rel) = find_matching_bracket(slice, 0)
    {
        let text_start = range.start + 1;
        let text_end = range.start + close_rel;
        let markers = vec![range.start..text_start, text_end..range.end];
        return (text_start..text_end, markers);
    }

    (range.clone(), Vec::new())
}

fn compute_image_marker_ranges(full_doc: &str, range: &Range<usize>) -> Vec<Range<usize>> {
    let slice = &full_doc[range.clone()];
    if slice.starts_with("![")
        && let Some(close_rel) = find_matching_bracket(slice, 1)
    {
        let open_end = range.start + 2;
        let close_start = range.start + close_rel;
        return vec![range.start..open_end, close_start..range.end];
    }
    vec![range.clone()]
}

fn find_matching_bracket(slice: &str, open_pos: usize) -> Option<usize> {
    let bytes = slice.as_bytes();
    let mut depth = 0usize;
    let mut i = open_pos;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            i += 2;
            continue;
        }
        if b == b'`' {
            let tick_len = bytes[i..].iter().take_while(|&&c| c == b'`').count();
            i += tick_len;
            while i < bytes.len() {
                if bytes[i] == b'`' {
                    let close_len = bytes[i..].iter().take_while(|&&c| c == b'`').count();
                    i += close_len;
                    if close_len == tick_len {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b == b'[' {
            depth += 1;
        } else if b == b']' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}
