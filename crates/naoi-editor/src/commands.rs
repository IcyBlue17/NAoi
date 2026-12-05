// Markdown editing commands that work on plain source text.
//
// Every command takes the document text and the current selection and returns a
// single [`TextEdit`] (or `None` when it does not apply). The editor applies the
// edit as one undo step, so the source stays the only model.

use std::ops::Range;

/// One replacement plus the selection to set afterwards. `anchor` and `head`
/// are byte offsets in the text after the edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    pub range: Range<usize>,
    pub text: String,
    pub anchor: usize,
    pub head: usize,
}

/// Formatting commands reachable from menus, the command palette and shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatCommand {
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    Link,
    Heading(u8),
    Quote,
    BulletList,
    OrderedList,
    TaskList,
    CodeBlock,
    Table,
    HorizontalRule,
    MathBlock,
    Footnote,
}

/// Characters that wrap a non-empty selection when typed.
pub fn wrap_pair_for(typed: &str) -> Option<(&'static str, &'static str)> {
    Some(match typed {
        "*" => ("*", "*"),
        "_" => ("_", "_"),
        "`" => ("`", "`"),
        "~" => ("~", "~"),
        "(" => ("(", ")"),
        "[" => ("[", "]"),
        "\"" => ("\"", "\""),
        "$" => ("$", "$"),
        "“" => ("“", "”"),
        "（" => ("（", "）"),
        "【" => ("【", "】"),
        "《" => ("《", "》"),
        "「" => ("「", "」"),
        _ => return None,
    })
}

/// Wraps `sel` in `open`/`close`, keeping the wrapped text selected.
pub fn wrap_selection(text: &str, sel: Range<usize>, open: &str, close: &str) -> Option<TextEdit> {
    if sel.is_empty() {
        return None;
    }
    let inner = text.get(sel.clone())?;
    let new_text = format!("{open}{inner}{close}");
    let start = sel.start + open.len();
    Some(TextEdit {
        range: sel.clone(),
        text: new_text,
        anchor: start,
        head: start + inner.len(),
    })
}

/// Adds or removes an inline marker such as `**` around the selection.
///
/// With an empty selection the marker pair is inserted and the caret placed
/// between them, unless the caret already sits between an empty pair, in which
/// case the pair is removed.
pub fn toggle_inline(text: &str, sel: Range<usize>, marker: &str) -> Option<TextEdit> {
    let m = marker.len();
    if sel.is_empty() {
        let at = sel.start;
        if at >= m
            && text.get(at - m..at) == Some(marker)
            && text.get(at..at + m) == Some(marker)
        {
            return Some(TextEdit {
                range: at - m..at + m,
                text: String::new(),
                anchor: at - m,
                head: at - m,
            });
        }
        return Some(TextEdit {
            range: at..at,
            text: format!("{marker}{marker}"),
            anchor: at + m,
            head: at + m,
        });
    }

    let inner = text.get(sel.clone())?;
    // Selection includes the markers.
    if inner.len() >= 2 * m && inner.starts_with(marker) && inner.ends_with(marker) {
        let stripped = &inner[m..inner.len() - m];
        if !is_marker_overlap(stripped, marker) {
            return Some(TextEdit {
                range: sel.clone(),
                text: stripped.to_string(),
                anchor: sel.start,
                head: sel.start + stripped.len(),
            });
        }
    }
    // Markers sit just outside the selection.
    if sel.start >= m
        && text.get(sel.start - m..sel.start) == Some(marker)
        && text.get(sel.end..sel.end + m) == Some(marker)
        && !(marker == "*" && surrounded_by_bold(text, sel.clone()))
    {
        return Some(TextEdit {
            range: sel.start - m..sel.end + m,
            text: inner.to_string(),
            anchor: sel.start - m,
            head: sel.start - m + inner.len(),
        });
    }
    // Keep surrounding whitespace out of the markers, so `** a **` never happens.
    let lead = inner.len() - inner.trim_start().len();
    let trail = inner.len() - inner.trim_end().len();
    if lead + trail >= inner.len() {
        return None;
    }
    let core = &inner[lead..inner.len() - trail];
    let new_text = format!(
        "{}{marker}{core}{marker}{}",
        &inner[..lead],
        &inner[inner.len() - trail..]
    );
    let start = sel.start + lead + m;
    Some(TextEdit {
        range: sel.clone(),
        text: new_text,
        anchor: start,
        head: start + core.len(),
    })
}

