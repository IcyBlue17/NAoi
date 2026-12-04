use std::ops::Range;

use serde::{Deserialize, Serialize};
use similar::{Algorithm, DiffOp, capture_diff_slices, get_diff_ratio};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffChangeKind {
    Equal,
    Added,
    Deleted,
    Modified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum InlineDiffKind {
    Equal,
    Deleted,
    Inserted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InlineDiffSpan {
    pub kind: InlineDiffKind,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParagraphDiff {
    pub kind: DiffChangeKind,
    pub old_text: Option<String>,
    pub new_text: Option<String>,
    pub old_byte_range: Option<Range<usize>>,
    pub new_byte_range: Option<Range<usize>>,
    pub inline_spans: Vec<InlineDiffSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum GutterHunkKind {
    Added,
    Modified,
    Deleted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GutterHunk {
    pub kind: GutterHunkKind,
    /// 1-based half-open line range in base text.
    pub old_lines: Range<usize>,
    /// 1-based half-open line range in current text.
    pub new_lines: Range<usize>,
    /// Original base text for the hunk (empty for Added).
    pub old_text: String,
    /// Current text for the hunk (empty for Deleted).
    pub new_text: String,
}

impl GutterHunk {
    /// Returns the 1-based line number where this hunk is anchored in the current document.
    pub fn anchor_line(&self) -> usize {
        self.new_lines.start
    }
}

#[derive(Debug, Clone)]
struct BlockSlice<'a> {
    range: Range<usize>,
    text: &'a str,
}

/// Splits Markdown text into paragraphs/blocks for semantic comparison while keeping
/// fenced code blocks and display math blocks intact.
fn split_markdown_blocks(md: &str) -> Vec<BlockSlice<'_>> {
    let mut blocks = Vec::new();
    let lines = line_spans(md);

    let mut cur_start: Option<usize> = None;
    let mut cur_end: usize = 0;
    let mut in_fence: Option<(u8, usize)> = None;
    let mut in_math_block = false;

    for (line_range, line_text) in lines {
        let trimmed_eol = line_text.trim_end_matches(['\r', '\n']);
        let trimmed = trimmed_eol.trim_start();

        if let Some((fence_ch, fence_len)) = in_fence {
            cur_end = line_range.start + trimmed_eol.len();
            if is_closing_fence(trimmed_eol, fence_ch, fence_len) {
                in_fence = None;
                if let Some(start) = cur_start.take() {
                    blocks.push(BlockSlice {
                        range: start..cur_end,
                        text: &md[start..cur_end],
                    });
                }
            }
            continue;
        }

        if in_math_block {
            cur_end = line_range.start + trimmed_eol.len();
            if trimmed.trim_end() == "$$" || (trimmed_eol.trim_end().ends_with("$$") && trimmed != "$$") {
                in_math_block = false;
                if let Some(start) = cur_start.take() {
                    blocks.push(BlockSlice {
                        range: start..cur_end,
                        text: &md[start..cur_end],
                    });
                }
            }
            continue;
        }

        if trimmed_eol.trim().is_empty() {
            if let Some(start) = cur_start.take() {
                blocks.push(BlockSlice {
                    range: start..cur_end,
                    text: &md[start..cur_end],
                });
            }
            continue;
        }

        if let Some((fence_ch, fence_len)) = detect_opening_fence(trimmed_eol) {
            if let Some(start) = cur_start.take() {
                blocks.push(BlockSlice {
                    range: start..cur_end,
                    text: &md[start..cur_end],
                });
            }
            in_fence = Some((fence_ch, fence_len));
            cur_start = Some(line_range.start);
            cur_end = line_range.start + trimmed_eol.len();
            continue;
        }

        if trimmed == "$$" || (trimmed.starts_with("$$") && !trimmed[2..].contains("$$")) {
            if let Some(start) = cur_start.take() {
                blocks.push(BlockSlice {
                    range: start..cur_end,
                    text: &md[start..cur_end],
                });
            }
            in_math_block = true;
            cur_start = Some(line_range.start);
            cur_end = line_range.start + trimmed_eol.len();
            continue;
        }

        if is_atx_heading_or_rule(trimmed_eol) {
            if let Some(start) = cur_start.take() {
                blocks.push(BlockSlice {
                    range: start..cur_end,
                    text: &md[start..cur_end],
                });
            }
            let end = line_range.start + trimmed_eol.len();
            blocks.push(BlockSlice {
                range: line_range.start..end,
                text: &md[line_range.start..end],
            });
            continue;
        }

        if cur_start.is_none() {
            cur_start = Some(line_range.start);
        }
        cur_end = line_range.start + trimmed_eol.len();
    }

    if let Some(start) = cur_start {
        blocks.push(BlockSlice {
            range: start..cur_end,
            text: &md[start..cur_end],
        });
    }

    blocks
}

fn detect_opening_fence(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && spaces < 3 && bytes[spaces] == b' ' {
        spaces += 1;
    }
    let rest = &bytes[spaces..];
    let first = *rest.first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = rest.iter().take_while(|&&b| b == first).count();
    if count < 3 {
        return None;
    }
    if first == b'`' && rest[count..].contains(&b'`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &str, fence_ch: u8, min_len: usize) -> bool {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && spaces < 3 && bytes[spaces] == b' ' {
        spaces += 1;
    }
    let rest = &bytes[spaces..];
    let count = rest.iter().take_while(|&&b| b == fence_ch).count();
    count >= min_len && rest[count..].iter().all(|b| *b == b' ' || *b == b'\t')
}

fn is_atx_heading_or_rule(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut spaces = 0usize;
    while spaces < bytes.len() && spaces < 3 && bytes[spaces] == b' ' {
        spaces += 1;
    }
    let rest = &line[spaces..];
    if rest.starts_with('#') {
        let hashes = rest.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &rest.as_bytes()[hashes..];
            if after.is_empty() || after[0] == b' ' || after[0] == b'\t' {
                return true;
            }
        }
    }
    let trimmed = rest.trim();
    if trimmed.len() >= 3 {
        let mut non_space_char: Option<char> = None;
        let mut count = 0usize;
        let mut valid = true;
        for ch in trimmed.chars() {
            if ch == ' ' || ch == '\t' {
                continue;
            }
            if ch == '-' || ch == '*' || ch == '_' {
                if let Some(prev) = non_space_char {
                    if prev != ch {
                        valid = false;
                        break;
                    }
                } else {
                    non_space_char = Some(ch);
                }
                count += 1;
            } else {
                valid = false;
                break;
            }
        }
        if valid && count >= 3 {
            return true;
        }
    }
    false
}

/// Computes a paragraph-level diff between `old_md` and `new_md`, including inline
/// word and CJK-grapheme spans for modified paragraphs.
pub fn diff_paragraphs(old_md: &str, new_md: &str) -> Vec<ParagraphDiff> {
    let old_blocks = split_markdown_blocks(old_md);
    let new_blocks = split_markdown_blocks(new_md);

    let old_texts: Vec<&str> = old_blocks.iter().map(|b| b.text).collect();
    let new_texts: Vec<&str> = new_blocks.iter().map(|b| b.text).collect();

    let ops = capture_diff_slices(Algorithm::Myers, &old_texts, &new_texts);
    let mut out = Vec::new();

    for op in ops {
        match op {
            DiffOp::Equal {
                old_index,
                new_index,
                len,
            } => {
                for offset in 0..len {
                    let old_blk = &old_blocks[old_index + offset];
                    let new_blk = &new_blocks[new_index + offset];
                    out.push(ParagraphDiff {
                        kind: DiffChangeKind::Equal,
                        old_text: Some(old_blk.text.to_string()),
                        new_text: Some(new_blk.text.to_string()),
                        old_byte_range: Some(old_blk.range.clone()),
                        new_byte_range: Some(new_blk.range.clone()),
                        inline_spans: Vec::new(),
                    });
                }
            }
            DiffOp::Delete {
                old_index,
                old_len,
                ..
            } => {
                for offset in 0..old_len {
                    let old_blk = &old_blocks[old_index + offset];
                    out.push(ParagraphDiff {
                        kind: DiffChangeKind::Deleted,
                        old_text: Some(old_blk.text.to_string()),
                        new_text: None,
                        old_byte_range: Some(old_blk.range.clone()),
                        new_byte_range: None,
                        inline_spans: vec![InlineDiffSpan {
                            kind: InlineDiffKind::Deleted,
                            text: old_blk.text.to_string(),
                        }],
                    });
                }
            }
            DiffOp::Insert {
                new_index,
                new_len,
                ..
            } => {
                for offset in 0..new_len {
                    let new_blk = &new_blocks[new_index + offset];
                    out.push(ParagraphDiff {
                        kind: DiffChangeKind::Added,
                        old_text: None,
                        new_text: Some(new_blk.text.to_string()),
                        old_byte_range: None,
                        new_byte_range: Some(new_blk.range.clone()),
                        inline_spans: vec![InlineDiffSpan {
                            kind: InlineDiffKind::Inserted,
                            text: new_blk.text.to_string(),
                        }],
                    });
                }
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                emit_replace_blocks(
                    &old_blocks[old_index..old_index + old_len],
                    &new_blocks[new_index..new_index + new_len],
                    &mut out,
                );
            }
        }
    }

    out
}

fn emit_replace_blocks(
    old_slice: &[BlockSlice<'_>],
    new_slice: &[BlockSlice<'_>],
    out: &mut Vec<ParagraphDiff>,
) {
    if old_slice.len() == 1 && new_slice.len() == 1 {
        let old_blk = &old_slice[0];
        let new_blk = &new_slice[0];
        let old_non_ws: Vec<&str> = tokenize_words_and_cjk(old_blk.text)
            .into_iter()
            .filter(|t| !t.trim().is_empty())
            .collect();
        let new_non_ws: Vec<&str> = tokenize_words_and_cjk(new_blk.text)
            .into_iter()
            .filter(|t| !t.trim().is_empty())
            .collect();
        let ops = capture_diff_slices(Algorithm::Myers, &old_non_ws, &new_non_ws);
        let ratio = get_diff_ratio(&ops, old_non_ws.len(), new_non_ws.len());
        if ratio < 0.30 {
            out.push(ParagraphDiff {
                kind: DiffChangeKind::Deleted,
                old_text: Some(old_blk.text.to_string()),
                new_text: None,
                old_byte_range: Some(old_blk.range.clone()),
                new_byte_range: None,
                inline_spans: vec![InlineDiffSpan {
                    kind: InlineDiffKind::Deleted,
                    text: old_blk.text.to_string(),
                }],
            });
            out.push(ParagraphDiff {
                kind: DiffChangeKind::Added,
                old_text: None,
                new_text: Some(new_blk.text.to_string()),
                old_byte_range: None,
                new_byte_range: Some(new_blk.range.clone()),
                inline_spans: vec![InlineDiffSpan {
                    kind: InlineDiffKind::Inserted,
                    text: new_blk.text.to_string(),
                }],
            });
        } else {
            out.push(ParagraphDiff {
                kind: DiffChangeKind::Modified,
                old_text: Some(old_blk.text.to_string()),
                new_text: Some(new_blk.text.to_string()),
                old_byte_range: Some(old_blk.range.clone()),
                new_byte_range: Some(new_blk.range.clone()),
                inline_spans: diff_inline_tokens(old_blk.text, new_blk.text),
            });
        }
        return;
    }

    // Order-preserving alignment by token similarity when block counts differ.
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut old_cursor = 0usize;
    let mut new_cursor = 0usize;

    while old_cursor < old_slice.len() && new_cursor < new_slice.len() {
        if old_slice.len() - old_cursor == new_slice.len() - new_cursor {
            pairs.push((old_cursor, new_cursor));
            old_cursor += 1;
            new_cursor += 1;
            continue;
        }

        let old_toks = tokenize_words_and_cjk(old_slice[old_cursor].text);
        let new_toks = tokenize_words_and_cjk(new_slice[new_cursor].text);
        let direct_ops = capture_diff_slices(Algorithm::Myers, &old_toks, &new_toks);
        let direct_ratio = get_diff_ratio(&direct_ops, old_toks.len(), new_toks.len());

        if old_slice.len() - old_cursor < new_slice.len() - new_cursor {
            // Check if a later new block matches `old_cursor` significantly better.
            let mut best_j = new_cursor;
            let mut best_ratio = direct_ratio;
            for (j, cand) in new_slice.iter().enumerate().skip(new_cursor + 1) {
                if new_slice.len() - j < old_slice.len() - old_cursor {
                    break;
                }
                let cand_toks = tokenize_words_and_cjk(cand.text);
                let ops = capture_diff_slices(Algorithm::Myers, &old_toks, &cand_toks);
                let ratio = get_diff_ratio(&ops, old_toks.len(), cand_toks.len());
                if ratio > best_ratio + 0.15 {
                    best_ratio = ratio;
                    best_j = j;
                }
            }
            if best_j > new_cursor {
                new_cursor = best_j;
            }
        } else {
            let mut best_i = old_cursor;
            let mut best_ratio = direct_ratio;
            for (i, cand) in old_slice.iter().enumerate().skip(old_cursor + 1) {
                if old_slice.len() - i < new_slice.len() - new_cursor {
                    break;
                }
                let cand_toks = tokenize_words_and_cjk(cand.text);
                let ops = capture_diff_slices(Algorithm::Myers, &cand_toks, &new_toks);
                let ratio = get_diff_ratio(&ops, cand_toks.len(), new_toks.len());
                if ratio > best_ratio + 0.15 {
                    best_ratio = ratio;
                    best_i = i;
                }
            }
            if best_i > old_cursor {
                old_cursor = best_i;
            }
        }

        pairs.push((old_cursor, new_cursor));
        old_cursor += 1;
        new_cursor += 1;
    }

    let mut oi = 0usize;
    let mut ni = 0usize;
    for (pi, pj) in pairs {
        while oi < pi {
            let old_blk = &old_slice[oi];
            out.push(ParagraphDiff {
                kind: DiffChangeKind::Deleted,
                old_text: Some(old_blk.text.to_string()),
                new_text: None,
                old_byte_range: Some(old_blk.range.clone()),
                new_byte_range: None,
                inline_spans: vec![InlineDiffSpan {
                    kind: InlineDiffKind::Deleted,
                    text: old_blk.text.to_string(),
                }],
            });
            oi += 1;
        }
        while ni < pj {
            let new_blk = &new_slice[ni];
            out.push(ParagraphDiff {
                kind: DiffChangeKind::Added,
                old_text: None,
                new_text: Some(new_blk.text.to_string()),
                old_byte_range: None,
                new_byte_range: Some(new_blk.range.clone()),
                inline_spans: vec![InlineDiffSpan {
                    kind: InlineDiffKind::Inserted,
                    text: new_blk.text.to_string(),
                }],
            });
            ni += 1;
        }
        let old_blk = &old_slice[pi];
        let new_blk = &new_slice[pj];
        out.push(ParagraphDiff {
            kind: DiffChangeKind::Modified,
            old_text: Some(old_blk.text.to_string()),
            new_text: Some(new_blk.text.to_string()),
            old_byte_range: Some(old_blk.range.clone()),
            new_byte_range: Some(new_blk.range.clone()),
            inline_spans: diff_inline_tokens(old_blk.text, new_blk.text),
        });
        oi = pi + 1;
        ni = pj + 1;
    }

    while oi < old_slice.len() {
        let old_blk = &old_slice[oi];
        out.push(ParagraphDiff {
            kind: DiffChangeKind::Deleted,
            old_text: Some(old_blk.text.to_string()),
            new_text: None,
            old_byte_range: Some(old_blk.range.clone()),
            new_byte_range: None,
            inline_spans: vec![InlineDiffSpan {
                kind: InlineDiffKind::Deleted,
                text: old_blk.text.to_string(),
            }],
        });
        oi += 1;
    }
    while ni < new_slice.len() {
        let new_blk = &new_slice[ni];
        out.push(ParagraphDiff {
            kind: DiffChangeKind::Added,
            old_text: None,
            new_text: Some(new_blk.text.to_string()),
            old_byte_range: None,
            new_byte_range: Some(new_blk.range.clone()),
            inline_spans: vec![InlineDiffSpan {
                kind: InlineDiffKind::Inserted,
                text: new_blk.text.to_string(),
            }],
        });
        ni += 1;
    }
}

/// Tokenizes text into ASCII/Latin words, whitespace runs, punctuation, and individual
/// CJK/Hangul/Kana grapheme clusters so Chinese edits diff at character/grapheme level
/// while English edits diff at word level.
fn tokenize_words_and_cjk(text: &str) -> Vec<&str> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Class {
        Word,
        Space,
        Single,
    }

    fn classify_grapheme(g: &str) -> Class {
        let Some(ch) = g.chars().next() else {
            return Class::Single;
        };
        if ch.is_whitespace() {
            Class::Space
        } else if is_cjk_like(ch) {
            Class::Single
        } else if ch.is_alphanumeric() || ch == '_' {
            Class::Word
        } else {
            Class::Single
        }
    }

    let mut tokens = Vec::new();
    let mut run_start: Option<usize> = None;
    let mut run_class: Option<Class> = None;
    let mut run_end = 0usize;

    for (byte_idx, grapheme) in text.grapheme_indices(true) {
        let cls = classify_grapheme(grapheme);
        let g_end = byte_idx + grapheme.len();

        match (run_class, cls) {
            (Some(Class::Word), Class::Word) | (Some(Class::Space), Class::Space) => {
                run_end = g_end;
            }
            _ => {
                if let Some(start) = run_start.take() {
                    tokens.push(&text[start..run_end]);
                }
                if cls == Class::Single {
                    tokens.push(grapheme);
                    run_class = None;
                } else {
                    run_start = Some(byte_idx);
                    run_end = g_end;
                    run_class = Some(cls);
                }
            }
        }
    }

    if let Some(start) = run_start {
        tokens.push(&text[start..run_end]);
    }

    tokens
}

fn is_cjk_like(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3040..=0x309F // Hiragana
            | 0x30A0..=0x30FF // Katakana
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xAC00..=0xD7AF // Hangul Syllables
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0x20000..=0x2CEAF // CJK Extensions B..F
    )
}

fn diff_inline_tokens(old_text: &str, new_text: &str) -> Vec<InlineDiffSpan> {
    let old_toks = tokenize_words_and_cjk(old_text);
    let new_toks = tokenize_words_and_cjk(new_text);
    let ops = capture_diff_slices(Algorithm::Myers, &old_toks, &new_toks);

    let mut spans: Vec<InlineDiffSpan> = Vec::new();

    for op in ops {
        match op {
            DiffOp::Equal {
                old_index, len, ..
            } => {
                let text: String = old_toks[old_index..old_index + len].concat();
                push_inline_span(&mut spans, InlineDiffKind::Equal, text);
            }
            DiffOp::Delete {
                old_index, old_len, ..
            } => {
                let text: String = old_toks[old_index..old_index + old_len].concat();
                push_inline_span(&mut spans, InlineDiffKind::Deleted, text);
            }
            DiffOp::Insert {
                new_index, new_len, ..
            } => {
                let text: String = new_toks[new_index..new_index + new_len].concat();
                push_inline_span(&mut spans, InlineDiffKind::Inserted, text);
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let del_text: String = old_toks[old_index..old_index + old_len].concat();
                let ins_text: String = new_toks[new_index..new_index + new_len].concat();
                push_inline_span(&mut spans, InlineDiffKind::Deleted, del_text);
                push_inline_span(&mut spans, InlineDiffKind::Inserted, ins_text);
            }
        }
    }

    spans
}

fn push_inline_span(spans: &mut Vec<InlineDiffSpan>, kind: InlineDiffKind, text: String) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.kind == kind
    {
        last.text.push_str(&text);
        return;
    }
    spans.push(InlineDiffSpan { kind, text });
}

/// Computes line-based gutter diff hunks with 1-based line ranges suitable for gutter
/// indicators and single-hunk reversion.
pub fn compute_gutter_diff(base_md: &str, current_md: &str) -> Vec<GutterHunk> {
    let old_lines = split_lines_keep_ending(base_md);
    let new_lines = split_lines_keep_ending(current_md);

    let ops = capture_diff_slices(Algorithm::Myers, &old_lines, &new_lines);
    let mut hunks = Vec::new();

    for op in ops {
        match op {
            DiffOp::Equal { .. } => {}
            DiffOp::Insert {
                old_index,
                new_index,
                new_len,
            } => {
                let new_text = new_lines[new_index..new_index + new_len].concat();
                hunks.push(GutterHunk {
                    kind: GutterHunkKind::Added,
                    old_lines: (old_index + 1)..(old_index + 1),
                    new_lines: (new_index + 1)..(new_index + 1 + new_len),
                    old_text: String::new(),
                    new_text,
                });
            }
            DiffOp::Delete {
                old_index,
                old_len,
                new_index,
            } => {
                let old_text = old_lines[old_index..old_index + old_len].concat();
                hunks.push(GutterHunk {
                    kind: GutterHunkKind::Deleted,
                    old_lines: (old_index + 1)..(old_index + 1 + old_len),
                    new_lines: (new_index + 1)..(new_index + 1),
                    old_text,
                    new_text: String::new(),
                });
            }
            DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } => {
                let old_text = old_lines[old_index..old_index + old_len].concat();
                let new_text = new_lines[new_index..new_index + new_len].concat();
                hunks.push(GutterHunk {
                    kind: GutterHunkKind::Modified,
                    old_lines: (old_index + 1)..(old_index + 1 + old_len),
                    new_lines: (new_index + 1)..(new_index + 1 + new_len),
                    old_text,
                    new_text,
                });
            }
        }
    }

    hunks
}

