use std::ops::Range;
use std::path::Path;

use anyhow::{Context, Result, bail};
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};
use saphyr::{LoadableYamlNode, MarkedYaml, Scalar, YamlData};
use serde::{Deserialize, Serialize};
use toml_edit::{Document, Item, Value};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FrontMatterFormat {
    Yaml,
    Toml,
    Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LineEnding {
    #[default]
    Lf,
    Crlf,
}

impl LineEnding {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::Crlf => "\r\n",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TitleSource {
    FrontMatter,
    Heading,
    Filename,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DateSource {
    FrontMatter,
    Filename,
    ModifiedTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrontMatterSpan {
    pub format: FrontMatterFormat,
    pub block_range: Range<usize>,
    pub content_range: Range<usize>,
    pub body_start: usize,
    pub line_ending: LineEnding,
    pub implicit_opening: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractContext<'a> {
    pub file_name: Option<&'a str>,
    pub modified_time: Option<&'a str>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArticleMeta {
    pub format: Option<FrontMatterFormat>,
    pub line_ending: LineEnding,
    pub body_start: usize,
    pub has_front_matter: bool,
    pub title: Option<String>,
    pub title_source: Option<TitleSource>,
    pub date: Option<String>,
    pub date_source: Option<DateSource>,
    pub updated: Option<String>,
    pub tags: Vec<String>,
    pub categories: Vec<String>,
    pub draft: bool,
    pub extra_fields: Vec<(String, String)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontMatterEdits {
    pub title: Option<String>,
    pub date: Option<String>,
    pub updated: Option<String>,
    pub tags: Option<Vec<String>>,
    pub categories: Option<Vec<String>>,
    pub draft: Option<bool>,
    pub extra: Vec<(String, Option<String>)>,
}

impl FrontMatterEdits {
    pub fn is_empty(&self) -> bool {
        self.title.is_none()
            && self.date.is_none()
            && self.updated.is_none()
            && self.tags.is_none()
            && self.categories.is_none()
            && self.draft.is_none()
            && self.extra.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewArticleDraft {
    pub filename: String,
    pub content: String,
    pub format: FrontMatterFormat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilenameConvention {
    DatePrefixed,
    TitleOnly,
}

const RECOGNIZED_KEYS: &[&str] = &[
    "title",
    "date",
    "pubDate",
    "published",
    "created",
    "updated",
    "lastmod",
    "modified",
    "tags",
    "keywords",
    "categories",
    "category",
    "draft",
];

pub fn detect_line_ending(s: &str) -> LineEnding {
    if let Some(pos) = s.find('\n')
        && pos > 0
        && s.as_bytes()[pos - 1] == b'\r'
    {
        return LineEnding::Crlf;
    }
    if s.contains("\r\n") {
        LineEnding::Crlf
    } else {
        LineEnding::Lf
    }
}

/// Inspects the beginning of `doc` and locates any YAML, TOML, or JSON Front Matter block.
pub fn split_front_matter(doc: &str) -> Option<FrontMatterSpan> {
    if doc.is_empty() {
        return None;
    }

    let line_ending = detect_line_ending(doc);
    let (first_line_no_eol, first_line_end) = read_line_at(doc, 0);
    let first_trimmed = first_line_no_eol.trim_end_matches([' ', '\t']);

    // 1. Standard YAML: --- ... --- (or ...)
    if first_trimmed == "---" && first_line_end > first_line_no_eol.len() {
        let mut cursor = first_line_end;
        while cursor < doc.len() {
            let (line_no_eol, line_end) = read_line_at(doc, cursor);
            let trimmed = line_no_eol.trim_end_matches([' ', '\t']);
            if trimmed == "---" || trimmed == "..." {
                let inner = &doc[first_line_end..cursor];
                if is_valid_yaml_frontmatter_body(inner) {
                    return Some(FrontMatterSpan {
                        format: FrontMatterFormat::Yaml,
                        block_range: 0..line_end,
                        content_range: first_line_end..cursor,
                        body_start: line_end,
                        line_ending,
                        implicit_opening: false,
                    });
                }
                return None;
            }
            cursor = line_end;
        }
        return None;
    }

    // 2. TOML: +++ ... +++
    if first_trimmed == "+++" && first_line_end > first_line_no_eol.len() {
        let mut cursor = first_line_end;
        while cursor < doc.len() {
            let (line_no_eol, line_end) = read_line_at(doc, cursor);
            let trimmed = line_no_eol.trim_end_matches([' ', '\t']);
            if trimmed == "+++" {
                let inner = &doc[first_line_end..cursor];
                if Document::parse(inner).is_ok() {
                    return Some(FrontMatterSpan {
                        format: FrontMatterFormat::Toml,
                        block_range: 0..line_end,
                        content_range: first_line_end..cursor,
                        body_start: line_end,
                        line_ending,
                        implicit_opening: false,
                    });
                }
                return None;
            }
            cursor = line_end;
        }
        return None;
    }

    // 3. JSON: { ... }
    if doc.starts_with('{')
        && let Some(close_brace_end) = find_json_object_end(doc)
    {
        let (_, line_end) = read_line_at(doc, close_brace_end.saturating_sub(1));
        let trailing_on_line = &doc[close_brace_end..];
        let rest_of_line = trailing_on_line
            .split('\n')
            .next()
            .unwrap_or("")
            .trim_end_matches('\r');
        if rest_of_line.trim().is_empty()
            && let Ok(serde_json::Value::Object(_)) =
                serde_json::from_str::<serde_json::Value>(&doc[0..close_brace_end])
        {
            let body_start = if close_brace_end < line_end {
                line_end
            } else {
                close_brace_end
            };
            return Some(FrontMatterSpan {
                format: FrontMatterFormat::Json,
                block_range: 0..body_start,
                content_range: 0..close_brace_end,
                body_start,
                line_ending,
                implicit_opening: false,
            });
        }
    }

    // 4. Hexo-style YAML without opening --- (key-value lines terminated by ---)
    if looks_like_yaml_kv_line(first_line_no_eol) {
        let mut cursor = first_line_end;
        let mut saw_invalid = false;
        while cursor < doc.len() {
            let (line_no_eol, line_end) = read_line_at(doc, cursor);
            let trimmed = line_no_eol.trim_end_matches([' ', '\t']);
            if trimmed == "---" {
                if !saw_invalid {
                    let inner = &doc[0..cursor];
                    if is_valid_yaml_mapping(inner) {
                        return Some(FrontMatterSpan {
                            format: FrontMatterFormat::Yaml,
                            block_range: 0..line_end,
                            content_range: 0..cursor,
                            body_start: line_end,
                            line_ending,
                            implicit_opening: true,
                        });
                    }
                }
                return None;
            }
            if !is_plausible_implicit_yaml_line(line_no_eol) {
                saw_invalid = true;
            }
            cursor = line_end;
        }
    }

    None
}

fn read_line_at(s: &str, start: usize) -> (&str, usize) {
    let rest = &s[start..];
    if let Some(rel_nl) = rest.find('\n') {
        let line_no_eol = rest[..rel_nl].trim_end_matches('\r');
        (line_no_eol, start + rel_nl + 1)
    } else {
        (rest.trim_end_matches('\r'), s.len())
    }
}

fn is_valid_yaml_frontmatter_body(inner: &str) -> bool {
    let has_content = inner.lines().any(|line| {
        let t = line.trim();
        !t.is_empty() && !t.starts_with('#')
    });
    if !has_content {
        return true;
    }
    is_valid_yaml_mapping(inner)
}

fn is_valid_yaml_mapping(inner: &str) -> bool {
    match MarkedYaml::load_from_str(inner) {
        Ok(docs) => docs.first().is_some_and(|d| d.data.is_mapping()),
        Err(_) => false,
    }
}

fn looks_like_yaml_kv_line(line: &str) -> bool {
    let trimmed = line.trim_end();
    if trimmed.is_empty() {
        return false;
    }
    let first = trimmed.as_bytes()[0];
    if first == b'#'
        || first == b'>'
        || first == b'-'
        || first == b'*'
        || first == b'+'
        || first == b'['
        || first == b'{'
        || first == b'!'
        || first == b'`'
        || first == b' '
        || first == b'\t'
    {
        return false;
    }
    if let Some(colon) = trimmed.find(':') {
        let key = &trimmed[..colon];
        if key.is_empty() || key.contains("://") {
            return false;
        }
        let key_valid = key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        let after = &trimmed.as_bytes()[colon + 1..];
        key_valid && (after.is_empty() || after[0] == b' ' || after[0] == b'\t')
    } else {
        false
    }
}

fn is_plausible_implicit_yaml_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return true;
    }
    if line.starts_with(' ') || line.starts_with('\t') {
        return true;
    }
    if line.starts_with("- ") || trimmed == "-" {
        return true;
    }
    looks_like_yaml_kv_line(line)
}

fn find_json_object_end(doc: &str) -> Option<usize> {
    let bytes = doc.as_bytes();
    if bytes.first() != Some(&b'{') {
        return None;
    }
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
        } else {
            match b {
                b'"' => in_string = true,
                b'{' => depth += 1,
                b'}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Extracts [`ArticleMeta`] from a document with optional filename and file mtime context.
pub fn extract_meta(doc: &str, ctx: &ExtractContext<'_>) -> ArticleMeta {
    let line_ending = detect_line_ending(doc);
    let fm_span = split_front_matter(doc);

    let mut meta = ArticleMeta {
        format: fm_span.as_ref().map(|s| s.format),
        line_ending,
        body_start: fm_span.as_ref().map_or(0, |s| s.body_start),
        has_front_matter: fm_span.is_some(),
        ..Default::default()
    };

    if let Some(ref span) = fm_span {
        let content = &doc[span.content_range.clone()];
        match span.format {
            FrontMatterFormat::Yaml => extract_yaml_meta(content, &mut meta),
            FrontMatterFormat::Toml => extract_toml_meta(content, &mut meta),
            FrontMatterFormat::Json => extract_json_meta(content, &mut meta),
        }
    }

    // Fallback title -> first H1 heading -> filename stem
    if meta.title.is_none() {
        if let Some(h1) = extract_first_h1(&doc[meta.body_start..]) {
            meta.title = Some(h1);
            meta.title_source = Some(TitleSource::Heading);
        } else if let Some(stem) = ctx.file_name.and_then(file_stem_str)
            && !stem.is_empty()
        {
            meta.title = Some(stem.to_string());
            meta.title_source = Some(TitleSource::Filename);
        }
    }

    // Fallback date -> filename YYYY-MM-DD prefix -> caller-provided modified time
    if meta.date.is_none() {
        if let Some(prefix) = ctx.file_name.and_then(extract_filename_date_prefix) {
            meta.date = Some(prefix);
            meta.date_source = Some(DateSource::Filename);
        } else if let Some(mtime) = ctx.modified_time.map(str::trim).filter(|s| !s.is_empty()) {
            meta.date = Some(mtime.to_string());
            meta.date_source = Some(DateSource::ModifiedTime);
        }
    }

    meta
}

/// Convenience wrapper for [`extract_meta`] with empty [`ExtractContext`].
pub fn extract_meta_from_doc(doc: &str) -> ArticleMeta {
    extract_meta(doc, &ExtractContext::default())
}

fn file_stem_str(name: &str) -> Option<&str> {
    Path::new(name).file_stem().and_then(|s| s.to_str())
}

fn extract_filename_date_prefix(file_name: &str) -> Option<String> {
    let stem = file_stem_str(file_name)?;
    let bytes = stem.as_bytes();
    if bytes.len() < 10 {
        return None;
    }
    // Check the bytes before slicing: byte 10 of a name such as "自我介绍" is inside a
    // character, so `&stem[..10]` would panic.
    let p = &bytes[..10];
    if !(p[0..4].iter().all(u8::is_ascii_digit)
        && p[4] == b'-'
        && p[5..7].iter().all(u8::is_ascii_digit)
        && p[7] == b'-'
        && p[8..10].iter().all(u8::is_ascii_digit))
    {
        return None;
    }
    // All ten bytes are ASCII here, so this slice is on a character boundary.
    let prefix = &stem[..10];
    let month: u8 = prefix[5..7].parse().ok()?;
    let day: u8 = prefix[8..10].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    if bytes.len() > 10 && !matches!(bytes[10], b'-' | b'_' | b' ') {
        return None;
    }
    Some(prefix.to_string())
}

fn extract_first_h1(body: &str) -> Option<String> {
    let mut in_h1 = false;
    let mut title = String::new();
    for event in Parser::new(body) {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H1,
                ..
            }) => {
                in_h1 = true;
                title.clear();
            }
            Event::End(TagEnd::Heading(HeadingLevel::H1)) if in_h1 => {
                let trimmed = title.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
                in_h1 = false;
            }
            Event::Text(t) | Event::Code(t) if in_h1 => title.push_str(&t),
            Event::SoftBreak | Event::HardBreak if in_h1 => title.push(' '),
            _ => {}
        }
    }
    None
}

fn is_recognized_key(key: &str) -> bool {
    RECOGNIZED_KEYS.contains(&key)
}

#[derive(Default)]
struct RawMetaSlots {
    title: Option<String>,
    date: Option<String>,
    pub_date: Option<String>,
    published_str: Option<String>,
    published_bool: Option<bool>,
    created: Option<String>,
    updated: Option<String>,
    lastmod: Option<String>,
    modified: Option<String>,
    tags: Option<Vec<String>>,
    keywords: Option<Vec<String>>,
    categories: Option<Vec<String>>,
    category: Option<Vec<String>>,
    draft: Option<bool>,
    extra_fields: Vec<(String, String)>,
}

impl RawMetaSlots {
    fn apply_into(self, meta: &mut ArticleMeta) {
        if let Some(t) = self.title.filter(|s| !s.trim().is_empty()) {
            meta.title = Some(t);
            meta.title_source = Some(TitleSource::FrontMatter);
        }

        let date_val = self
            .date
            .or(self.pub_date)
            .or(self.published_str)
            .or(self.created)
            .filter(|s| !s.trim().is_empty());
        if let Some(d) = date_val {
            meta.date = Some(d);
            meta.date_source = Some(DateSource::FrontMatter);
        }

        meta.updated = self
            .updated
            .or(self.lastmod)
            .or(self.modified)
            .filter(|s| !s.trim().is_empty());

        meta.tags = self.tags.or(self.keywords).unwrap_or_default();
        meta.categories = self.categories.or(self.category).unwrap_or_default();

        meta.draft = if let Some(d) = self.draft {
            d
        } else if let Some(pub_bool) = self.published_bool {
            !pub_bool
        } else {
            false
        };

        meta.extra_fields = self.extra_fields;
    }
}

fn split_comma_list(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(ToString::to_string)
        .collect()
}

fn parse_bool_str(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn extract_yaml_meta(yaml: &str, meta: &mut ArticleMeta) {
    let Ok(docs) = MarkedYaml::load_from_str(yaml) else {
        return;
    };
    let Some(root) = docs.first() else {
        return;
    };
    let Some(map) = root.data.as_mapping() else {
        return;
    };

    let mut slots = RawMetaSlots::default();
    for (k_node, v_node) in map {
        let Some(key) = yaml_scalar_as_key(&k_node.data) else {
            continue;
        };
        match key.as_str() {
            "title" => slots.title = yaml_node_as_nonbool_string(&v_node.data),
            "date" => slots.date = yaml_node_as_date_string(&v_node.data),
            "pubDate" => slots.pub_date = yaml_node_as_date_string(&v_node.data),
            "published" => {
                if let Some(b) = v_node.data.as_bool() {
                    slots.published_bool = Some(b);
                } else {
                    slots.published_str = yaml_node_as_date_string(&v_node.data);
                }
            }
            "created" => slots.created = yaml_node_as_date_string(&v_node.data),
            "updated" => slots.updated = yaml_node_as_date_string(&v_node.data),
            "lastmod" => slots.lastmod = yaml_node_as_date_string(&v_node.data),
            "modified" => slots.modified = yaml_node_as_date_string(&v_node.data),
            "tags" => slots.tags = Some(yaml_node_as_string_list(&v_node.data)),
            "keywords" => slots.keywords = Some(yaml_node_as_string_list(&v_node.data)),
            "categories" => slots.categories = Some(yaml_node_as_nested_string_list(&v_node.data)),
            "category" => slots.category = Some(yaml_node_as_nested_string_list(&v_node.data)),
            "draft" => {
                if let Some(b) = v_node.data.as_bool() {
                    slots.draft = Some(b);
                } else if let Some(s) = v_node.data.as_str() {
                    slots.draft = parse_bool_str(s);
                }
            }
            _ => {
                let raw = yaml_node_display(yaml, v_node);
                slots.extra_fields.push((key, raw));
            }
        }
    }

    slots.apply_into(meta);
}

fn yaml_scalar_as_key<'a>(data: &YamlData<'a, MarkedYaml<'a>>) -> Option<String> {
    match data {
        YamlData::Value(Scalar::String(s)) => Some(s.to_string()),
        YamlData::Value(Scalar::Integer(i)) => Some(i.to_string()),
        _ => None,
    }
}

fn yaml_node_as_nonbool_string<'a>(data: &YamlData<'a, MarkedYaml<'a>>) -> Option<String> {
    match data {
        YamlData::Value(Scalar::String(s)) => Some(s.to_string()),
        YamlData::Value(Scalar::Integer(i)) => Some(i.to_string()),
        YamlData::Value(Scalar::FloatingPoint(f)) => Some(f.to_string()),
        _ => None,
    }
}

fn yaml_node_as_date_string<'a>(data: &YamlData<'a, MarkedYaml<'a>>) -> Option<String> {
    match data {
        YamlData::Value(Scalar::String(s)) => Some(s.trim().to_string()),
        _ => None,
    }
}

fn yaml_node_as_string_list<'a>(data: &YamlData<'a, MarkedYaml<'a>>) -> Vec<String> {
    match data {
        YamlData::Sequence(seq) => seq
            .iter()
            .filter_map(|item| yaml_node_as_nonbool_string(&item.data))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        YamlData::Value(Scalar::String(s)) => split_comma_list(s),
        _ => Vec::new(),
    }
}

fn yaml_node_as_nested_string_list<'a>(data: &YamlData<'a, MarkedYaml<'a>>) -> Vec<String> {
    let mut out = Vec::new();
    collect_yaml_nested_strings(data, &mut out);
    out
}

fn collect_yaml_nested_strings<'a>(data: &YamlData<'a, MarkedYaml<'a>>, out: &mut Vec<String>) {
    match data {
        YamlData::Sequence(seq) => {
            for item in seq {
                collect_yaml_nested_strings(&item.data, out);
            }
        }
        YamlData::Value(Scalar::String(s)) => {
            for item in split_comma_list(s) {
                out.push(item);
            }
        }
        YamlData::Value(Scalar::Integer(i)) => out.push(i.to_string()),
        _ => {}
    }
}

