use gpui_kit::Hsla;
use naoi_md::{AlertKind, Block, Inline, ParsedDocument};
use std::collections::HashSet;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DisplaySegment {
    Slice { raw: Range<usize>, disp: Range<usize> },
    Replaced { raw: Range<usize>, disp: Range<usize> },
}

#[derive(Clone, Debug)]
pub(crate) enum InactiveWidgetSpan {
    Table {
        block_idx: usize,
        start_line: usize,
        end_line: usize,
    },
    MathBlock {
        block_idx: usize,
        start_line: usize,
        end_line: usize,
    },
    ThematicBreak {
        block_idx: usize,
        line_idx: usize,
    },
    StandaloneImage {
        inline_idx: usize,
        start_line: usize,
        end_line: usize,
    },
}

pub(crate) struct ActiveAnalysis {
    pub(crate) active_block_indices: HashSet<usize>,
    pub(crate) focus_ranges: Vec<Range<usize>>,
    pub(crate) widgets: Vec<InactiveWidgetSpan>,
    pub(crate) hidden_fence_lines: HashSet<usize>,
    pub(crate) empty_code_placeholders: HashSet<usize>,
    pub(crate) skipped_lines: HashSet<usize>,
    pub(crate) line_to_widget: Vec<Option<usize>>,
}

pub(crate) fn effective_block_end(doc: &str, range: &Range<usize>) -> usize {
    let mut end = range.end.min(doc.len());
    if end > range.start && doc.as_bytes()[end - 1] == b'\n' {
        end -= 1;
        if end > range.start && doc.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
    }
    end
}

pub(crate) fn range_contains_caret_or_sel(
    range: Range<usize>,
    caret: usize,
    sel: &Range<usize>,
) -> bool {
    if sel.is_empty() {
        caret >= range.start && caret <= range.end
    } else {
        (caret >= range.start && caret <= range.end)
            || (sel.start < range.end && sel.end > range.start)
    }
}