fn is_marker_overlap(stripped: &str, marker: &str) -> bool {
    // `***` with marker `**` would leave a lone `*`; treat it as not wrapped.
    marker.len() == 2 && stripped.is_empty()
}

fn surrounded_by_bold(text: &str, sel: Range<usize>) -> bool {
    sel.start >= 2
        && text.get(sel.start - 2..sel.start) == Some("**")
        && text.get(sel.end..sel.end + 2) == Some("**")
        && !(sel.start >= 3 && text.get(sel.start - 3..sel.start) == Some("***"))
}

/// Turns the selection into a link. Selected text becomes the label and the
/// caret lands in the empty URL; a selected URL becomes the target instead.
pub fn insert_link(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let inner = text.get(sel.clone())?;
    let looks_like_url = inner.starts_with("http://") || inner.starts_with("https://");
    if looks_like_url && !inner.contains(char::is_whitespace) {
        let new_text = format!("[]({inner})");
        let caret = sel.start + 1;
        return Some(TextEdit {
            range: sel,
            text: new_text,
            anchor: caret,
            head: caret,
        });
    }
    let new_text = format!("[{inner}]()");
    let caret = if inner.is_empty() {
        sel.start + 1
    } else {
        sel.start + inner.len() + 3
    };
    Some(TextEdit {
        range: sel,
        text: new_text,
        anchor: caret,
        head: caret,
    })
}

/// Pasting a single URL over a selection on one line makes `[selection](url)`.
pub fn paste_url_as_link(text: &str, sel: Range<usize>, pasted: &str) -> Option<TextEdit> {
    let url = pasted.trim();
    let is_url = (url.starts_with("http://") || url.starts_with("https://"))
        && url.len() > 8
        && !url.contains(char::is_whitespace);
    if sel.is_empty() || !is_url {
        return None;
    }
    let label = text.get(sel.clone())?;
    if label.contains('\n') || label.starts_with("http://") || label.starts_with("https://") {
        return None;
    }
    let new_text = format!("[{label}]({url})");
    let caret = sel.start + new_text.len();
    Some(TextEdit {
        range: sel,
        text: new_text,
        anchor: caret,
        head: caret,
    })
}

/// Byte range of the lines touched by `sel`, without the trailing newline.
pub fn line_span(text: &str, sel: Range<usize>) -> Range<usize> {
    let start = text[..sel.start.min(text.len())]
        .rfind('\n')
        .map_or(0, |i| i + 1);
    // A selection ending right after a newline does not include the next line.
    let mut end_probe = sel.end.min(text.len());
    if end_probe > sel.start && text.as_bytes().get(end_probe - 1) == Some(&b'\n') {
        end_probe -= 1;
    }
    let end = text[end_probe..]
        .find('\n')
        .map_or(text.len(), |i| end_probe + i);
    start..end.max(start)
}

/// Parsed leading markup of one line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct LinePrefix {
    indent: String,
    quote: String,
    /// `- `, `* `, `+ `, `1. `, `1) `
    marker: String,
    /// `[ ] ` or `[x] `
    task: String,
    heading: usize,
}

impl LinePrefix {
    fn len(&self) -> usize {
        self.indent.len()
            + self.quote.len()
            + self.marker.len()
            + self.task.len()
            + if self.heading > 0 { self.heading + 1 } else { 0 }
    }

    fn ordered_number(&self) -> Option<(u64, char)> {
        let m = self.marker.trim_end();
        let delim = m.chars().last()?;
        if delim != '.' && delim != ')' {
            return None;
        }
        let digits = &m[..m.len() - 1];
        digits.parse().ok().map(|n| (n, delim))
    }
}