fn yaml_node_display(yaml: &str, node: &MarkedYaml<'_>) -> String {
    match &node.data {
        YamlData::Value(Scalar::Null) => String::new(),
        YamlData::Value(Scalar::Boolean(b)) => b.to_string(),
        YamlData::Value(Scalar::Integer(i)) => i.to_string(),
        YamlData::Value(Scalar::FloatingPoint(f)) => f.to_string(),
        YamlData::Value(Scalar::String(s)) => s.to_string(),
        _ => {
            let start = line_col_to_byte(yaml, node.span.start.line(), node.span.start.col());
            let end = line_col_to_byte(yaml, node.span.end.line(), node.span.end.col());
            if start <= end && end <= yaml.len() {
                yaml[start..end].trim().to_string()
            } else {
                String::new()
            }
        }
    }
}

fn extract_toml_meta(toml_str: &str, meta: &mut ArticleMeta) {
    let Ok(doc) = Document::parse(toml_str) else {
        return;
    };
    let mut slots = RawMetaSlots::default();
    for (k, item) in doc.iter() {
        match k {
            "title" => slots.title = toml_item_as_string(item),
            "date" => slots.date = toml_item_as_date_string(item),
            "pubDate" => slots.pub_date = toml_item_as_date_string(item),
            "published" => {
                if let Some(b) = item.as_bool() {
                    slots.published_bool = Some(b);
                } else {
                    slots.published_str = toml_item_as_date_string(item);
                }
            }
            "created" => slots.created = toml_item_as_date_string(item),
            "updated" => slots.updated = toml_item_as_date_string(item),
            "lastmod" => slots.lastmod = toml_item_as_date_string(item),
            "modified" => slots.modified = toml_item_as_date_string(item),
            "tags" => slots.tags = Some(toml_item_as_string_list(item)),
            "keywords" => slots.keywords = Some(toml_item_as_string_list(item)),
            "categories" => slots.categories = Some(toml_item_as_nested_list(item)),
            "category" => slots.category = Some(toml_item_as_nested_list(item)),
            "draft" => {
                if let Some(b) = item.as_bool() {
                    slots.draft = Some(b);
                } else if let Some(s) = item.as_str() {
                    slots.draft = parse_bool_str(s);
                }
            }
            _ => {
                slots
                    .extra_fields
                    .push((k.to_string(), toml_item_display(item)));
            }
        }
    }
    slots.apply_into(meta);
}