/// Reverts a single [`GutterHunk`] inside `current_md`, returning the updated document string
/// while leaving all other hunks intact.
pub fn revert_hunk(current_md: &str, hunk: &GutterHunk) -> String {
    let lines = line_spans(current_md);
    let num_lines = lines.len();

    let mut line_starts = Vec::with_capacity(num_lines + 1);
    for (range, _) in &lines {
        line_starts.push(range.start);
    }
    line_starts.push(current_md.len());

    let start_idx = hunk.new_lines.start.saturating_sub(1).min(num_lines);
    let end_idx = hunk.new_lines.end.saturating_sub(1).min(num_lines).max(start_idx);

    let byte_start = line_starts[start_idx];
    let byte_end = line_starts[end_idx];

    let mut out = String::with_capacity(current_md.len() - (byte_end - byte_start) + hunk.old_text.len());
    out.push_str(&current_md[..byte_start]);
    out.push_str(&hunk.old_text);
    out.push_str(&current_md[byte_end..]);
    out
}

fn split_lines_keep_ending(s: &str) -> Vec<&str> {
    if s.is_empty() {
        Vec::new()
    } else {
        s.split_inclusive('\n').collect()
    }
}

fn line_spans(s: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    for line in split_lines_keep_ending(s) {
        let end = offset + line.len();
        out.push((offset..end, line));
        offset = end;
    }
    out
}