fn parse_prefix(line: &str) -> LinePrefix {
    let mut p = LinePrefix::default();
    let mut rest = line;
    let indent_len = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    p.indent = rest[..indent_len].to_string();
    rest = &rest[indent_len..];

    let mut quote_len = 0;
    loop {
        let r = &rest[quote_len..];
        if let Some(after) = r.strip_prefix("> ") {
            quote_len = rest.len() - after.len();
        } else if r == ">" || r.starts_with(">") {
            quote_len += 1;
        } else {
            break;
        }
    }
    p.quote = rest[..quote_len].to_string();
    rest = &rest[quote_len..];

    let hashes = rest.bytes().take_while(|b| *b == b'#').count();
    if (1..=6).contains(&hashes) && rest[hashes..].starts_with(' ') {
        p.heading = hashes;
        return p;
    }

    for bullet in ["- ", "* ", "+ "] {
        if rest.starts_with(bullet) {
            p.marker = bullet.to_string();
            break;
        }
    }
    if p.marker.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=9).contains(&digits) {
            let after = &rest[digits..];
            if after.starts_with(". ") || after.starts_with(") ") {
                p.marker = rest[..digits + 2].to_string();
            }
        }
    }
    if !p.marker.is_empty() {
        let after = &rest[p.marker.len()..];
        for task in ["[ ] ", "[x] ", "[X] "] {
            if after.starts_with(task) {
                p.task = task.to_string();
                break;
            }
        }
    }
    p
}

fn lines_in(text: &str, span: Range<usize>) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut pos = span.start;
    for line in text[span.clone()].split('\n') {
        out.push((pos, line));
        pos += line.len() + 1;
    }
    out
}

/// Rewrites every line in `span` with `f` and keeps the selection on the same lines.
fn map_lines(
    text: &str,
    sel: Range<usize>,
    mut f: impl FnMut(usize, &str) -> String,
) -> Option<TextEdit> {
    let span = line_span(text, sel.clone());
    let lines = lines_in(text, span.clone());
    let mut out = String::new();
    let mut sel_start = sel.start;
    let mut sel_end = sel.end;
    for (i, (pos, line)) in lines.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let new_line = f(i, line);
        let delta = new_line.len() as isize - line.len() as isize;
        let new_line_start = span.start + out.len();
        let shift = |offset: usize| -> usize {
            if offset < *pos {
                offset
            } else if offset > pos + line.len() {
                (offset as isize + delta) as usize
            } else {
                // Keep the caret at the same distance from the end of the line.
                let from_end = pos + line.len() - offset;
                new_line_start + new_line.len().saturating_sub(from_end)
            }
        };
        if sel.start >= *pos && sel.start <= pos + line.len() {
            sel_start = shift(sel.start);
        }
        if sel.end >= *pos && sel.end <= pos + line.len() {
            sel_end = shift(sel.end);
        }
        out.push_str(&new_line);
    }
    if out == text[span.clone()] {
        return None;
    }
    let (anchor, head) = if sel.is_empty() {
        (sel_start, sel_start)
    } else {
        (sel_start, sel_end)
    };
    Some(TextEdit {
        range: span,
        text: out,
        anchor,
        head,
    })
}

/// Sets every touched line to heading `level`, or back to a paragraph when
/// `level` is 0 or the line already has that level.
pub fn set_heading(text: &str, sel: Range<usize>, level: u8) -> Option<TextEdit> {
    let level = level.min(6) as usize;
    let all_same = lines_in(text, line_span(text, sel.clone()))
        .iter()
        .all(|(_, l)| parse_prefix(l).heading == level);
    let target = if all_same { 0 } else { level };
    map_lines(text, sel, |_, line| {
        let p = parse_prefix(line);
        let body_start = if p.heading > 0 {
            p.indent.len() + p.quote.len() + p.heading + 1
        } else {
            p.indent.len() + p.quote.len()
        };
        let body = &line[body_start..];
        let head = if target > 0 {
            format!("{} ", "#".repeat(target))
        } else {
            String::new()
        };
        format!("{}{}{}{}", p.indent, p.quote, head, body)
    })
}

/// Block prefixes that [`toggle_block`] can add or remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockKind {
    Quote,
    Bullet,
    Ordered,
    Task,
}