fn toml_item_as_string(item: &Item) -> Option<String> {
    if let Some(s) = item.as_str() {
        Some(s.to_string())
    } else if let Some(i) = item.as_integer() {
        Some(i.to_string())
    } else {
        item.as_datetime().map(|d| d.to_string())
    }
}

fn toml_item_as_date_string(item: &Item) -> Option<String> {
    if let Some(d) = item.as_datetime() {
        Some(d.to_string())
    } else {
        item.as_str().map(|s| s.trim().to_string())
    }
}

fn toml_item_as_string_list(item: &Item) -> Vec<String> {
    if let Some(arr) = item.as_array() {
        arr.iter()
            .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect()
    } else if let Some(s) = item.as_str() {
        split_comma_list(s)
    } else {
        Vec::new()
    }
}

fn toml_item_as_nested_list(item: &Item) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(v) = item.as_value() {
        collect_toml_nested_values(v, &mut out);
    }
    out
}

fn collect_toml_nested_values(val: &Value, out: &mut Vec<String>) {
    match val {
        Value::Array(arr) => {
            for elem in arr.iter() {
                collect_toml_nested_values(elem, out);
            }
        }
        Value::String(s) => {
            for part in split_comma_list(s.value()) {
                out.push(part);
            }
        }
        Value::Integer(i) => out.push(i.value().to_string()),
        _ => {}
    }
}

fn toml_item_display(item: &Item) -> String {
    if let Some(s) = item.as_str() {
        s.to_string()
    } else {
        item.to_string().trim().to_string()
    }
}

fn extract_json_meta(json_str: &str, meta: &mut ArticleMeta) {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(json_str)
    else {
        return;
    };
    let mut slots = RawMetaSlots::default();
    for (k, v) in &map {
        match k.as_str() {
            "title" => slots.title = json_value_as_nonbool_string(v),
            "date" => slots.date = json_value_as_date_string(v),
            "pubDate" => slots.pub_date = json_value_as_date_string(v),
            "published" => {
                if let Some(b) = v.as_bool() {
                    slots.published_bool = Some(b);
                } else {
                    slots.published_str = json_value_as_date_string(v);
                }
            }
            "created" => slots.created = json_value_as_date_string(v),
            "updated" => slots.updated = json_value_as_date_string(v),
            "lastmod" => slots.lastmod = json_value_as_date_string(v),
            "modified" => slots.modified = json_value_as_date_string(v),
            "tags" => slots.tags = Some(json_value_as_string_list(v)),
            "keywords" => slots.keywords = Some(json_value_as_string_list(v)),
            "categories" => slots.categories = Some(json_value_as_nested_list(v)),
            "category" => slots.category = Some(json_value_as_nested_list(v)),
            "draft" => {
                if let Some(b) = v.as_bool() {
                    slots.draft = Some(b);
                } else if let Some(s) = v.as_str() {
                    slots.draft = parse_bool_str(s);
                }
            }
            _ => {
                slots
                    .extra_fields
                    .push((k.clone(), json_value_display(v)));
            }
        }
    }
    slots.apply_into(meta);
}

fn json_value_as_nonbool_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.clone()),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn json_value_as_date_string(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => Some(s.trim().to_string()),
        _ => None,
    }
}

fn json_value_as_string_list(v: &serde_json::Value) -> Vec<String> {
    match v {
        serde_json::Value::Array(arr) => arr
            .iter()
            .filter_map(json_value_as_nonbool_string)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
        serde_json::Value::String(s) => split_comma_list(s),
        _ => Vec::new(),
    }
}

fn json_value_as_nested_list(v: &serde_json::Value) -> Vec<String> {
    let mut out = Vec::new();
    collect_json_nested(v, &mut out);
    out
}

fn collect_json_nested(v: &serde_json::Value, out: &mut Vec<String>) {
    match v {
        serde_json::Value::Array(arr) => {
            for elem in arr {
                collect_json_nested(elem, out);
            }
        }
        serde_json::Value::String(s) => {
            for part in split_comma_list(s) {
                out.push(part);
            }
        }
        serde_json::Value::Number(n) => out.push(n.to_string()),
        _ => {}
    }
}

fn json_value_display(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        _ => v.to_string(),
    }
}

/// Applies surgical byte-range edits to the Front Matter of `original_doc`, leaving
/// untouched fields, comments, quote styles, indentation, blank lines, and the entire
/// Markdown body 100% untouched byte-for-byte.
pub fn update_front_matter(original_doc: &str, edits: &FrontMatterEdits) -> Result<String> {
    if edits.is_empty() {
        return Ok(original_doc.to_string());
    }

    let Some(fm_span) = split_front_matter(original_doc) else {
        return prepend_new_yaml_front_matter(original_doc, edits);
    };

    let content_offset = fm_span.content_range.start;
    let content = &original_doc[fm_span.content_range.clone()];
    let eol = fm_span.line_ending.as_str();

    let mut patches = match fm_span.format {
        FrontMatterFormat::Yaml => plan_yaml_patches(content, eol, edits)?,
        FrontMatterFormat::Toml => plan_toml_patches(content, eol, edits)?,
        FrontMatterFormat::Json => plan_json_patches(content, eol, edits)?,
    };

    if patches.is_empty() {
        return Ok(original_doc.to_string());
    }

    // Translate content-relative byte ranges to document-relative byte ranges and sort descending.
    for patch in &mut patches {
        patch.range.start += content_offset;
        patch.range.end += content_offset;
    }
    patches.sort_by(|a, b| {
        b.range
            .start
            .cmp(&a.range.start)
            .then_with(|| b.range.end.cmp(&a.range.end))
    });

    // Verify patches are non-overlapping.
    for pair in patches.windows(2) {
        if pair[0].range.start < pair[1].range.end {
            bail!("internal error: overlapping front matter surgical patches");
        }
    }

    let mut result = original_doc.to_string();
    for patch in patches {
        result.replace_range(patch.range, &patch.replacement);
    }
    Ok(result)
}

#[derive(Debug, Clone)]
struct BytePatch {
    range: Range<usize>,
    replacement: String,
}

fn prepend_new_yaml_front_matter(original_doc: &str, edits: &FrontMatterEdits) -> Result<String> {
    let eol = detect_line_ending(original_doc).as_str();
    let mut lines = Vec::new();
    if let Some(ref title) = edits.title {
        lines.push(format!("title: {}", format_yaml_scalar(title, None)));
    }
    if let Some(ref date) = edits.date {
        lines.push(format!("date: {}", format_yaml_scalar(date, None)));
    }
    if let Some(ref updated) = edits.updated {
        lines.push(format!("updated: {}", format_yaml_scalar(updated, None)));
    }
    if let Some(ref tags) = edits.tags {
        lines.push(format!("tags: {}", format_yaml_flow_list(tags, None)));
    }
    if let Some(ref cats) = edits.categories {
        lines.push(format!("categories: {}", format_yaml_flow_list(cats, None)));
    }
    if let Some(draft) = edits.draft {
        lines.push(format!("draft: {draft}"));
    }
    for (k, v_opt) in &edits.extra {
        if let Some(v) = v_opt {
            lines.push(format!("{k}: {}", format_yaml_scalar(v, None)));
        }
    }

    if lines.is_empty() {
        return Ok(original_doc.to_string());
    }

    let mut out = String::new();
    out.push_str("---");
    out.push_str(eol);
    for line in lines {
        out.push_str(&line);
        out.push_str(eol);
    }
    out.push_str("---");
    out.push_str(eol);
    out.push_str(original_doc);
    Ok(out)
}

// =============================================================================
// YAML Surgical Patching
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteStyle {
    Plain,
    Single,
    Double,
}

struct YamlFieldEntry<'a> {
    key: String,
    key_range: Range<usize>,
    colon_pos: usize,
    val_node: &'a MarkedYaml<'a>,
    val_range: Range<usize>,
}