pub(crate) fn analyze_active_blocks(
    doc: &str,
    parsed: &ParsedDocument,
    caret: usize,
    sel: &Range<usize>,
    source_mode: bool,
    hide_front_matter: bool,
    line_ranges: &[(usize, usize)],
) -> ActiveAnalysis {
    let line_count = line_ranges.len();
    let mut active_block_indices = HashSet::new();
    let mut focus_ranges = Vec::new();
    let mut widgets = Vec::new();
    let mut hidden_fence_lines = HashSet::new();
    let mut empty_code_placeholders = HashSet::new();
    let mut skipped_lines = HashSet::new();
    let mut line_to_widget = vec![None; line_count];

    if source_mode {
        // In source mode, focus ranges still track the paragraph/block containing the caret.
        for block in &parsed.blocks {
            let eff_end = effective_block_end(doc, block.range());
            if range_contains_caret_or_sel(block.range().start..eff_end, caret, sel) {
                focus_ranges.push(block.range().start..eff_end);
            }
        }
        return ActiveAnalysis {
            active_block_indices,
            focus_ranges,
            widgets,
            hidden_fence_lines,
            empty_code_placeholders,
            skipped_lines,
            line_to_widget,
        };
    }

    if hide_front_matter && parsed.body_start > 0 {
        for (line_idx, &(l_start, _)) in line_ranges.iter().enumerate() {
            if l_start < parsed.body_start {
                skipped_lines.insert(line_idx);
            }
        }
    }

    // Collect ListItem ranges so parent ListItem is not activated by a nested child ListItem.
    let list_item_ranges: Vec<(usize, Range<usize>)> = parsed
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(idx, b)| match b {
            Block::ListItem { range, .. } => {
                Some((idx, range.start..effective_block_end(doc, range)))
            }
            _ => None,
        })
        .collect();

    for (idx, block) in parsed.blocks.iter().enumerate() {
        let range = block.range();
        let eff_end = effective_block_end(doc, range);
        let active = match block {
            Block::ListItem { .. } => {
                if !range_contains_caret_or_sel(range.start..eff_end, caret, sel) {
                    false
                } else {
                    !list_item_ranges.iter().any(|(other_idx, other_r)| {
                        *other_idx != idx
                            && other_r.start > range.start
                            && other_r.end <= eff_end
                            && range_contains_caret_or_sel(other_r.clone(), caret, sel)
                    })
                }
            }
            _ => range_contains_caret_or_sel(range.start..eff_end, caret, sel),
        };

        if active {
            active_block_indices.insert(idx);
            focus_ranges.push(range.start..eff_end);
        }
    }

    // Determine inactive widget blocks.
    fn find_line_span(
        line_ranges: &[(usize, usize)],
        skipped_lines: &HashSet<usize>,
        doc: &str,
        range: &Range<usize>,
    ) -> Option<(usize, usize)> {
        let eff_end = effective_block_end(doc, range);
        let mut first = None;
        let mut last = None;
        for (line_idx, &(l_start, l_end)) in line_ranges.iter().enumerate() {
            if skipped_lines.contains(&line_idx) {
                continue;
            }
            let overlaps = if range.start == eff_end {
                range.start >= l_start && range.start <= l_end
            } else {
                l_end >= range.start && l_start <= eff_end
                    && !(l_start == eff_end && eff_end > range.start)
            };
            if overlaps {
                if first.is_none() {
                    first = Some(line_idx);
                }
                last = Some(line_idx);
            }
        }
        first.zip(last)
    }

    for (idx, block) in parsed.blocks.iter().enumerate() {
        if active_block_indices.contains(&idx) {
            continue;
        }
        match block {
            Block::Table { range, .. } => {
                if let Some((start_line, end_line)) =
                    find_line_span(line_ranges, &skipped_lines, doc, range)
                {
                    let widget_idx = widgets.len();
                    widgets.push(InactiveWidgetSpan::Table {
                        block_idx: idx,
                        start_line,
                        end_line,
                    });
                    for (l, slot) in line_to_widget
                        .iter_mut()
                        .enumerate()
                        .take(end_line + 1)
                        .skip(start_line)
                    {
                        *slot = Some(widget_idx);
                        if l > start_line {
                            skipped_lines.insert(l);
                        }
                    }
                }
            }
            Block::MathBlock { range, .. } => {
                if let Some((start_line, end_line)) =
                    find_line_span(line_ranges, &skipped_lines, doc, range)
                {
                    let widget_idx = widgets.len();
                    widgets.push(InactiveWidgetSpan::MathBlock {
                        block_idx: idx,
                        start_line,
                        end_line,
                    });
                    for (l, slot) in line_to_widget
                        .iter_mut()
                        .enumerate()
                        .take(end_line + 1)
                        .skip(start_line)
                    {
                        *slot = Some(widget_idx);
                        if l > start_line {
                            skipped_lines.insert(l);
                        }
                    }
                }
            }
            Block::ThematicBreak { range } => {
                if let Some((start_line, end_line)) =
                    find_line_span(line_ranges, &skipped_lines, doc, range)
                {
                    let widget_idx = widgets.len();
                    widgets.push(InactiveWidgetSpan::ThematicBreak {
                        block_idx: idx,
                        line_idx: start_line,
                    });
                    for (l, slot) in line_to_widget
                        .iter_mut()
                        .enumerate()
                        .take(end_line + 1)
                        .skip(start_line)
                    {
                        *slot = Some(widget_idx);
                        if l > start_line {
                            skipped_lines.insert(l);
                        }
                    }
                }
            }
            Block::CodeBlock {
                code_range,
                fence_ranges,
                ..
            } => {
                let mut open_line = None;
                let mut has_body_line = false;
                let mut block_fences = Vec::new();
                for (line_idx, &(l_start, l_end)) in line_ranges.iter().enumerate() {
                    if skipped_lines.contains(&line_idx) {
                        continue;
                    }
                    let is_fence = fence_ranges
                        .iter()
                        .any(|fr| fr.start >= l_start && fr.end <= l_end && fr.start <= fr.end);
                    if is_fence {
                        if open_line.is_none() {
                            open_line = Some(line_idx);
                        }
                        hidden_fence_lines.insert(line_idx);
                        block_fences.push(line_idx);
                    } else if l_end > code_range.start && l_start < code_range.end {
                        has_body_line = true;
                    }
                }
                if has_body_line {
                    for l in block_fences {
                        skipped_lines.insert(l);
                    }
                } else if let Some(first_fence) = open_line {
                    // Empty code block: keep one placeholder line visible so user can click inside.
                    empty_code_placeholders.insert(first_fence);
                    for l in block_fences {
                        if l != first_fence {
                            skipped_lines.insert(l);
                        }
                    }
                }
            }
            Block::Paragraph { range } => {
                // Check if this top-level paragraph is solely an Inline::Image.
                let inside_container = parsed.blocks.iter().any(|other| match other {
                    Block::BlockQuote { range: qr, .. }
                    | Block::ListItem { range: qr, .. }
                    | Block::FootnoteDef { range: qr, .. } => {
                        range.start >= qr.start && range.end <= qr.end
                    }
                    _ => false,
                });
                if !inside_container {
                    let eff_end = effective_block_end(doc, range);
                    let inlines_in_para: Vec<(usize, &Inline)> = parsed
                        .inlines
                        .iter()
                        .enumerate()
                        .filter(|(_, inl)| {
                            let r = inl.full_range();
                            r.start >= range.start && r.end <= eff_end
                        })
                        .collect();
                    if inlines_in_para.len() == 1
                        && let (inline_idx, Inline::Image { full_range, .. }) = inlines_in_para[0]
                    {
                        let before = doc[range.start..full_range.start].trim();
                        let after = doc[full_range.end..eff_end].trim();
                        if before.is_empty()
                            && after.is_empty()
                            && let Some((start_line, end_line)) =
                                find_line_span(line_ranges, &skipped_lines, doc, range)
                        {
                            let widget_idx = widgets.len();
                            widgets.push(InactiveWidgetSpan::StandaloneImage {
                                inline_idx,
                                start_line,
                                end_line,
                            });
                            for (l, slot) in line_to_widget
                                .iter_mut()
                                .enumerate()
                                .take(end_line + 1)
                                .skip(start_line)
                            {
                                *slot = Some(widget_idx);
                                if l > start_line {
                                    skipped_lines.insert(l);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    ActiveAnalysis {
        active_block_indices,
        focus_ranges,
        widgets,
        hidden_fence_lines,
        empty_code_placeholders,
        skipped_lines,
        line_to_widget,
    }
}

pub(crate) fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.retain(|r| r.start < r.end);
    if ranges.is_empty() {
        return ranges;
    }
    ranges.sort_by_key(|r| (r.start, r.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if let Some(last) = merged.last_mut()
            && r.start <= last.end
        {
            last.end = last.end.max(r.end);
            continue;
        }
        merged.push(r);
    }
    merged
}

pub(crate) fn raw_to_disp(
    segments: &[DisplaySegment],
    raw_start: usize,
    disp_len: usize,
    raw_byte: usize,
) -> usize {
    if raw_byte <= raw_start {
        return 0;
    }
    for seg in segments {
        let (sr, sd) = match seg {
            DisplaySegment::Slice { raw, disp } | DisplaySegment::Replaced { raw, disp } => {
                (raw, disp)
            }
        };
        if raw_byte < sr.start {
            return sd.start;
        }
        if raw_byte <= sr.end {
            return match seg {
                DisplaySegment::Slice { raw, disp } => disp.start + (raw_byte - raw.start),
                DisplaySegment::Replaced { raw, disp } => {
                    if raw_byte >= raw.end {
                        disp.end
                    } else {
                        disp.start
                    }
                }
            };
        }
    }
    disp_len
}

pub(crate) fn disp_to_raw(
    segments: &[DisplaySegment],
    raw_start: usize,
    raw_end: usize,
    disp_byte: usize,
) -> usize {
    if segments.is_empty() {
        return raw_start;
    }
    for seg in segments {
        let (sr, sd) = match seg {
            DisplaySegment::Slice { raw, disp } | DisplaySegment::Replaced { raw, disp } => {
                (raw, disp)
            }
        };
        if disp_byte < sd.start {
            return sr.start;
        }
        if disp_byte <= sd.end {
            return match seg {
                DisplaySegment::Slice { raw, disp } => raw.start + (disp_byte - disp.start),
                DisplaySegment::Replaced { raw, disp } => {
                    if disp_byte * 2 > disp.start + disp.end {
                        raw.end
                    } else {
                        raw.start
                    }
                }
            };
        }
    }
    raw_end
}

pub(crate) fn alert_label(kind: AlertKind) -> &'static str {
    match kind {
        AlertKind::Note => "提示",
        AlertKind::Tip => "建议",
        AlertKind::Important => "重要",
        AlertKind::Warning => "注意",
        AlertKind::Caution => "警告",
    }
}

pub(crate) fn alert_color(kind: AlertKind, style: &crate::EditorStyle) -> Hsla {
    match kind {
        AlertKind::Note => style.alert_note,
        AlertKind::Tip => style.alert_tip,
        AlertKind::Important => style.alert_important,
        AlertKind::Warning => style.alert_warning,
        AlertKind::Caution => style.alert_caution,
    }
}

pub(crate) fn heading_scale(level: u8) -> f32 {
    match level {
        1 => 1.75,
        2 => 1.45,
        3 => 1.25,
        4 => 1.12,
        5 => 1.0,
        _ => 0.95,
    }
}

/// Finds the byte range of an unordered/ordered list marker (`- `, `* `, `+ `, `1. `) on a line.
pub(crate) fn detect_list_marker_on_line(
    doc: &str,
    line_start: usize,
    line_end: usize,
    item_range: &Range<usize>,
    ordered: bool,
) -> Option<(usize, Range<usize>)> {
    if item_range.start < line_start || item_range.start > line_end {
        return None;
    }
    let slice = &doc[line_start..line_end];
    let rel_start = item_range.start - line_start;
    let bytes = slice.as_bytes();
    let mut i = rel_start;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    let indent_spaces = i.saturating_sub(rel_start);
    if i >= bytes.len() {
        return None;
    }
    if ordered {
        let digit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i > digit_start && i < bytes.len() && (bytes[i] == b'.' || bytes[i] == b')') {
            i += 1;
            if i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
                i += 1;
            }
            return Some((indent_spaces, (line_start + digit_start)..(line_start + i)));
        }
    } else if matches!(bytes[i], b'-' | b'*' | b'+') {
        let mark_start = i;
        i += 1;
        if i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
            i += 1;
        }
        return Some((indent_spaces, (line_start + mark_start)..(line_start + i)));
    }
    None
}