/// Adds the block prefix to every touched line, or removes it when all lines
/// already have it.
pub fn toggle_block(text: &str, sel: Range<usize>, kind: BlockKind) -> Option<TextEdit> {
    let lines = lines_in(text, line_span(text, sel.clone()));
    let has = |l: &str| {
        let p = parse_prefix(l);
        match kind {
            BlockKind::Quote => !p.quote.is_empty(),
            BlockKind::Bullet => !p.marker.is_empty() && p.ordered_number().is_none() && p.task.is_empty(),
            BlockKind::Ordered => p.ordered_number().is_some(),
            BlockKind::Task => !p.task.is_empty(),
        }
    };
    let non_blank: Vec<&str> = lines
        .iter()
        .map(|(_, l)| *l)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let remove = !non_blank.is_empty() && non_blank.iter().all(|l| has(l));
    let mut number = 0u64;
    map_lines(text, sel, |_, line| {
        if line.trim().is_empty() && lines.len() > 1 {
            return line.to_string();
        }
        let p = parse_prefix(line);
        match kind {
            BlockKind::Quote => {
                if remove {
                    let q = p.quote.strip_prefix("> ").or_else(|| p.quote.strip_prefix('>'));
                    format!("{}{}{}", p.indent, q.unwrap_or(""), &line[p.indent.len() + p.quote.len()..])
                } else {
                    format!("{}> {}", p.indent, &line[p.indent.len()..])
                }
            }
            BlockKind::Bullet | BlockKind::Ordered | BlockKind::Task => {
                let lead = p.indent.len() + p.quote.len();
                let body = &line[lead + p.marker.len() + p.task.len()..];
                let new_marker = if remove {
                    String::new()
                } else {
                    match kind {
                        BlockKind::Bullet => "- ".to_string(),
                        BlockKind::Ordered => {
                            number += 1;
                            format!("{number}. ")
                        }
                        _ => {
                            let checked = p.task.contains('x') || p.task.contains('X');
                            let bullet = if p.marker.is_empty() || p.ordered_number().is_some() {
                                "- ".to_string()
                            } else {
                                p.marker.clone()
                            };
                            format!("{bullet}[{}] ", if checked { 'x' } else { ' ' })
                        }
                    }
                };
                // Headings lose their hashes when turned into list items.
                let body = if p.heading > 0 && !remove {
                    &line[lead + p.heading + 1..]
                } else {
                    body
                };
                format!("{}{}{}{}", p.indent, p.quote, new_marker, body)
            }
        }
    })
}

/// Whether the line starting at `line_start` is inside a fenced code block.
pub fn in_code_fence(text: &str, line_start: usize) -> bool {
    let mut fence: Option<(char, usize)> = None;
    for line in text[..line_start.min(text.len())].lines() {
        let t = line.trim_start();
        let ch = match t.chars().next() {
            Some(c @ ('`' | '~')) => c,
            _ => continue,
        };
        let run = t.chars().take_while(|c| *c == ch).count();
        if run < 3 {
            continue;
        }
        match fence {
            None => fence = Some((ch, run)),
            Some((open, len)) if open == ch && run >= len && t[run..].trim().is_empty() => {
                fence = None
            }
            Some(_) => {}
        }
    }
    fence.is_some()
}

/// Enter key handling: continues lists, task lists and quotes, ends them on an
/// empty item, and keeps indentation inside code blocks. `None` means a plain
/// newline.
pub fn smart_newline(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let caret = sel.start;
    let line_start = text[..caret].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[caret..].find('\n').map_or(text.len(), |i| caret + i);
    let line = &text[line_start..line_end];

    if in_code_fence(text, line_start) {
        let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
        let indent = &line[..indent_len.min(caret - line_start)];
        if indent.is_empty() {
            return None;
        }
        let new_text = format!("\n{indent}");
        let at = sel.start + new_text.len();
        return Some(TextEdit {
            range: sel,
            text: new_text,
            anchor: at,
            head: at,
        });
    }

    let p = parse_prefix(line);
    if p.heading > 0 || (p.marker.is_empty() && p.quote.is_empty()) {
        return None;
    }
    let prefix_len = p.len();
    if caret - line_start < prefix_len {
        return None;
    }
    let body = &line[prefix_len..];
    if body.trim().is_empty() && sel.end >= line_end {
        // Empty item: drop its marker (one quote level at a time) and stay on the line.
        let replacement = if !p.marker.is_empty() {
            if !p.indent.is_empty() {
                // Nested empty item moves out one level.
                let unit = indent_unit(&p);
                let new_indent = &p.indent[unit.min(p.indent.len())..];
                format!("{new_indent}{}{}{}", p.quote, p.marker, p.task.replace(['x', 'X'], " "))
            } else {
                p.quote.clone()
            }
        } else {
            let q = p.quote.trim_end();
            let q = &q[..q.len().saturating_sub(1)];
            if q.is_empty() {
                String::new()
            } else {
                format!("{} ", q.trim_end())
            }
        };
        let at = line_start + replacement.len();
        return Some(TextEdit {
            range: line_start..line_end,
            text: replacement,
            anchor: at,
            head: at,
        });
    }

    let next_marker = match p.ordered_number() {
        Some((n, delim)) => format!("{}{delim} ", n + 1),
        None => p.marker.clone(),
    };
    let next_task = if p.task.is_empty() { "" } else { "[ ] " };
    let continuation = format!("\n{}{}{}{}", p.indent, p.quote, next_marker, next_task);
    let at = sel.start + continuation.len();
    Some(TextEdit {
        range: sel,
        text: continuation,
        anchor: at,
        head: at,
    })
}