fn plan_yaml_patches(yaml: &str, eol: &str, edits: &FrontMatterEdits) -> Result<Vec<BytePatch>> {
    let docs = MarkedYaml::load_from_str(yaml).context("invalid YAML front matter")?;
    let mut entries: Vec<YamlFieldEntry<'_>> = Vec::new();

    if let Some(root) = docs.first()
        && let Some(map) = root.data.as_mapping()
    {
        for (k_node, v_node) in map {
            let Some(key) = yaml_scalar_as_key(&k_node.data) else {
                continue;
            };
            let k_start = line_col_to_byte(yaml, k_node.span.start.line(), k_node.span.start.col());
            let k_end = line_col_to_byte(yaml, k_node.span.end.line(), k_node.span.end.col());
            let colon_pos = find_colon_after_key(yaml, k_end).unwrap_or(k_end);
            let v_start = line_col_to_byte(yaml, v_node.span.start.line(), v_node.span.start.col());
            let v_end = line_col_to_byte(yaml, v_node.span.end.line(), v_node.span.end.col());
            entries.push(YamlFieldEntry {
                key,
                key_range: k_start..k_end,
                colon_pos,
                val_node: v_node,
                val_range: v_start..v_end,
            });
        }
    }

    let indent = detect_yaml_indent(&entries, yaml);
    let mut patches: Vec<BytePatch> = Vec::new();
    let mut appends: Vec<String> = Vec::new();

    // 1. title
    if let Some(ref new_title) = edits.title {
        if let Some(entry) = entries.iter().find(|e| e.key == "title") {
            let cur = yaml_node_as_nonbool_string(&entry.val_node.data);
            if cur.as_deref() != Some(new_title.as_str()) {
                patches.push(yaml_replace_scalar_patch(yaml, entry, new_title));
            }
        } else {
            appends.push(format!("{indent}title: {}", format_yaml_scalar(new_title, None)));
        }
    }

    // 2. date (aliases: date, pubDate, published [if non-bool], created)
    if let Some(ref new_date) = edits.date {
        let existing = entries.iter().find(|e| e.key == "date")
            .or_else(|| entries.iter().find(|e| e.key == "pubDate"))
            .or_else(|| {
                entries
                    .iter()
                    .find(|e| e.key == "published" && e.val_node.data.as_bool().is_none())
            })
            .or_else(|| entries.iter().find(|e| e.key == "created"));
        if let Some(entry) = existing {
            let cur = yaml_node_as_date_string(&entry.val_node.data);
            if cur.as_deref() != Some(new_date.trim()) {
                patches.push(yaml_replace_scalar_patch(yaml, entry, new_date));
            }
        } else {
            appends.push(format!("{indent}date: {}", format_yaml_scalar(new_date, None)));
        }
    }

    // 3. updated (aliases: updated, lastmod, modified)
    if let Some(ref new_updated) = edits.updated {
        let existing = entries.iter().find(|e| e.key == "updated")
            .or_else(|| entries.iter().find(|e| e.key == "lastmod"))
            .or_else(|| entries.iter().find(|e| e.key == "modified"));
        if let Some(entry) = existing {
            let cur = yaml_node_as_date_string(&entry.val_node.data);
            if cur.as_deref() != Some(new_updated.trim()) {
                patches.push(yaml_replace_scalar_patch(yaml, entry, new_updated));
            }
        } else {
            appends.push(format!(
                "{indent}updated: {}",
                format_yaml_scalar(new_updated, None)
            ));
        }
    }

    // 4. tags (aliases: tags, keywords)
    if let Some(ref new_tags) = edits.tags {
        let existing = entries
            .iter()
            .find(|e| e.key == "tags")
            .or_else(|| entries.iter().find(|e| e.key == "keywords"));
        if let Some(entry) = existing {
            let cur = yaml_node_as_string_list(&entry.val_node.data);
            if &cur != new_tags {
                patches.extend(yaml_replace_list_patches(yaml, eol, entry, new_tags));
            }
        } else {
            appends.push(format!("{indent}tags: {}", format_yaml_flow_list(new_tags, None)));
        }
    }

    // 5. categories (aliases: categories, category)
    if let Some(ref new_cats) = edits.categories {
        let existing = entries
            .iter()
            .find(|e| e.key == "categories")
            .or_else(|| entries.iter().find(|e| e.key == "category"));
        if let Some(entry) = existing {
            let cur = yaml_node_as_nested_string_list(&entry.val_node.data);
            if &cur != new_cats {
                patches.extend(yaml_replace_list_patches(yaml, eol, entry, new_cats));
            }
        } else {
            appends.push(format!(
                "{indent}categories: {}",
                format_yaml_flow_list(new_cats, None)
            ));
        }
    }

    // 6. draft (draft: bool, or published: !draft when published is bool)
    if let Some(new_draft) = edits.draft {
        if let Some(entry) = entries.iter().find(|e| e.key == "draft") {
            let cur = entry
                .val_node
                .data
                .as_bool()
                .or_else(|| entry.val_node.data.as_str().and_then(parse_bool_str));
            if cur != Some(new_draft) {
                let text = if new_draft { "true" } else { "false" };
                patches.push(yaml_replace_raw_token_patch(yaml, entry, text));
            }
        } else if let Some(entry) = entries
            .iter()
            .find(|e| e.key == "published" && e.val_node.data.as_bool().is_some())
        {
            let cur_pub = entry.val_node.data.as_bool().unwrap_or(true);
            let target_pub = !new_draft;
            if cur_pub != target_pub {
                let text = if target_pub { "true" } else { "false" };
                patches.push(yaml_replace_raw_token_patch(yaml, entry, text));
            }
        } else {
            appends.push(format!("{indent}draft: {new_draft}"));
        }
    }

    // 7. extra fields
    for (key, val_opt) in &edits.extra {
        if let Some(entry) = entries.iter().find(|e| &e.key == key) {
            match val_opt {
                Some(new_val) => {
                    let cur = yaml_node_display(yaml, entry.val_node);
                    if &cur != new_val {
                        patches.push(yaml_replace_scalar_patch(yaml, entry, new_val));
                    }
                }
                None => {
                    patches.push(yaml_remove_entry_patch(yaml, entry));
                }
            }
        } else if let Some(new_val) = val_opt {
            appends.push(format!("{indent}{key}: {}", format_yaml_scalar(new_val, None)));
        }
    }

    if !appends.is_empty() {
        let (insert_pos, needs_leading_eol) = compute_yaml_append_pos(yaml, &entries);
        let mut block = String::new();
        if needs_leading_eol {
            block.push_str(eol);
        }
        for line in appends {
            block.push_str(&line);
            block.push_str(eol);
        }
        patches.push(BytePatch {
            range: insert_pos..insert_pos,
            replacement: block,
        });
    }

    Ok(patches)
}

fn line_col_to_byte(input: &str, target_line: usize, target_col: usize) -> usize {
    if target_line <= 1 {
        let first_line_end = input.find('\n').unwrap_or(input.len());
        let first_line = input[..first_line_end].trim_end_matches('\r');
        return char_col_to_byte(first_line, target_col);
    }

    let mut offset = 0usize;
    for (current_line, line) in (1usize..).zip(input.split_inclusive('\n')) {
        if current_line == target_line {
            let line_no_eol = line.trim_end_matches(['\r', '\n']);
            return offset + char_col_to_byte(line_no_eol, target_col);
        }
        offset += line.len();
    }

    input.len()
}

fn char_col_to_byte(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(idx, _)| idx)
}

fn find_colon_after_key(yaml: &str, key_end: usize) -> Option<usize> {
    let rest = yaml.get(key_end..)?;
    let rel = rest.find(':')?;
    Some(key_end + rel)
}

fn detect_yaml_indent(entries: &[YamlFieldEntry<'_>], yaml: &str) -> String {
    if let Some(first) = entries.first() {
        let line_start = yaml[..first.key_range.start]
            .rfind('\n')
            .map_or(0, |p| p + 1);
        let prefix = &yaml[line_start..first.key_range.start];
        if prefix.bytes().all(|b| b == b' ' || b == b'\t') {
            return prefix.to_string();
        }
    }
    String::new()
}

fn compute_yaml_append_pos(yaml: &str, entries: &[YamlFieldEntry<'_>]) -> (usize, bool) {
    if let Some(last) = entries.last() {
        let content_end = yaml_entry_end_pos(yaml, last);
        // Advance past any inline comment to the end of that line (including its newline).
        let rest = &yaml[content_end..];
        if let Some(nl) = rest.find('\n') {
            return (content_end + nl + 1, false);
        }
        return (yaml.len(), !yaml.ends_with('\n'));
    }
    if yaml.is_empty() {
        (0, false)
    } else if yaml.ends_with('\n') {
        (yaml.len(), false)
    } else {
        (yaml.len(), true)
    }
}

fn yaml_entry_end_pos(yaml: &str, entry: &YamlFieldEntry<'_>) -> usize {
    if let Some(seq) = entry.val_node.data.as_vec()
        && let Some(last_item) = seq.last()
    {
        let start = line_col_to_byte(yaml, last_item.span.start.line(), last_item.span.start.col());
        let end = line_col_to_byte(yaml, last_item.span.end.line(), last_item.span.end.col());
        if matches!(yaml.as_bytes().get(entry.val_range.start), Some(b'[')) {
            return find_flow_closing_bracket(yaml, entry.val_range.start)
                .map_or(end, |p| p + 1);
        }
        let anchor = end.max(start).min(yaml.len());
        let line_start = yaml[..anchor].rfind('\n').map_or(0, |p| p + 1);
        let line_end = yaml[line_start..]
            .find('\n')
            .map_or(yaml.len(), |p| line_start + p);
        return line_end;
    }
    let val_span = refine_yaml_scalar_span(yaml, entry);
    val_span.end
}

fn refine_yaml_scalar_span(yaml: &str, entry: &YamlFieldEntry<'_>) -> Range<usize> {
    let colon_line_end = yaml[entry.colon_pos..]
        .find('\n')
        .map_or(yaml.len(), |p| entry.colon_pos + p);
    let colon_line_end_no_cr = yaml[..colon_line_end].trim_end_matches('\r').len();

    let v_start = entry.val_range.start;
    let v_end = entry.val_range.end;

    // Empty/null scalar on the key line (e.g. "tags:\n" or "tags: # comment\n").
    if matches!(entry.val_node.data, YamlData::Value(Scalar::Null))
        && (v_start >= v_end || v_start > colon_line_end)
    {
        let insert_at = entry.colon_pos + 1;
        return insert_at..insert_at;
    }

    if v_start >= yaml.len() {
        let insert_at = entry.colon_pos + 1;
        return insert_at..insert_at;
    }

    let first_byte = yaml.as_bytes()[v_start];
    if first_byte == b'"' {
        if let Some(close_pos) = find_double_quoted_end(yaml, v_start) {
            return v_start..(close_pos + 1);
        }
    } else if first_byte == b'\''
        && let Some(close_pos) = find_single_quoted_end(yaml, v_start)
    {
        return v_start..(close_pos + 1);
    }

    // Plain scalar: clamp to single line if single line, trim trailing spaces before # comment.
    let mut end = v_end.min(yaml.len());
    if entry.val_node.span.start.line() == entry.val_node.span.end.line() {
        end = end.min(colon_line_end_no_cr);
    }
    if end > v_start {
        let slice = &yaml[v_start..end];
        let trimmed_len = slice.trim_end_matches([' ', '\t']).len();
        end = v_start + trimmed_len;
    }
    if end <= v_start {
        let line_slice = &yaml[v_start..colon_line_end_no_cr];
        let mut scan = line_slice.len();
        if let Some(comment_rel) = find_yaml_inline_comment(line_slice) {
            scan = comment_rel;
        }
        let trimmed = line_slice[..scan].trim_end_matches([' ', '\t']).len();
        end = v_start + trimmed;
    }
    v_start..end
}

fn find_double_quoted_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_single_quoted_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            if bytes.get(i + 1) == Some(&b'\'') {
                i += 2;
                continue;
            }
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_yaml_inline_comment(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#' && (i == 0 || bytes[i - 1] == b' ' || bytes[i - 1] == b'\t') {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_flow_closing_bracket(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    if bytes.get(start) != Some(&b'[') {
        return None;
    }
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if let Some(end) = find_double_quoted_end(s, i) {
                    i = end + 1;
                    continue;
                }
            }
            b'\'' => {
                if let Some(end) = find_single_quoted_end(s, i) {
                    i = end + 1;
                    continue;
                }
            }
            b'[' => depth += 1,
            b']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn detect_yaml_quote_style(raw: &str) -> QuoteStyle {
    let t = raw.trim();
    if t.starts_with('\'') && t.ends_with('\'') && t.len() >= 2 {
        QuoteStyle::Single
    } else if t.starts_with('"') && t.ends_with('"') && t.len() >= 2 {
        QuoteStyle::Double
    } else {
        QuoteStyle::Plain
    }
}

fn yaml_replace_scalar_patch(yaml: &str, entry: &YamlFieldEntry<'_>, new_val: &str) -> BytePatch {
    let span = refine_yaml_scalar_span(yaml, entry);
    if span.start == span.end && span.start == entry.colon_pos + 1 {
        let rest_on_line = &yaml[span.start..];
        let first_non_ws = rest_on_line
            .bytes()
            .position(|b| b != b' ' && b != b'\t')
            .unwrap_or(rest_on_line.len());
        let ws_end = span.start + first_non_ws;
        let has_trailing_on_line = rest_on_line
            .as_bytes()
            .get(first_non_ws)
            .is_some_and(|&b| b != b'\n' && b != b'\r');
        let formatted = format_yaml_scalar(new_val, None);
        let replacement = if has_trailing_on_line {
            format!(" {formatted} ")
        } else {
            format!(" {formatted}")
        };
        return BytePatch {
            range: span.start..ws_end,
            replacement,
        };
    }

    let style = detect_yaml_quote_style(&yaml[span.clone()]);
    BytePatch {
        range: span,
        replacement: format_yaml_scalar(new_val, Some(style)),
    }
}

fn yaml_replace_raw_token_patch(yaml: &str, entry: &YamlFieldEntry<'_>, token: &str) -> BytePatch {
    let span = refine_yaml_scalar_span(yaml, entry);
    if span.start == span.end && span.start == entry.colon_pos + 1 {
        return BytePatch {
            range: span,
            replacement: format!(" {token}"),
        };
    }
    BytePatch {
        range: span,
        replacement: token.to_string(),
    }
}

fn yaml_replace_list_patches(
    yaml: &str,
    eol: &str,
    entry: &YamlFieldEntry<'_>,
    items: &[String],
) -> Vec<BytePatch> {
    let v_start = entry.val_range.start;
    let is_flow = v_start < yaml.len() && yaml.as_bytes()[v_start] == b'[';

    if is_flow {
        let close_pos = find_flow_closing_bracket(yaml, v_start)
            .map_or(entry.val_range.end.min(yaml.len()), |p| p + 1);
        let inner = &yaml[(v_start + 1)..close_pos.saturating_sub(1)];
        let elem_style = detect_flow_element_quote_style(inner);
        return vec![BytePatch {
            range: v_start..close_pos,
            replacement: format_yaml_flow_list(items, elem_style),
        }];
    }

    if let Some(seq) = entry.val_node.data.as_vec()
        && !seq.is_empty()
    {
        let first_item = &seq[0];
        let last_item = &seq[seq.len() - 1];

        let first_start =
            line_col_to_byte(yaml, first_item.span.start.line(), first_item.span.start.col());
        let first_line_start = yaml[..first_start].rfind('\n').map_or(0, |p| p + 1);

        // Determine indent before `-` on the first sequence item line.
        let dash_pos = yaml[first_line_start..]
            .find('-')
            .map_or(first_line_start, |p| first_line_start + p);
        let item_indent = &yaml[first_line_start..dash_pos];
        let elem_style = detect_block_sequence_item_quote_style(yaml, first_item);

        let last_start =
            line_col_to_byte(yaml, last_item.span.start.line(), last_item.span.start.col());
        let last_end = line_col_to_byte(yaml, last_item.span.end.line(), last_item.span.end.col());
        let anchor = last_end.max(last_start).min(yaml.len());
        // If saphyr put end at col 0 of the line AFTER the last item, walk back one line.
        let last_line_anchor = if last_item.span.end.col() == 0
            && last_item.span.end.line() > last_item.span.start.line()
            && anchor > 0
            && yaml.as_bytes()[anchor - 1] == b'\n'
        {
            anchor - 1
        } else {
            anchor
        };
        let last_line_end = yaml[last_line_anchor..]
            .find('\n')
            .map_or(yaml.len(), |p| last_line_anchor + p);
        let last_line_end_no_cr = yaml[..last_line_end].trim_end_matches('\r').len();

        if items.is_empty() {
            // Remove block item lines and put ` []` right after `key:`.
            let colon_next = entry.colon_pos + 1;
            let key_line_nl = yaml[colon_next..]
                .find('\n')
                .map_or(colon_next, |p| colon_next + p + 1);
            let mut del_end = last_line_end;
            if del_end < yaml.len() && yaml.as_bytes()[del_end] == b'\n' {
                del_end += 1;
            }
            let mut patches = Vec::new();
            let ws_after_colon = yaml[colon_next..]
                .bytes()
                .take_while(|&b| b == b' ' || b == b'\t')
                .count();
            let after_ws = colon_next + ws_after_colon;
            let has_comment = yaml[after_ws..].starts_with('#');
            let ins_text = if has_comment { " [] " } else { " []" };
            patches.push(BytePatch {
                range: colon_next..after_ws,
                replacement: ins_text.to_string(),
            });
            let block_remove_start = key_line_nl.min(first_line_start);
            if del_end > block_remove_start {
                patches.push(BytePatch {
                    range: block_remove_start..del_end,
                    replacement: String::new(),
                });
            }
            return patches;
        }

        let mut new_block = String::new();
        for (idx, item) in items.iter().enumerate() {
            if idx > 0 {
                new_block.push_str(eol);
            }
            new_block.push_str(item_indent);
            new_block.push_str("- ");
            new_block.push_str(&format_yaml_scalar(item, elem_style));
        }

        return vec![BytePatch {
            range: first_line_start..last_line_end_no_cr,
            replacement: new_block,
        }];
    }

    // Scalar string / empty / null sequence -> replace with flow list.
    let span = refine_yaml_scalar_span(yaml, entry);
    if span.start == span.end && span.start == entry.colon_pos + 1 {
        let rest_on_line = &yaml[span.start..];
        let ws = rest_on_line
            .bytes()
            .take_while(|&b| b == b' ' || b == b'\t')
            .count();
        let has_comment = rest_on_line[ws..].starts_with('#');
        let list_str = format_yaml_flow_list(items, None);
        let replacement = if has_comment {
            format!(" {list_str} ")
        } else {
            format!(" {list_str}")
        };
        return vec![BytePatch {
            range: span.start..(span.start + ws),
            replacement,
        }];
    }

    vec![BytePatch {
        range: span,
        replacement: format_yaml_flow_list(items, None),
    }]
}

fn yaml_remove_entry_patch(yaml: &str, entry: &YamlFieldEntry<'_>) -> BytePatch {
    let line_start = yaml[..entry.key_range.start]
        .rfind('\n')
        .map_or(0, |p| p + 1);
    let end = yaml_entry_end_pos(yaml, entry);
    let line_end = yaml[end..].find('\n').map_or(yaml.len(), |p| end + p + 1);
    BytePatch {
        range: line_start..line_end,
        replacement: String::new(),
    }
}

fn detect_flow_element_quote_style(inner: &str) -> Option<QuoteStyle> {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('\'') {
        Some(QuoteStyle::Single)
    } else if trimmed.starts_with('"') {
        Some(QuoteStyle::Double)
    } else {
        Some(QuoteStyle::Plain)
    }
}

fn detect_block_sequence_item_quote_style(yaml: &str, item: &MarkedYaml<'_>) -> Option<QuoteStyle> {
    let start = line_col_to_byte(yaml, item.span.start.line(), item.span.start.col());
    let rest = yaml.get(start..)?.trim_start();
    let after_dash = rest.strip_prefix('-').map(str::trim_start).unwrap_or(rest);
    if after_dash.starts_with('\'') {
        Some(QuoteStyle::Single)
    } else if after_dash.starts_with('"') {
        Some(QuoteStyle::Double)
    } else {
        Some(QuoteStyle::Plain)
    }
}

fn format_yaml_flow_list(items: &[String], preferred: Option<QuoteStyle>) -> String {
    let formatted: Vec<String> = items
        .iter()
        .map(|item| {
            let s = format_yaml_scalar(item, preferred);
            // Flow sequences cannot contain unquoted `,` or `[` or `]`.
            if !s.starts_with(['\'', '"']) && (item.contains(',') || item.contains('[') || item.contains(']')) {
                format_yaml_double_quoted(item)
            } else {
                s
            }
        })
        .collect();
    format!("[{}]", formatted.join(", "))
}

fn format_yaml_scalar(val: &str, preferred: Option<QuoteStyle>) -> String {
    match preferred {
        Some(QuoteStyle::Single) if !val.contains('\n') && !val.contains('\r') => {
            format!("'{}'", val.replace('\'', "''"))
        }
        Some(QuoteStyle::Double) => format_yaml_double_quoted(val),
        Some(QuoteStyle::Plain) | None => {
            if is_safe_yaml_plain_scalar(val) {
                val.to_string()
            } else {
                format_yaml_double_quoted(val)
            }
        }
        _ => format_yaml_double_quoted(val),
    }
}