fn indent_unit(p: &LinePrefix) -> usize {
    if p.marker.is_empty() { 4 } else { p.marker.len().max(2) }
}

/// Tab: indents list items and multi-line selections, otherwise inserts spaces.
pub fn indent(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let span = line_span(text, sel.clone());
    let multi_line = text[span.clone()].contains('\n');
    let first = parse_prefix(&text[span.clone()]);
    if !multi_line && first.marker.is_empty() {
        let pad = "    ";
        let at = sel.start + pad.len();
        return Some(TextEdit {
            range: sel,
            text: pad.to_string(),
            anchor: at,
            head: at,
        });
    }
    map_lines(text, sel, |_, line| {
        if line.is_empty() {
            return String::new();
        }
        let p = parse_prefix(line);
        let unit = if p.marker.is_empty() { 4 } else { p.marker.len() };
        format!("{}{}", " ".repeat(unit), line)
    })
}

/// Shift-Tab: removes one level of indentation from every touched line.
pub fn outdent(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    map_lines(text, sel, |_, line| {
        if let Some(rest) = line.strip_prefix('\t') {
            return rest.to_string();
        }
        let p = parse_prefix(line);
        let unit = indent_unit(&p);
        let spaces = line.bytes().take_while(|b| *b == b' ').count().min(unit);
        line[spaces..].to_string()
    })
}

/// Moves the touched lines one line up or down. `min` keeps the lines from
/// moving into the hidden front matter.
pub fn move_lines(text: &str, sel: Range<usize>, up: bool, min: usize) -> Option<TextEdit> {
    let span = line_span(text, sel.clone());
    if up {
        if span.start <= min || span.start == 0 {
            return None;
        }
        let prev_start = text[..span.start - 1].rfind('\n').map_or(0, |i| i + 1);
        if prev_start < min {
            return None;
        }
        let prev = &text[prev_start..span.start - 1];
        let block = &text[span.clone()];
        let new_text = format!("{block}\n{prev}");
        let shift = span.start - prev_start;
        Some(TextEdit {
            range: prev_start..span.end,
            text: new_text,
            anchor: sel.start - shift,
            head: sel.end - shift,
        })
    } else {
        if span.end >= text.len() {
            return None;
        }
        let next_end = text[span.end + 1..]
            .find('\n')
            .map_or(text.len(), |i| span.end + 1 + i);
        let next = &text[span.end + 1..next_end];
        let block = &text[span.clone()];
        let new_text = format!("{next}\n{block}");
        let shift = next.len() + 1;
        Some(TextEdit {
            range: span.start..next_end,
            text: new_text,
            anchor: sel.start + shift,
            head: sel.end + shift,
        })
    }
}

/// Copies the touched lines below themselves and moves the selection onto the copy.
pub fn duplicate_lines(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let span = line_span(text, sel.clone());
    let block = &text[span.clone()];
    let insert = format!("\n{block}");
    let shift = insert.len();
    Some(TextEdit {
        range: span.end..span.end,
        text: insert,
        anchor: sel.start + shift,
        head: sel.end + shift,
    })
}

/// Inserts a block (code fence, table, rule, math) on its own lines at the
/// selection, separated from neighbouring paragraphs by blank lines.
fn insert_block(text: &str, sel: Range<usize>, block: &str, caret_in_block: usize) -> TextEdit {
    let before = &text[..sel.start];
    let after = &text[sel.end..];
    let mut lead = String::new();
    if !before.is_empty() && !before.ends_with("\n\n") {
        lead.push_str(if before.ends_with('\n') { "\n" } else { "\n\n" });
    }
    let mut trail = String::new();
    if !after.starts_with("\n\n") {
        trail.push_str(if after.starts_with('\n') { "\n" } else { "\n\n" });
        if after.is_empty() {
            trail = "\n".to_string();
        }
    }
    let new_text = format!("{lead}{block}{trail}");
    let at = sel.start + lead.len() + caret_in_block;
    TextEdit {
        range: sel,
        text: new_text,
        anchor: at,
        head: at,
    }
}