fn format_yaml_double_quoted(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for ch in val.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn is_safe_yaml_plain_scalar(val: &str) -> bool {
    if val.is_empty() {
        return false;
    }
    if val.starts_with([' ', '\t']) || val.ends_with([' ', '\t']) {
        return false;
    }
    if val.contains(['\n', '\r', '\0']) {
        return false;
    }
    let first = val.as_bytes()[0];
    if matches!(
        first,
        b'-' | b'?'
            | b':'
            | b','
            | b'['
            | b']'
            | b'{'
            | b'}'
            | b'#'
            | b'&'
            | b'*'
            | b'!'
            | b'|'
            | b'>'
            | b'\''
            | b'"'
            | b'%'
            | b'@'
            | b'`'
    ) {
        return false;
    }
    if val.contains(": ") || val.contains(" #") || val.ends_with(':') {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "true" | "false" | "null" | "~" | "yes" | "no" | "on" | "off"
    ) {
        return false;
    }
    if val.parse::<i64>().is_ok() || val.parse::<f64>().is_ok() {
        return false;
    }
    true
}

// =============================================================================
// TOML Surgical Patching (via toml_edit::Document::parse spans)
// =============================================================================

fn plan_toml_patches(toml_str: &str, eol: &str, edits: &FrontMatterEdits) -> Result<Vec<BytePatch>> {
    let doc = Document::parse(toml_str).context("invalid TOML front matter")?;
    let mut patches: Vec<BytePatch> = Vec::new();
    let mut appends: Vec<String> = Vec::new();

    // 1. title
    if let Some(ref new_title) = edits.title {
        if let Some(item) = doc.get("title") {
            if toml_item_as_string(item).as_deref() != Some(new_title.as_str())
                && let Some(span) = item.span()
            {
                let quote = detect_toml_quote_style(&toml_str[span.clone()]);
                patches.push(BytePatch {
                    range: span,
                    replacement: format_toml_string(new_title, quote),
                });
            }
        } else {
            appends.push(format!("title = {}", format_toml_string(new_title, None)));
        }
    }

    // 2. date
    if let Some(ref new_date) = edits.date {
        let existing_key = ["date", "pubDate", "published", "created"]
            .into_iter()
            .find(|&k| match doc.get(k) {
                Some(item) => k != "published" || !item.is_bool(),
                None => false,
            });
        if let Some(key) = existing_key
            && let Some(item) = doc.get(key)
        {
            if toml_item_as_date_string(item).as_deref() != Some(new_date.trim())
                && let Some(span) = item.span()
            {
                let replacement = format_toml_date_preserving_style(&toml_str[span.clone()], new_date);
                patches.push(BytePatch {
                    range: span,
                    replacement,
                });
            }
        } else {
            appends.push(format!("date = {}", format_toml_date_preserving_style("", new_date)));
        }
    }

    // 3. updated
    if let Some(ref new_updated) = edits.updated {
        let existing_key = ["updated", "lastmod", "modified"]
            .into_iter()
            .find(|&k| doc.get(k).is_some());
        if let Some(key) = existing_key
            && let Some(item) = doc.get(key)
        {
            if toml_item_as_date_string(item).as_deref() != Some(new_updated.trim())
                && let Some(span) = item.span()
            {
                let replacement =
                    format_toml_date_preserving_style(&toml_str[span.clone()], new_updated);
                patches.push(BytePatch {
                    range: span,
                    replacement,
                });
            }
        } else {
            appends.push(format!(
                "updated = {}",
                format_toml_date_preserving_style("", new_updated)
            ));
        }
    }

    // 4. tags
    if let Some(ref new_tags) = edits.tags {
        let existing_key = ["tags", "keywords"]
            .into_iter()
            .find(|&k| doc.get(k).is_some());
        if let Some(key) = existing_key
            && let Some(item) = doc.get(key)
        {
            if &toml_item_as_string_list(item) != new_tags
                && let Some(span) = item.span()
            {
                let quote = detect_toml_array_quote_style(&toml_str[span.clone()]);
                patches.push(BytePatch {
                    range: span,
                    replacement: format_toml_array(new_tags, quote),
                });
            }
        } else {
            appends.push(format!("tags = {}", format_toml_array(new_tags, None)));
        }
    }

    // 5. categories
    if let Some(ref new_cats) = edits.categories {
        let existing_key = ["categories", "category"]
            .into_iter()
            .find(|&k| doc.get(k).is_some());
        if let Some(key) = existing_key
            && let Some(item) = doc.get(key)
        {
            if &toml_item_as_nested_list(item) != new_cats
                && let Some(span) = item.span()
            {
                let quote = detect_toml_array_quote_style(&toml_str[span.clone()]);
                patches.push(BytePatch {
                    range: span,
                    replacement: format_toml_array(new_cats, quote),
                });
            }
        } else {
            appends.push(format!("categories = {}", format_toml_array(new_cats, None)));
        }
    }

    // 6. draft
    if let Some(new_draft) = edits.draft {
        if let Some(item) = doc.get("draft") {
            let cur = item.as_bool().or_else(|| item.as_str().and_then(parse_bool_str));
            if cur != Some(new_draft)
                && let Some(span) = item.span()
            {
                patches.push(BytePatch {
                    range: span,
                    replacement: new_draft.to_string(),
                });
            }
        } else if let Some(item) = doc.get("published").filter(|i| i.is_bool()) {
            let cur_pub = item.as_bool().unwrap_or(true);
            let target_pub = !new_draft;
            if cur_pub != target_pub
                && let Some(span) = item.span()
            {
                patches.push(BytePatch {
                    range: span,
                    replacement: target_pub.to_string(),
                });
            }
        } else {
            appends.push(format!("draft = {new_draft}"));
        }
    }

    // 7. extra fields
    for (key, val_opt) in &edits.extra {
        if let Some(item) = doc.get(key) {
            match val_opt {
                Some(new_val) => {
                    if &toml_item_display(item) != new_val
                        && let Some(span) = item.span()
                    {
                        let quote = detect_toml_quote_style(&toml_str[span.clone()]);
                        patches.push(BytePatch {
                            range: span,
                            replacement: format_toml_string(new_val, quote),
                        });
                    }
                }
                None => {
                    if let Some(span) = item.span() {
                        let line_start = toml_str[..span.start].rfind('\n').map_or(0, |p| p + 1);
                        let line_end = toml_str[span.end..]
                            .find('\n')
                            .map_or(toml_str.len(), |p| span.end + p + 1);
                        patches.push(BytePatch {
                            range: line_start..line_end,
                            replacement: String::new(),
                        });
                    }
                }
            }
        } else if let Some(new_val) = val_opt {
            appends.push(format!("{key} = {}", format_toml_string(new_val, None)));
        }
    }

    if !appends.is_empty() {
        let (insert_pos, needs_leading_eol) = compute_toml_root_append_pos(toml_str, &doc);
        let mut block = String::new();
        if needs_leading_eol {
            block.push_str(eol);
        }
        for line in appends {
            block.push_str(&line);
            block.push_str(eol);
        }
        patches.push(BytePatch {
            range: insert_pos..insert_pos,
            replacement: block,
        });
    }

    Ok(patches)
}

fn compute_toml_root_append_pos(toml_str: &str, doc: &Document<&str>) -> (usize, bool) {
    // Insert root keys before any [table] or [[array_of_tables]] section.
    let mut last_root_kv_end: Option<usize> = None;
    let mut first_table_start: Option<usize> = None;

    for (_, item) in doc.iter() {
        match item {
            Item::Value(v) => {
                if let Some(span) = v.span() {
                    last_root_kv_end = Some(last_root_kv_end.map_or(span.end, |m| m.max(span.end)));
                }
            }
            Item::Table(t) if !t.is_dotted() => {
                if let Some(span) = t.span() {
                    first_table_start =
                        Some(first_table_start.map_or(span.start, |m| m.min(span.start)));
                }
            }
            Item::ArrayOfTables(aot) => {
                if let Some(span) = aot.span() {
                    first_table_start =
                        Some(first_table_start.map_or(span.start, |m| m.min(span.start)));
                }
            }
            _ => {}
        }
    }

    if let Some(end) = last_root_kv_end {
        let line_end = toml_str[end..]
            .find('\n')
            .map_or(toml_str.len(), |p| end + p + 1);
        return (line_end, line_end == toml_str.len() && !toml_str.ends_with('\n'));
    }

    if let Some(tbl_start) = first_table_start {
        let line_start = toml_str[..tbl_start].rfind('\n').map_or(0, |p| p + 1);
        return (line_start, false);
    }

    if toml_str.is_empty() {
        (0, false)
    } else if toml_str.ends_with('\n') {
        (toml_str.len(), false)
    } else {
        (toml_str.len(), true)
    }
}

fn detect_toml_quote_style(raw: &str) -> Option<QuoteStyle> {
    let t = raw.trim();
    if t.starts_with('\'') {
        Some(QuoteStyle::Single)
    } else if t.starts_with('"') {
        Some(QuoteStyle::Double)
    } else {
        None
    }
}

fn detect_toml_array_quote_style(raw: &str) -> Option<QuoteStyle> {
    let inner = raw.trim().strip_prefix('[')?.trim_start();
    if inner.starts_with('\'') {
        Some(QuoteStyle::Single)
    } else if inner.starts_with('"') {
        Some(QuoteStyle::Double)
    } else {
        None
    }
}

fn format_toml_string(val: &str, style: Option<QuoteStyle>) -> String {
    if style == Some(QuoteStyle::Single) && !val.contains(['\'', '\n', '\r']) {
        return format!("'{val}'");
    }
    let mut formatted = toml_edit::value(val);
    if let Some(v) = formatted.as_value_mut() {
        v.decor_mut().clear();
    }
    formatted.to_string()
}

fn format_toml_date_preserving_style(existing_raw: &str, new_date: &str) -> String {
    let style = detect_toml_quote_style(existing_raw);
    if style.is_none()
        && let Ok(dt) = new_date.trim().parse::<toml_edit::Datetime>()
    {
        return dt.to_string();
    }
    format_toml_string(new_date.trim(), style)
}

fn format_toml_array(items: &[String], style: Option<QuoteStyle>) -> String {
    let formatted: Vec<String> = items
        .iter()
        .map(|s| format_toml_string(s, style))
        .collect();
    format!("[{}]", formatted.join(", "))
}

// =============================================================================
// JSON Surgical Patching
// =============================================================================

struct JsonFieldSpan {
    key: String,
    key_start: usize,
    value_range: Range<usize>,
}

fn plan_json_patches(json_str: &str, eol: &str, edits: &FrontMatterEdits) -> Result<Vec<BytePatch>> {
    let parsed: serde_json::Value =
        serde_json::from_str(json_str).context("invalid JSON front matter")?;
    let Some(map) = parsed.as_object() else {
        bail!("JSON front matter must be an object");
    };

    let spans = scan_json_top_level_fields(json_str)?;
    let mut patches: Vec<BytePatch> = Vec::new();
    let mut appends: Vec<(String, serde_json::Value)> = Vec::new();

    // 1. title
    if let Some(ref new_title) = edits.title {
        if let Some(entry) = spans.iter().find(|e| e.key == "title") {
            let cur = map.get("title").and_then(json_value_as_nonbool_string);
            if cur.as_deref() != Some(new_title.as_str()) {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: serde_json::to_string(new_title)?,
                });
            }
        } else {
            appends.push(("title".to_string(), serde_json::Value::String(new_title.clone())));
        }
    }

    // 2. date
    if let Some(ref new_date) = edits.date {
        let existing = spans.iter().find(|e| e.key == "date")
            .or_else(|| spans.iter().find(|e| e.key == "pubDate"))
            .or_else(|| {
                spans
                    .iter()
                    .find(|e| e.key == "published" && !map.get("published").is_some_and(serde_json::Value::is_boolean))
            })
            .or_else(|| spans.iter().find(|e| e.key == "created"));
        if let Some(entry) = existing {
            let cur = map.get(&entry.key).and_then(json_value_as_date_string);
            if cur.as_deref() != Some(new_date.trim()) {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: serde_json::to_string(new_date)?,
                });
            }
        } else {
            appends.push(("date".to_string(), serde_json::Value::String(new_date.clone())));
        }
    }

    // 3. updated
    if let Some(ref new_updated) = edits.updated {
        let existing = spans.iter().find(|e| e.key == "updated")
            .or_else(|| spans.iter().find(|e| e.key == "lastmod"))
            .or_else(|| spans.iter().find(|e| e.key == "modified"));
        if let Some(entry) = existing {
            let cur = map.get(&entry.key).and_then(json_value_as_date_string);
            if cur.as_deref() != Some(new_updated.trim()) {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: serde_json::to_string(new_updated)?,
                });
            }
        } else {
            appends.push((
                "updated".to_string(),
                serde_json::Value::String(new_updated.clone()),
            ));
        }
    }

    // 4. tags
    if let Some(ref new_tags) = edits.tags {
        let existing = spans
            .iter()
            .find(|e| e.key == "tags")
            .or_else(|| spans.iter().find(|e| e.key == "keywords"));
        if let Some(entry) = existing {
            let cur = map
                .get(&entry.key)
                .map(json_value_as_string_list)
                .unwrap_or_default();
            if &cur != new_tags {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: serde_json::to_string(new_tags)?,
                });
            }
        } else {
            appends.push((
                "tags".to_string(),
                serde_json::Value::Array(
                    new_tags
                        .iter()
                        .map(|s| serde_json::Value::String(s.clone()))
                        .collect(),
                ),
            ));
        }
    }

    // 5. categories
    if let Some(ref new_cats) = edits.categories {
        let existing = spans
            .iter()
            .find(|e| e.key == "categories")
            .or_else(|| spans.iter().find(|e| e.key == "category"));
        if let Some(entry) = existing {
            let cur = map
                .get(&entry.key)
                .map(json_value_as_nested_list)
                .unwrap_or_default();
            if &cur != new_cats {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: serde_json::to_string(new_cats)?,
                });
            }
        } else {
            appends.push((
                "categories".to_string(),
                serde_json::Value::Array(
                    new_cats
                        .iter()
                        .map(|s| serde_json::Value::String(s.clone()))
                        .collect(),
                ),
            ));
        }
    }

    // 6. draft
    if let Some(new_draft) = edits.draft {
        if let Some(entry) = spans.iter().find(|e| e.key == "draft") {
            let cur = map.get("draft").and_then(|v| {
                v.as_bool()
                    .or_else(|| v.as_str().and_then(parse_bool_str))
            });
            if cur != Some(new_draft) {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: new_draft.to_string(),
                });
            }
        } else if let Some(entry) = spans
            .iter()
            .find(|e| e.key == "published" && map.get("published").is_some_and(serde_json::Value::is_boolean))
        {
            let cur_pub = map
                .get("published")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let target_pub = !new_draft;
            if cur_pub != target_pub {
                patches.push(BytePatch {
                    range: entry.value_range.clone(),
                    replacement: target_pub.to_string(),
                });
            }
        } else {
            appends.push(("draft".to_string(), serde_json::Value::Bool(new_draft)));
        }
    }

    // 7. extra fields
    for (key, val_opt) in &edits.extra {
        if let Some(entry) = spans.iter().find(|e| &e.key == key) {
            if let Some(new_val) = val_opt {
                let cur = map.get(key).map(json_value_display).unwrap_or_default();
                if &cur != new_val {
                    patches.push(BytePatch {
                        range: entry.value_range.clone(),
                        replacement: serde_json::to_string(new_val)?,
                    });
                }
            }
        } else if let Some(new_val) = val_opt {
            appends.push((key.clone(), serde_json::Value::String(new_val.clone())));
        }
    }

    if !appends.is_empty() {
        let multiline = json_str.contains('\n');
        let indent = detect_json_indent(json_str, &spans);
        if let Some(last) = spans.last() {
            let insert_pos = last.value_range.end;
            let mut text = String::new();
            for (k, v) in appends {
                let k_json = serde_json::to_string(&k)?;
                let v_json = serde_json::to_string(&v)?;
                if multiline {
                    text.push(',');
                    text.push_str(eol);
                    text.push_str(&indent);
                    text.push_str(&k_json);
                    text.push_str(": ");
                    text.push_str(&v_json);
                } else {
                    text.push_str(", ");
                    text.push_str(&k_json);
                    text.push_str(": ");
                    text.push_str(&v_json);
                }
            }
            patches.push(BytePatch {
                range: insert_pos..insert_pos,
                replacement: text,
            });
        } else {
            let close_pos = json_str.rfind('}').unwrap_or(json_str.len());
            let mut text = String::new();
            for (idx, (k, v)) in appends.into_iter().enumerate() {
                let k_json = serde_json::to_string(&k)?;
                let v_json = serde_json::to_string(&v)?;
                if multiline {
                    if idx > 0 {
                        text.push(',');
                    }
                    text.push_str(eol);
                    text.push_str("  ");
                    text.push_str(&k_json);
                    text.push_str(": ");
                    text.push_str(&v_json);
                } else {
                    if idx > 0 {
                        text.push_str(", ");
                    }
                    text.push_str(&k_json);
                    text.push_str(": ");
                    text.push_str(&v_json);
                }
            }
            if multiline {
                text.push_str(eol);
            }
            patches.push(BytePatch {
                range: close_pos..close_pos,
                replacement: text,
            });
        }
    }

    Ok(patches)
}

fn detect_json_indent(json_str: &str, spans: &[JsonFieldSpan]) -> String {
    if let Some(first) = spans.first() {
        let line_start = json_str[..first.key_start]
            .rfind('\n')
            .map_or(0, |p| p + 1);
        let prefix = &json_str[line_start..first.key_start];
        if prefix.bytes().all(|b| b == b' ' || b == b'\t') {
            return prefix.to_string();
        }
    }
    "  ".to_string()
}

fn scan_json_top_level_fields(json_str: &str) -> Result<Vec<JsonFieldSpan>> {
    let bytes = json_str.as_bytes();
    let mut i = skip_json_ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        bail!("expected JSON object");
    }
    i += 1;

    let mut fields = Vec::new();
    loop {
        i = skip_json_ws(bytes, i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'}' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] != b'"' {
            bail!("expected JSON key string at byte {i}");
        }
        let key_start = i;
        let key_end = scan_json_string_end(bytes, i)?;
        let key: String = serde_json::from_str(&json_str[key_start..key_end])?;
        i = skip_json_ws(bytes, key_end);
        if bytes.get(i) != Some(&b':') {
            bail!("expected ':' after JSON key at byte {i}");
        }
        i = skip_json_ws(bytes, i + 1);
        let val_start = i;
        let val_end = scan_json_value_end(bytes, i)?;
        fields.push(JsonFieldSpan {
            key,
            key_start,
            value_range: val_start..val_end,
        });
        i = val_end;
    }

    Ok(fields)
}

fn skip_json_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn scan_json_string_end(bytes: &[u8], start: usize) -> Result<usize> {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return Ok(i + 1);
        }
        i += 1;
    }
    bail!("unterminated JSON string")
}