/// Wraps the selected lines in a code fence, or inserts an empty one.
pub fn code_block(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    if sel.is_empty() {
        let block = "```\n\n```";
        return Some(insert_block(text, sel, block, 3));
    }
    let span = line_span(text, sel);
    let inner = &text[span.clone()];
    let block = format!("```\n{inner}\n```");
    Some(insert_block(text, span, &block, 3))
}

/// Inserts a two column table and puts the caret in the first header cell.
pub fn table(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let block = "|  |  |\n|---|---|\n|  |  |";
    Some(insert_block(text, sel.end..sel.end, block, 2))
}

pub fn horizontal_rule(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let block = "---";
    Some(insert_block(text, sel.end..sel.end, block, block.len()))
}

pub fn math_block(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    if sel.is_empty() {
        return Some(insert_block(text, sel, "$$\n\n$$", 3));
    }
    let inner = &text[sel.clone()];
    let block = format!("$$\n{inner}\n$$");
    Some(insert_block(text, sel, &block, 3 + inner.len()))
}

/// Adds a footnote reference at the caret and its definition at the end of
/// the document, numbered after the footnotes that already exist.
pub fn footnote(text: &str, sel: Range<usize>) -> Option<TextEdit> {
    let mut n = 1;
    while text.contains(&format!("[^{n}]")) {
        n += 1;
    }
    let reference = format!("[^{n}]");
    let tail_sep = if text.ends_with("\n\n") {
        ""
    } else if text.ends_with('\n') {
        "\n"
    } else {
        "\n\n"
    };
    let definition = format!("{tail_sep}[^{n}]: ");
    // One edit spanning caret to end keeps undo as a single step.
    let after = &text[sel.end..];
    let new_text = format!("{reference}{after}{definition}");
    let caret = sel.start + new_text.len();
    Some(TextEdit {
        range: sel.start..text.len(),
        text: new_text,
        anchor: caret,
        head: caret,
    })
}

/// Runs `cmd` against `text`.
pub fn apply_format(text: &str, sel: Range<usize>, cmd: FormatCommand) -> Option<TextEdit> {
    match cmd {
        FormatCommand::Bold => toggle_inline(text, sel, "**"),
        FormatCommand::Italic => toggle_inline(text, sel, "*"),
        FormatCommand::Strikethrough => toggle_inline(text, sel, "~~"),
        FormatCommand::InlineCode => toggle_inline(text, sel, "`"),
        FormatCommand::Link => insert_link(text, sel),
        FormatCommand::Heading(level) => set_heading(text, sel, level),
        FormatCommand::Quote => toggle_block(text, sel, BlockKind::Quote),
        FormatCommand::BulletList => toggle_block(text, sel, BlockKind::Bullet),
        FormatCommand::OrderedList => toggle_block(text, sel, BlockKind::Ordered),
        FormatCommand::TaskList => toggle_block(text, sel, BlockKind::Task),
        FormatCommand::CodeBlock => code_block(text, sel),
        FormatCommand::Table => table(text, sel),
        FormatCommand::HorizontalRule => horizontal_rule(text, sel),
        FormatCommand::MathBlock => math_block(text, sel),
        FormatCommand::Footnote => footnote(text, sel),
    }
}

/// Characters a reader sees, for reading time: CJK characters count one each,
/// other text counts per word.
pub fn reading_units(text: &str) -> (usize, usize) {
    let mut cjk = 0usize;
    let mut words = 0usize;
    let mut in_word = false;
    for ch in text.chars() {
        if is_cjk(ch) {
            cjk += 1;
            in_word = false;
        } else if ch.is_alphanumeric() {
            if !in_word {
                words += 1;
                in_word = true;
            }
        } else {
            in_word = false;
        }
    }
    (cjk, words)
}

/// Minutes to read, at 400 CJK characters or 200 words per minute, rounded up.
pub fn reading_minutes(text: &str) -> usize {
    let (cjk, words) = reading_units(text);
    let minutes = cjk as f64 / 400.0 + words as f64 / 200.0;
    if cjk + words == 0 {
        0
    } else {
        (minutes.ceil() as usize).max(1)
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xAC00..=0xD7AF | 0x20000..=0x2FA1F)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str, edit: &TextEdit) -> String {
        let mut s = text.to_string();
        s.replace_range(edit.range.clone(), &edit.text);
        s
    }

    #[test]
    fn toggle_bold_wraps_and_unwraps() {
        let t = "hello world";
        let e = toggle_inline(t, 6..11, "**").unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "hello **world**");
        assert_eq!(&out[e.anchor..e.head], "world");
        let e2 = toggle_inline(&out, e.anchor..e.head, "**").unwrap();
        assert_eq!(apply(&out, &e2), t);
    }

    #[test]
    fn toggle_bold_keeps_whitespace_outside() {
        let t = "a  b c ";
        let e = toggle_inline(t, 1..7, "**").unwrap();
        assert_eq!(apply(t, &e), "a  **b c** ");
    }

    #[test]
    fn empty_selection_inserts_pair_and_removes_empty_pair() {
        let t = "ab";
        let e = toggle_inline(t, 1..1, "*").unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "a**b");
        assert_eq!(e.head, 2);
        let e2 = toggle_inline(&out, 2..2, "*").unwrap();
        assert_eq!(apply(&out, &e2), "ab");
    }

    #[test]
    fn italic_inside_bold_does_not_strip_bold() {
        let t = "**word**";
        let e = toggle_inline(t, 2..6, "*").unwrap();
        assert_eq!(apply(t, &e), "***word***");
    }

    #[test]
    fn link_from_text_and_url() {
        let t = "see docs";
        let e = insert_link(t, 4..8).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "see [docs]()");
        assert_eq!(e.head, out.len() - 1);
        let t = "https://a.b";
        let e = insert_link(t, 0..t.len()).unwrap();
        assert_eq!(apply(t, &e), "[](https://a.b)");
        assert_eq!(e.head, 1);
    }

    #[test]
    fn heading_set_change_and_toggle_off() {
        let t = "title\nbody";
        let e = set_heading(t, 2..2, 2).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "## title\nbody");
        assert_eq!(e.head, 5);
        let e = set_heading(&out, 4..4, 3).unwrap();
        let out2 = apply(&out, &e);
        assert_eq!(out2, "### title\nbody");
        let e = set_heading(&out2, 4..4, 3).unwrap();
        assert_eq!(apply(&out2, &e), "title\nbody");
    }

    #[test]
    fn block_toggles_on_multiple_lines() {
        let t = "a\nb\n\nc";
        let e = toggle_block(t, 0..t.len(), BlockKind::Ordered).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "1. a\n2. b\n\n3. c");
        let e = toggle_block(&out, 0..out.len(), BlockKind::Ordered).unwrap();
        assert_eq!(apply(&out, &e), t);

        let e = toggle_block(t, 0..1, BlockKind::Quote).unwrap();
        assert_eq!(apply(t, &e), "> a\nb\n\nc");
        let e = toggle_block("- a", 0..0, BlockKind::Task).unwrap();
        assert_eq!(apply("- a", &e), "- [ ] a");
        let e = toggle_block("- [x] a", 0..0, BlockKind::Task).unwrap();
        assert_eq!(apply("- [x] a", &e), "a");
    }

    #[test]
    fn enter_continues_and_ends_lists() {
        let t = "- one";
        let e = smart_newline(t, 5..5).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "- one\n- ");
        assert_eq!(e.head, out.len());
        let e = smart_newline(&out, out.len()..out.len()).unwrap();
        assert_eq!(apply(&out, &e), "- one\n");

        let t = "9. x";
        assert_eq!(apply(t, &smart_newline(t, 4..4).unwrap()), "9. x\n10. ");
        let t = "- [x] done";
        assert_eq!(apply(t, &smart_newline(t, 10..10).unwrap()), "- [x] done\n- [ ] ");
        let t = "> quote";
        assert_eq!(apply(t, &smart_newline(t, 7..7).unwrap()), "> quote\n> ");
        let t = "> ";
        assert_eq!(apply(t, &smart_newline(t, 2..2).unwrap()), "");
        let t = "  - nested\n  - ";
        let e = smart_newline(t, t.len()..t.len()).unwrap();
        assert_eq!(apply(t, &e), "  - nested\n- ");
        assert!(smart_newline("plain", 5..5).is_none());
        assert!(smart_newline("# Title", 7..7).is_none());
    }

    #[test]
    fn enter_in_code_fence_keeps_indent() {
        let t = "```\n    let a = 1;\n```";
        let caret = t.find(';').unwrap() + 1;
        let e = smart_newline(t, caret..caret).unwrap();
        assert_eq!(e.text, "\n    ");
        let t = "```\n- not a list";
        assert!(smart_newline(t, t.len()..t.len()).is_none());
        let t = "```\ncode\n```\n- item";
        assert!(smart_newline(t, t.len()..t.len()).is_some());
    }

    #[test]
    fn indent_and_outdent_list_items() {
        let t = "- a\n- b";
        let e = indent(t, 6..6).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "- a\n  - b");
        assert_eq!(e.head, 8);
        let e = outdent(&out, e.head..e.head).unwrap();
        assert_eq!(apply(&out, &e), t);
        let e = indent("text", 2..2).unwrap();
        assert_eq!(apply("text", &e), "te    xt");
    }

    #[test]
    fn move_and_duplicate_lines() {
        let t = "a\nb\nc";
        let e = move_lines(t, 2..2, true, 0).unwrap();
        assert_eq!(apply(t, &e), "b\na\nc");
        assert_eq!(e.head, 0);
        let e = move_lines(t, 2..2, false, 0).unwrap();
        assert_eq!(apply(t, &e), "a\nc\nb");
        assert_eq!(e.head, 4);
        assert!(move_lines(t, 0..0, true, 0).is_none());
        assert!(move_lines(t, 4..4, false, 0).is_none());
        assert!(move_lines(t, 2..2, true, 2).is_none());
        let e = duplicate_lines(t, 2..3).unwrap();
        assert_eq!(apply(t, &e), "a\nb\nb\nc");
        assert_eq!(e.anchor..e.head, 4..5);
    }

    #[test]
    fn blocks_get_blank_line_padding() {
        let t = "para";
        let e = code_block(t, 4..4).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "para\n\n```\n\n```\n");
        assert_eq!(&out[e.head - 3..e.head + 1], "```\n");
        let e = table("", 0..0).unwrap();
        assert_eq!(apply("", &e), "|  |  |\n|---|---|\n|  |  |\n");
        assert_eq!(e.head, 2);
        let t = "x\n\ny";
        let e = horizontal_rule(t, 1..1).unwrap();
        assert_eq!(apply(t, &e), "x\n\n---\n\ny");
    }

    #[test]
    fn footnote_numbers_and_definition() {
        let t = "text[^1]\n\n[^1]: one\n";
        let e = footnote(t, 4..4).unwrap();
        let out = apply(t, &e);
        assert_eq!(out, "text[^2][^1]\n\n[^1]: one\n\n[^2]: ");
        assert_eq!(e.head, out.len());
    }

    #[test]
    fn pasting_url_over_selection_makes_link() {
        let t = "read the docs";
        let e = paste_url_as_link(t, 9..13, " https://a.b/c ").unwrap();
        assert_eq!(apply(t, &e), "read the [docs](https://a.b/c)");
        assert!(paste_url_as_link(t, 9..9, "https://a.b").is_none());
        assert!(paste_url_as_link(t, 9..13, "not a url").is_none());
        assert!(paste_url_as_link("a\nb", 0..3, "https://a.b").is_none());
    }

    #[test]
    fn wrap_selection_with_typed_pairs() {
        let (o, c) = wrap_pair_for("(").unwrap();
        let e = wrap_selection("abc", 1..2, o, c).unwrap();
        assert_eq!(apply("abc", &e), "a(b)c");
        assert_eq!(e.anchor..e.head, 2..3);
        assert!(wrap_pair_for("a").is_none());
    }

    #[test]
    fn reading_time_counts_cjk_and_words() {
        assert_eq!(reading_minutes(""), 0);
        assert_eq!(reading_minutes("你好 world"), 1);
        assert_eq!(reading_units("你好 hello world"), (2, 2));
        assert_eq!(reading_minutes(&"字".repeat(801)), 3);
    }
}