fn scan_json_value_end(bytes: &[u8], start: usize) -> Result<usize> {
    let first = *bytes.get(start).context("unexpected EOF in JSON value")?;
    match first {
        b'"' => scan_json_string_end(bytes, start),
        b'{' | b'[' => {
            let mut depth = 0usize;
            let mut i = start;
            while i < bytes.len() {
                match bytes[i] {
                    b'"' => {
                        i = scan_json_string_end(bytes, i)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            return Ok(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            bail!("unterminated JSON container")
        }
        _ => {
            let mut i = start;
            while i < bytes.len()
                && !matches!(bytes[i], b',' | b'}' | b']')
                && !bytes[i].is_ascii_whitespace()
            {
                i += 1;
            }
            Ok(i)
        }
    }
}

// =============================================================================
// New Article Scaffolding
// =============================================================================

/// Scaffolds a new article from recent documents (inferring format, field names,
/// date formatting, unrecognized static fields, and draft convention).
pub fn scaffold_new_article(recent_docs: &[&str], title: &str, now_str: &str) -> NewArticleDraft {
    scaffold_new_article_with_filenames(
        &recent_docs
            .iter()
            .map(|doc| (*doc, None))
            .collect::<Vec<_>>(),
        title,
        now_str,
    )
}

/// Extended scaffolding helper that also accepts recent filenames to infer the
/// `YYYY-MM-DD-title.md` vs `title.md` filename convention.
pub fn scaffold_new_article_with_filenames(
    recent_docs: &[(&str, Option<&str>)],
    title: &str,
    now_str: &str,
) -> NewArticleDraft {
    let convention = infer_filename_convention(recent_docs);
    let filename = build_article_filename(title, now_str, convention);

    let template_doc = recent_docs
        .iter()
        .find_map(|(doc, _)| split_front_matter(doc).map(|fm| (*doc, fm)));

    let Some((doc_text, fm_span)) = template_doc else {
        let formatted_date = now_str.trim();
        let content = format!(
            "---\ntitle: {}\ndate: {}\ntags: []\ndraft: true\n---\n",
            format_yaml_scalar(title, None),
            format_yaml_scalar(formatted_date, None),
        );
        return NewArticleDraft {
            filename,
            content,
            format: FrontMatterFormat::Yaml,
        };
    };

    let meta = extract_meta_from_doc(doc_text);
    let eol = fm_span.line_ending.as_str();
    let formatted_date = adapt_date_format(meta.date.as_deref(), now_str);
    let inner = &doc_text[fm_span.content_range.clone()];

    let content = match fm_span.format {
        FrontMatterFormat::Yaml => {
            scaffold_yaml_from_template(inner, eol, fm_span.implicit_opening, title, &formatted_date)
        }
        FrontMatterFormat::Toml => scaffold_toml_from_template(inner, eol, title, &formatted_date),
        FrontMatterFormat::Json => scaffold_json_from_template(inner, eol, title, &formatted_date),
    };

    NewArticleDraft {
        filename,
        content,
        format: fm_span.format,
    }
}

fn infer_filename_convention(recent_docs: &[(&str, Option<&str>)]) -> FilenameConvention {
    let mut dated = 0usize;
    let mut undated = 0usize;
    for (_, fname_opt) in recent_docs {
        if let Some(fname) = fname_opt {
            if extract_filename_date_prefix(fname).is_some() {
                dated += 1;
            } else {
                undated += 1;
            }
        }
    }
    if undated > dated {
        FilenameConvention::TitleOnly
    } else {
        FilenameConvention::DatePrefixed
    }
}

fn build_article_filename(title: &str, now_str: &str, convention: FilenameConvention) -> String {
    let sanitized = sanitize_filename_stem(title);
    match convention {
        FilenameConvention::TitleOnly => format!("{sanitized}.md"),
        FilenameConvention::DatePrefixed => {
            if let Some(date_prefix) = extract_date_ymd(now_str) {
                format!("{date_prefix}-{sanitized}.md")
            } else {
                format!("{sanitized}.md")
            }
        }
    }
}

pub fn sanitize_filename_stem(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.trim().chars() {
        let unsafe_char = ch.is_whitespace()
            || ch.is_control()
            || matches!(
                ch,
                '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '#'
            );
        if unsafe_char {
            if !prev_dash && !out.is_empty() {
                out.push('-');
                prev_dash = true;
            }
        } else {
            out.push(ch);
            prev_dash = ch == '-';
        }
    }
    let trimmed = out.trim_matches(['-', '.']).to_string();
    if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed
    }
}

fn extract_date_ymd(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.len() >= 10 {
        let p = &t.as_bytes()[..10];
        if p[0..4].iter().all(u8::is_ascii_digit)
            && p[4] == b'-'
            && p[5..7].iter().all(u8::is_ascii_digit)
            && p[7] == b'-'
            && p[8..10].iter().all(u8::is_ascii_digit)
        {
            return Some(&t[..10]);
        }
    }
    None
}

fn adapt_date_format(sample_date: Option<&str>, now_str: &str) -> String {
    let now_trimmed = now_str.trim();
    let Some(sample) = sample_date.map(str::trim) else {
        return now_trimmed.to_string();
    };
    if sample.len() == 10
        && extract_date_ymd(sample).is_some()
        && let Some(ymd) = extract_date_ymd(now_trimmed)
    {
        return ymd.to_string();
    }
    if sample.len() == 19
        && sample.as_bytes().get(10) == Some(&b' ')
        && now_trimmed.len() >= 19
        && now_trimmed.as_bytes().get(10) == Some(&b'T')
    {
        return format!("{} {}", &now_trimmed[..10], &now_trimmed[11..19]);
    }
    now_trimmed.to_string()
}

fn scaffold_yaml_from_template(
    template_yaml: &str,
    eol: &str,
    implicit_opening: bool,
    title: &str,
    date_str: &str,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut saw_title = false;
    let mut saw_date = false;

    if let Ok(docs) = MarkedYaml::load_from_str(template_yaml)
        && let Some(root) = docs.first()
        && let Some(map) = root.data.as_mapping()
    {
        for (k_node, v_node) in map {
            let Some(key) = yaml_scalar_as_key(&k_node.data) else {
                continue;
            };
            match key.as_str() {
                "title" => {
                    saw_title = true;
                    lines.push(format!("title: {}", format_yaml_scalar(title, None)));
                }
                "date" | "pubDate" | "created" => {
                    saw_date = true;
                    lines.push(format!("{key}: {}", format_yaml_scalar(date_str, None)));
                }
                "published" => {
                    if v_node.data.as_bool().is_some() {
                        lines.push("published: false".to_string());
                    } else {
                        saw_date = true;
                        lines.push(format!("published: {}", format_yaml_scalar(date_str, None)));
                    }
                }
                "updated" | "lastmod" | "modified" => {}
                "tags" | "keywords" | "categories" | "category" => {
                    lines.push(format!("{key}: []"));
                }
                "draft" => {
                    lines.push("draft: true".to_string());
                }
                _ => {
                    let start = line_col_to_byte(
                        template_yaml,
                        v_node.span.start.line(),
                        v_node.span.start.col(),
                    );
                    let end = line_col_to_byte(
                        template_yaml,
                        v_node.span.end.line(),
                        v_node.span.end.col(),
                    );
                    let val_raw = if start < end && end <= template_yaml.len() {
                        template_yaml[start..end].trim().to_string()
                    } else {
                        format_yaml_scalar(&yaml_node_display(template_yaml, v_node), None)
                    };
                    if val_raw.contains('\n') {
                        lines.push(format!("{key}:"));
                        for sub in val_raw.lines() {
                            let trimmed = sub.trim_start();
                            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                                lines.push(format!("  {trimmed}"));
                            }
                        }
                    } else {
                        lines.push(format!("{key}: {val_raw}"));
                    }
                }
            }
        }
    }

    if !saw_title {
        lines.insert(0, format!("title: {}", format_yaml_scalar(title, None)));
    }
    if !saw_date {
        lines.push(format!("date: {}", format_yaml_scalar(date_str, None)));
    }

    let mut out = String::new();
    if !implicit_opening {
        out.push_str("---");
        out.push_str(eol);
    }
    for line in lines {
        out.push_str(&line);
        out.push_str(eol);
    }
    out.push_str("---");
    out.push_str(eol);
    out
}

fn scaffold_toml_from_template(
    template_toml: &str,
    eol: &str,
    title: &str,
    date_str: &str,
) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut saw_title = false;
    let mut saw_date = false;

    if let Ok(doc) = Document::parse(template_toml) {
        for (key, item) in doc.iter() {
            match key {
                "title" => {
                    saw_title = true;
                    lines.push(format!("title = {}", format_toml_string(title, None)));
                }
                "date" | "pubDate" | "created" => {
                    saw_date = true;
                    let raw = item.span().map_or("", |s| &template_toml[s]);
                    lines.push(format!(
                        "{key} = {}",
                        format_toml_date_preserving_style(raw, date_str)
                    ));
                }
                "published" => {
                    if item.is_bool() {
                        lines.push("published = false".to_string());
                    } else {
                        saw_date = true;
                        let raw = item.span().map_or("", |s| &template_toml[s]);
                        lines.push(format!(
                            "published = {}",
                            format_toml_date_preserving_style(raw, date_str)
                        ));
                    }
                }
                "updated" | "lastmod" | "modified" => {}
                "tags" | "keywords" | "categories" | "category" => {
                    lines.push(format!("{key} = []"));
                }
                "draft" => {
                    lines.push("draft = true".to_string());
                }
                _ => {
                    if let Some(span) = item.span() {
                        let raw = template_toml[span].trim();
                        if !item.is_table() {
                            lines.push(format!("{key} = {raw}"));
                        }
                    }
                }
            }
        }
    }

    if !saw_title {
        lines.insert(0, format!("title = {}", format_toml_string(title, None)));
    }
    if !saw_date {
        lines.push(format!(
            "date = {}",
            format_toml_date_preserving_style("", date_str)
        ));
    }

    let mut out = String::new();
    out.push_str("+++");
    out.push_str(eol);
    for line in lines {
        out.push_str(&line);
        out.push_str(eol);
    }
    out.push_str("+++");
    out.push_str(eol);
    out
}

fn scaffold_json_from_template(
    template_json: &str,
    eol: &str,
    title: &str,
    date_str: &str,
) -> String {
    let mut obj = serde_json::Map::new();
    let mut saw_title = false;
    let mut saw_date = false;

    if let Ok(serde_json::Value::Object(map)) =
        serde_json::from_str::<serde_json::Value>(template_json)
    {
        for (k, v) in map {
            match k.as_str() {
                "title" => {
                    saw_title = true;
                    obj.insert(k, serde_json::Value::String(title.to_string()));
                }
                "date" | "pubDate" | "created" => {
                    saw_date = true;
                    obj.insert(k, serde_json::Value::String(date_str.to_string()));
                }
                "published" => {
                    if v.is_boolean() {
                        obj.insert(k, serde_json::Value::Bool(false));
                    } else {
                        saw_date = true;
                        obj.insert(k, serde_json::Value::String(date_str.to_string()));
                    }
                }
                "updated" | "lastmod" | "modified" => {}
                "tags" | "keywords" | "categories" | "category" => {
                    obj.insert(k, serde_json::Value::Array(Vec::new()));
                }
                "draft" => {
                    obj.insert(k, serde_json::Value::Bool(true));
                }
                _ => {
                    obj.insert(k, v);
                }
            }
        }
    }

    if !saw_title {
        let mut next = serde_json::Map::new();
        next.insert(
            "title".to_string(),
            serde_json::Value::String(title.to_string()),
        );
        for (k, v) in obj {
            next.insert(k, v);
        }
        obj = next;
    }
    if !saw_date {
        obj.insert(
            "date".to_string(),
            serde_json::Value::String(date_str.to_string()),
        );
    }

    let rendered = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
        .unwrap_or_else(|_| "{}".to_string());
    let mut out = if eol == "\r\n" {
        rendered.replace('\n', "\r\n")
    } else {
        rendered
    };
    out.push_str(eol);
    out
}

#[allow(dead_code)]
fn _assert_recognized_keys_used() -> usize {
    RECOGNIZED_KEYS.len() + if is_recognized_key("title") { 1 } else { 0 }
}
