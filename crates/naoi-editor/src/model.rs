use ropey::Rope;
use std::ops::Range;
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete, UnicodeSegmentation};

#[derive(Clone, Debug)]
struct PreeditSession {
    start_byte: usize,
    original_text: String,
    anchor_before: usize,
    head_before: usize,
}

#[derive(Clone, Debug)]
struct EditEntry {
    offset: usize,
    old_text: String,
    new_text: String,
    anchor_before: usize,
    head_before: usize,
    anchor_after: usize,
    head_after: usize,
    coalescible: bool,
}

const MAX_UNDO_ENTRIES: usize = 2000;

/// Rope-backed text buffer with UTF-16 IME mapping, grapheme navigation, and coalescing undo.
pub(crate) struct EditorModel {
    rope: Rope,
    anchor: usize,
    head: usize,
    marked_range: Option<Range<usize>>,
    preedit_session: Option<PreeditSession>,
    undo_stack: Vec<EditEntry>,
    redo_stack: Vec<EditEntry>,
    coalesce_broken: bool,
    revision: u64,
}

impl EditorModel {
    pub(crate) fn new() -> Self {
        Self {
            rope: Rope::new(),
            anchor: 0,
            head: 0,
            marked_range: None,
            preedit_session: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            coalesce_broken: true,
            revision: 0,
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn rope(&self) -> &Rope {
        &self.rope
    }

    pub(crate) fn text(&self) -> String {
        self.rope.to_string()
    }

    pub(crate) fn set_text(&mut self, text: &str) {
        self.rope = Rope::from_str(text);
        let end = self.rope.len_bytes();
        self.anchor = end;
        self.head = end;
        self.marked_range = None;
        self.preedit_session = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.coalesce_broken = true;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn set_document(&mut self, text: &str, initial_caret: usize) {
        self.rope = Rope::from_str(text);
        let caret = self.clip_byte(initial_caret);
        self.anchor = caret;
        self.head = caret;
        self.marked_range = None;
        self.preedit_session = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.coalesce_broken = true;
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub(crate) fn len_utf16(&self) -> usize {
        self.rope.len_utf16_cu()
    }

    pub(crate) fn head(&self) -> usize {
        self.head
    }

    pub(crate) fn selected_range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub(crate) fn is_selection_reversed(&self) -> bool {
        self.head < self.anchor
    }

    pub(crate) fn marked_range(&self) -> Option<Range<usize>> {
        self.marked_range.clone()
    }

    pub(crate) fn has_ime_preedit(&self) -> bool {
        self.marked_range.is_some()
    }

    /// Counts non-whitespace extended Unicode grapheme clusters across the rope.
    pub(crate) fn char_count(&self) -> usize {
        let mut count = 0usize;
        for line in self.rope.lines() {
            if let Some(s) = line.as_str() {
                count += count_non_whitespace_graphemes(s);
            } else {
                let owned = line.to_string();
                count += count_non_whitespace_graphemes(&owned);
            }
        }
        count
    }

    /// Clamps `byte_idx` to the rope length and snaps left onto a UTF-8 char boundary.
    pub(crate) fn clip_byte(&self, byte_idx: usize) -> usize {
        let len = self.rope.len_bytes();
        let mut idx = byte_idx.min(len);
        while idx > 0 && idx < len && (self.rope.byte(idx) & 0xC0) == 0x80 {
            idx -= 1;
        }
        idx
    }

    /// Converts a UTF-8 byte offset in the rope to a UTF-16 code unit offset.
    pub(crate) fn byte_to_utf16(&self, byte_idx: usize) -> usize {
        let clipped = self.clip_byte(byte_idx);
        let char_idx = self.rope.byte_to_char(clipped);
        self.rope.char_to_utf16_cu(char_idx)
    }

    /// Converts a UTF-16 code unit offset to a UTF-8 byte offset on a valid char boundary.
    pub(crate) fn utf16_to_byte(&self, utf16_idx: usize) -> usize {
        let clamped = utf16_idx.min(self.rope.len_utf16_cu());
        let char_idx = self.rope.utf16_cu_to_char(clamped);
        self.rope.char_to_byte(char_idx)
    }

    pub(crate) fn utf16_range_to_bytes(&self, range_utf16: Range<usize>) -> Range<usize> {
        let a = self.utf16_to_byte(range_utf16.start);
        let b = self.utf16_to_byte(range_utf16.end);
        a.min(b)..a.max(b)
    }

    pub(crate) fn text_for_utf16_range(
        &self,
        range_utf16: Range<usize>,
    ) -> (Range<usize>, String) {
        let byte_range = self.utf16_range_to_bytes(range_utf16);
        let adjusted_utf16 =
            self.byte_to_utf16(byte_range.start)..self.byte_to_utf16(byte_range.end);
        let slice = self.rope.byte_slice(byte_range).to_string();
        (adjusted_utf16, slice)
    }

    pub(crate) fn set_selected_utf16_range(&mut self, range_utf16: Range<usize>) {
        let start = self.utf16_to_byte(range_utf16.start);
        let end = self.utf16_to_byte(range_utf16.end);
        self.anchor = start;
        self.head = end;
        self.coalesce_broken = true;
    }

    pub(crate) fn selected_text(&self) -> String {
        let range = self.selected_range();
        if range.is_empty() {
            String::new()
        } else {
            self.rope.byte_slice(range).to_string()
        }
    }

    pub(crate) fn replace_text_in_range(
        &mut self,
        replacement_utf16: Option<Range<usize>>,
        text: &str,
        coalescible_hint: bool,
    ) -> bool {
        let prev_marked = self.marked_range.take();
        let prev_session = self.preedit_session.take();

        let explicit_range = replacement_utf16.map(|r| self.utf16_range_to_bytes(r));
        let target_range = explicit_range
            .clone()
            .or_else(|| prev_marked.clone())
            .unwrap_or_else(|| self.selected_range());

        if let (Some(marked), Some(session)) = (prev_marked, prev_session) {
            if target_range == marked {
                let changed = self.rope.byte_slice(marked.clone()) != text;
                self.splice_rope(marked.clone(), text);
                let caret = marked.start + text.len();
                self.anchor = caret;
                self.head = caret;
                self.push_preedit_commit(session, text.to_string(), caret, caret);
                return changed;
            }

            if target_range.start >= marked.start && target_range.end <= marked.end {
                let changed = self.rope.byte_slice(target_range.clone()) != text;
                self.splice_rope(target_range.clone(), text);
                let new_end = marked.end - target_range.len() + text.len();
                let final_text = self.rope.byte_slice(marked.start..new_end).to_string();
                let caret = target_range.start + text.len();
                self.anchor = caret;
                self.head = caret;
                self.push_preedit_commit(session, final_text, caret, caret);
                return changed;
            }

            // Target is outside the prior marked region; commit the prior composition first.
            let old_marked_text = self.rope.byte_slice(marked.clone()).to_string();
            let marked_len = marked.len();
            self.push_preedit_commit(session, old_marked_text, marked.end, marked.end);
            let _ = marked_len;
        }

        let coalescible = coalescible_hint
            && explicit_range.is_none()
            && target_range.is_empty()
            && !text.is_empty()
            && !text.contains('\n');

        self.apply_tracked_edit(target_range, text, coalescible)
    }

    pub(crate) fn replace_and_mark_text_in_range(
        &mut self,
        replacement_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
    ) -> bool {
        let explicit_range = replacement_utf16.map(|r| self.utf16_range_to_bytes(r));

        if let Some(marked) = self.marked_range.clone() {
            let target_range = explicit_range.clone().unwrap_or_else(|| marked.clone());
            if target_range.start >= marked.start && target_range.end <= marked.end {
                let changed = self.rope.byte_slice(target_range.clone()) != new_text;
                self.splice_rope(target_range.clone(), new_text);
                let new_marked_end = marked.end - target_range.len() + new_text.len();

                if marked.start == new_marked_end {
                    self.marked_range = None;
                    self.anchor = marked.start;
                    self.head = marked.start;
                    if let Some(session) = self.preedit_session.take() {
                        self.push_preedit_commit(
                            session,
                            String::new(),
                            marked.start,
                            marked.start,
                        );
                    }
                } else {
                    self.marked_range = Some(marked.start..new_marked_end);
                    self.set_selection_from_relative_utf16(
                        target_range.start,
                        new_text,
                        new_selected_range_utf16,
                    );
                }
                return changed;
            }

            // Replacement range falls outside active preedit; commit active preedit first.
            self.unmark_text();
        }

        let target_range = explicit_range.unwrap_or_else(|| self.selected_range());
        let original_text = self.rope.byte_slice(target_range.clone()).to_string();
        let changed = original_text != new_text;
        let session = PreeditSession {
            start_byte: target_range.start,
            original_text,
            anchor_before: self.anchor,
            head_before: self.head,
        };

        self.splice_rope(target_range.clone(), new_text);

        if new_text.is_empty() {
            self.marked_range = None;
            self.anchor = target_range.start;
            self.head = target_range.start;
            self.push_preedit_commit(session, String::new(), target_range.start, target_range.start);
        } else {
            self.preedit_session = Some(session);
            self.marked_range = Some(target_range.start..target_range.start + new_text.len());
            self.set_selection_from_relative_utf16(
                target_range.start,
                new_text,
                new_selected_range_utf16,
            );
        }
        changed
    }

    pub(crate) fn unmark_text(&mut self) -> bool {
        let Some(marked) = self.marked_range.take() else {
            self.preedit_session = None;
            return false;
        };

        let end = self.clip_byte(marked.end);
        self.anchor = end;
        self.head = end;
        self.coalesce_broken = true;

        if let Some(session) = self.preedit_session.take() {
            let final_text = self.rope.byte_slice(marked.start..end).to_string();
            self.push_preedit_commit(session, final_text, end, end);
        }
        true
    }

    pub(crate) fn set_caret_byte(&mut self, byte_idx: usize, extend: bool) {
        self.unmark_text();
        let clipped = self.clip_byte(byte_idx);
        if extend {
            self.head = clipped;
        } else {
            self.anchor = clipped;
            self.head = clipped;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn select_word_at(&mut self, byte_idx: usize) {
        self.unmark_text();
        let idx = self.clip_byte(byte_idx);
        let line_idx = self.rope.byte_to_line(idx);
        let line_start = self.rope.line_to_byte(line_idx);
        let line_end = self.line_content_end_byte(line_idx);
        let line_str = self.rope.byte_slice(line_start..line_end).to_string();
        let local = idx.saturating_sub(line_start).min(line_str.len());

        let mut start = local;
        let mut end = local;
        for (seg_start, seg) in line_str.split_word_bound_indices() {
            let seg_end = seg_start + seg.len();
            if local >= seg_start && local <= seg_end {
                start = seg_start;
                end = seg_end;
                if local == seg_end && seg_end < line_str.len() {
                    continue;
                }
                break;
            }
        }
        self.anchor = line_start + start;
        self.head = line_start + end;
        self.coalesce_broken = true;
    }

    pub(crate) fn select_line_at(&mut self, byte_idx: usize) {
        self.unmark_text();
        let idx = self.clip_byte(byte_idx);
        let line_idx = self.rope.byte_to_line(idx);
        let line_start = self.rope.line_to_byte(line_idx);
        let line_end = self.line_content_end_byte(line_idx);
        self.anchor = line_start;
        self.head = line_end;
        self.coalesce_broken = true;
    }

    #[cfg(test)]
    pub(crate) fn move_left(&mut self, extend: bool) {
        self.unmark_text();
        if !extend && self.anchor != self.head {
            let start = self.selected_range().start;
            self.anchor = start;
            self.head = start;
        } else {
            let prev = prev_grapheme_boundary(&self.rope, self.head);
            self.head = prev;
            if !extend {
                self.anchor = prev;
            }
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_right(&mut self, extend: bool) {
        self.unmark_text();
        if !extend && self.anchor != self.head {
            let end = self.selected_range().end;
            self.anchor = end;
            self.head = end;
        } else {
            let next = next_grapheme_boundary(&self.rope, self.head);
            self.head = next;
            if !extend {
                self.anchor = next;
            }
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_to_line_start(&mut self, extend: bool) {
        self.unmark_text();
        let line_idx = self.rope.byte_to_line(self.head);
        let line_start = self.rope.line_to_byte(line_idx);
        self.head = line_start;
        if !extend {
            self.anchor = line_start;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_to_line_end(&mut self, extend: bool) {
        self.unmark_text();
        let line_idx = self.rope.byte_to_line(self.head);
        let line_end = self.line_content_end_byte(line_idx);
        self.head = line_end;
        if !extend {
            self.anchor = line_end;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_to_doc_end(&mut self, extend: bool) {
        self.unmark_text();
        let end = self.rope.len_bytes();
        self.head = end;
        if !extend {
            self.anchor = end;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_word_right(&mut self, extend: bool) {
        self.unmark_text();
        let target = next_word_boundary(&self.rope, self.head);
        self.head = target;
        if !extend {
            self.anchor = target;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn delete(&mut self) -> bool {
        self.unmark_text();
        let range = self.selected_range();
        if !range.is_empty() {
            return self.apply_tracked_edit(range, "", false);
        }
        if self.head >= self.rope.len_bytes() {
            return false;
        }
        let next = next_grapheme_boundary(&self.rope, self.head);
        self.apply_tracked_edit(self.head..next, "", false)
    }

    pub(crate) fn delete_word_forward(&mut self) -> bool {
        self.unmark_text();
        let range = self.selected_range();
        if !range.is_empty() {
            return self.apply_tracked_edit(range, "", false);
        }
        let next = next_word_boundary(&self.rope, self.head);
        if next == self.head {
            return false;
        }
        self.apply_tracked_edit(self.head..next, "", false)
    }

    pub(crate) fn delete_to_line_end(&mut self) -> bool {
        self.unmark_text();
        let range = self.selected_range();
        if !range.is_empty() {
            return self.apply_tracked_edit(range, "", false);
        }
        let line_idx = self.rope.byte_to_line(self.head);
        let line_end = self.line_content_end_byte(line_idx);
        if line_end == self.head {
            return false;
        }
        self.apply_tracked_edit(self.head..line_end, "", false)
    }

    pub(crate) fn insert_newline(&mut self) -> bool {
        self.unmark_text();
        let range = self.selected_range();
        self.apply_tracked_edit(range, "\n", false)
    }

    pub(crate) fn paste(&mut self, text: &str) -> bool {
        self.unmark_text();
        let range = self.selected_range();
        self.apply_tracked_edit(range, text, false)
    }

    pub(crate) fn cut(&mut self) -> Option<String> {
        self.unmark_text();
        let range = self.selected_range();
        if range.is_empty() {
            return None;
        }
        let cut_text = self.rope.byte_slice(range.clone()).to_string();
        self.apply_tracked_edit(range, "", false);
        Some(cut_text)
    }

    pub(crate) fn undo(&mut self) -> bool {
        self.unmark_text();
        let Some(entry) = self.undo_stack.pop() else {
            return false;
        };
        let end = entry.offset + entry.new_text.len();
        self.splice_rope(entry.offset..end, &entry.old_text);
        self.anchor = self.clip_byte(entry.anchor_before);
        self.head = self.clip_byte(entry.head_before);
        self.coalesce_broken = true;
        self.redo_stack.push(entry);
        true
    }

    pub(crate) fn redo(&mut self) -> bool {
        self.unmark_text();
        let Some(entry) = self.redo_stack.pop() else {
            return false;
        };
        let end = entry.offset + entry.old_text.len();
        self.splice_rope(entry.offset..end, &entry.new_text);
        self.anchor = self.clip_byte(entry.anchor_after);
        self.head = self.clip_byte(entry.head_after);
        self.coalesce_broken = true;
        self.undo_stack.push(entry);
        true
    }

    pub(crate) fn line_content_end_byte(&self, line_idx: usize) -> usize {
        if line_idx >= self.rope.len_lines() {
            return self.rope.len_bytes();
        }
        let line_start = self.rope.line_to_byte(line_idx);
        let slice = self.rope.line(line_idx);
        let mut len = slice.len_bytes();
        if len > 0 && slice.byte(len - 1) == b'\n' {
            len -= 1;
            if len > 0 && slice.byte(len - 1) == b'\r' {
                len -= 1;
            }
        }
        line_start + len
    }

    fn set_selection_from_relative_utf16(
        &mut self,
        base_byte: usize,
        new_text: &str,
        relative_utf16: Option<Range<usize>>,
    ) {
        if let Some(rel) = relative_utf16 {
            let start_rel = utf16_offset_to_utf8_in_str(new_text, rel.start);
            let end_rel = utf16_offset_to_utf8_in_str(new_text, rel.end);
            self.anchor = base_byte + start_rel;
            self.head = base_byte + end_rel;
        } else {
            let end = base_byte + new_text.len();
            self.anchor = end;
            self.head = end;
        }
    }

    pub(crate) fn splice_rope(&mut self, byte_range: Range<usize>, text: &str) {
        let start_byte = self.clip_byte(byte_range.start);
        let end_byte = self.clip_byte(byte_range.end.max(start_byte));
        let start_char = self.rope.byte_to_char(start_byte);
        let end_char = self.rope.byte_to_char(end_byte);
        if start_char < end_char {
            self.rope.remove(start_char..end_char);
        }
        if !text.is_empty() {
            self.rope.insert(start_char, text);
        }
        self.revision = self.revision.wrapping_add(1);
    }

    pub(crate) fn clamp_selection_min(&mut self, min_byte: usize) {
        let min_clipped = self.clip_byte(min_byte);
        if self.anchor < min_clipped {
            self.anchor = min_clipped;
        }
        if self.head < min_clipped {
            self.head = min_clipped;
        }
    }

    pub(crate) fn set_caret_byte_clamped(&mut self, byte_idx: usize, extend: bool, min_byte: usize) {
        let clamped_min = self.clip_byte(min_byte);
        self.set_caret_byte(byte_idx.max(clamped_min), extend);
        self.clamp_selection_min(clamped_min);
    }

    pub(crate) fn select_all_from(&mut self, min_byte: usize) {
        self.unmark_text();
        let start = self.clip_byte(min_byte);
        self.anchor = start;
        self.head = self.rope.len_bytes();
        self.coalesce_broken = true;
    }

    pub(crate) fn move_left_clamped(&mut self, extend: bool, min_byte: usize) {
        let start_limit = self.clip_byte(min_byte);
        self.unmark_text();
        if !extend && self.anchor != self.head {
            let start = self.selected_range().start.max(start_limit);
            self.anchor = start;
            self.head = start;
        } else {
            let prev = prev_grapheme_boundary(&self.rope, self.head).max(start_limit);
            self.head = prev;
            if !extend {
                self.anchor = prev;
            }
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_to_doc_start_clamped(&mut self, extend: bool, min_byte: usize) {
        let start_limit = self.clip_byte(min_byte);
        self.unmark_text();
        self.head = start_limit;
        if !extend {
            self.anchor = start_limit;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn move_to_line_start_clamped(&mut self, extend: bool, min_byte: usize) {
        let start_limit = self.clip_byte(min_byte);
        self.move_to_line_start(extend);
        if self.head < start_limit {
            self.head = start_limit;
            if !extend {
                self.anchor = start_limit;
            }
        }
    }

    pub(crate) fn move_word_left_clamped(&mut self, extend: bool, min_byte: usize) {
        let start_limit = self.clip_byte(min_byte);
        self.unmark_text();
        let target = prev_word_boundary(&self.rope, self.head).max(start_limit);
        self.head = target;
        if !extend {
            self.anchor = target;
        }
        self.coalesce_broken = true;
    }

    pub(crate) fn backspace_clamped(&mut self, min_byte: usize) -> bool {
        let start_limit = self.clip_byte(min_byte);
        self.unmark_text();
        let range = self.selected_range();
        if !range.is_empty() {
            let clamped = range.start.max(start_limit)..range.end.max(start_limit);
            if clamped.is_empty() {
                return false;
            }
            return self.apply_tracked_edit(clamped, "", false);
        }
        if self.head <= start_limit {
            return false;
        }
        let prev = prev_grapheme_boundary(&self.rope, self.head).max(start_limit);
        if prev >= self.head {
            return false;
        }
        self.apply_tracked_edit(prev..self.head, "", false)
    }

    pub(crate) fn delete_word_backward_clamped(&mut self, min_byte: usize) -> bool {
        let start_limit = self.clip_byte(min_byte);
        self.unmark_text();
        let range = self.selected_range();
        if !range.is_empty() {
            let clamped = range.start.max(start_limit)..range.end.max(start_limit);
            if clamped.is_empty() {
                return false;
            }
            return self.apply_tracked_edit(clamped, "", false);
        }
        if self.head <= start_limit {
            return false;
        }
        let prev = prev_word_boundary(&self.rope, self.head).max(start_limit);
        if prev >= self.head {
            return false;
        }
        self.apply_tracked_edit(prev..self.head, "", false)
    }

    pub(crate) fn delete_to_line_start_clamped(&mut self, min_byte: usize) -> bool {
        let start_limit = self.clip_byte(min_byte);
        self.unmark_text();
        let range = self.selected_range();
        if !range.is_empty() {
            let clamped = range.start.max(start_limit)..range.end.max(start_limit);
            if clamped.is_empty() {
                return false;
            }
            return self.apply_tracked_edit(clamped, "", false);
        }
        if self.head <= start_limit {
            return false;
        }
        let line_idx = self.rope.byte_to_line(self.head);
        let line_start = self.rope.line_to_byte(line_idx).max(start_limit);
        if line_start >= self.head {
            return false;
        }
        self.apply_tracked_edit(line_start..self.head, "", false)
    }

    pub(crate) fn apply_edit_at(
        &mut self,
        byte_range: Range<usize>,
        new_text: &str,
        preserve_caret_from: Option<usize>,
    ) -> bool {
        self.unmark_text();
        let start = self.clip_byte(byte_range.start);
        let end = self.clip_byte(byte_range.end.max(start));
        let old_len = end - start;
        let new_len = new_text.len();
        let changed = self.apply_tracked_edit(start..end, new_text, false);
        if changed && let Some(orig_caret) = preserve_caret_from {
            let adjusted = if orig_caret <= start {
                orig_caret
            } else if orig_caret >= end {
                (orig_caret as isize + (new_len as isize - old_len as isize)).max(0) as usize
            } else {
                start + new_len
            };
            let clipped = self.clip_byte(adjusted);
            self.anchor = clipped;
            self.head = clipped;
            if let Some(last) = self.undo_stack.last_mut() {
                last.anchor_after = clipped;
                last.head_after = clipped;
            }
        }
        changed
    }

    /// Applies one command edit as a single undo step and sets the selection it asks for.
    pub(crate) fn apply_text_edit(&mut self, edit: &crate::commands::TextEdit) -> bool {
        self.unmark_text();
        let changed = self.apply_tracked_edit(edit.range.clone(), &edit.text, false);
        let anchor = self.clip_byte(edit.anchor);
        let head = self.clip_byte(edit.head);
        self.anchor = anchor;
        self.head = head;
        self.coalesce_broken = true;
        if changed && let Some(last) = self.undo_stack.last_mut() {
            last.anchor_after = anchor;
            last.head_after = head;
        }
        changed
    }

    pub(crate) fn apply_batch_replace(&mut self, mut replacements: Vec<(Range<usize>, String)>) -> usize {
        self.unmark_text();
        if replacements.is_empty() {
            return 0;
        }
        replacements.sort_by_key(|(r, _)| r.start);
        let min_start = self.clip_byte(replacements[0].0.start);
        let max_end = self.clip_byte(replacements.last().map_or(min_start, |(r, _)| r.end));
        let original_span = self.rope.byte_slice(min_start..max_end).to_string();
        let mut rebuilt = String::with_capacity(original_span.len());
        let mut cursor = min_start;
        let mut count = 0usize;

        for (range, repl) in replacements {
            let s = self.clip_byte(range.start).max(cursor).min(max_end);
            let e = self.clip_byte(range.end).max(s).min(max_end);
            rebuilt.push_str(&original_span[(cursor - min_start)..(s - min_start)]);
            rebuilt.push_str(&repl);
            cursor = e;
            count += 1;
        }
        rebuilt.push_str(&original_span[(cursor - min_start)..]);

        self.apply_tracked_edit(min_start..max_end, &rebuilt, false);
        count
    }

    pub(crate) fn update_front_matter_prefix(
        &mut self,
        new_full_text: &str,
        old_body_start: usize,
        new_body_start: usize,
    ) -> bool {
        self.unmark_text();
        let old_len = self.rope.len_bytes();
        let old_bs = self.clip_byte(old_body_start.min(old_len));
        let new_bs = new_body_start.min(new_full_text.len());
        let old_prefix = self.rope.byte_slice(0..old_bs).to_string();
        let new_prefix = &new_full_text[..new_bs];
        let body_matches = self.rope.byte_slice(old_bs..) == new_full_text[new_bs..];

        if body_matches {
            if old_prefix == new_prefix {
                return false;
            }
            self.splice_rope(0..old_bs, new_prefix);
            let delta = new_bs as isize - old_bs as isize;
            let shift = |pos: usize| -> usize {
                if pos < old_bs {
                    new_bs
                } else {
                    (pos as isize + delta).max(new_bs as isize) as usize
                }
            };
            self.anchor = self.clip_byte(shift(self.anchor));
            self.head = self.clip_byte(shift(self.head));

            let shift_entry = |entry: &mut EditEntry| -> bool {
                if entry.offset < old_bs {
                    return false;
                }
                entry.offset = (entry.offset as isize + delta).max(new_bs as isize) as usize;
                entry.anchor_before = shift(entry.anchor_before);
                entry.head_before = shift(entry.head_before);
                entry.anchor_after = shift(entry.anchor_after);
                entry.head_after = shift(entry.head_after);
                true
            };
            self.undo_stack.retain_mut(shift_entry);
            self.redo_stack.retain_mut(shift_entry);
            self.coalesce_broken = true;
            return true;
        }

        let old_text = self.rope.to_string();
        if old_text == new_full_text {
            return false;
        }
        let rel_head = self.head.saturating_sub(old_bs);
        self.set_document(new_full_text, new_bs + rel_head);
        true
    }

    fn apply_tracked_edit(
        &mut self,
        byte_range: Range<usize>,
        new_text: &str,
        coalescible: bool,
    ) -> bool {
        let start = self.clip_byte(byte_range.start);
        let end = self.clip_byte(byte_range.end.max(start));
        let old_text = self.rope.byte_slice(start..end).to_string();
        if old_text == new_text {
            let caret = start + new_text.len();
            self.anchor = caret;
            self.head = caret;
            self.coalesce_broken = true;
            return false;
        }

        let anchor_before = self.anchor;
        let head_before = self.head;
        self.splice_rope(start..end, new_text);
        let caret = start + new_text.len();
        self.anchor = caret;
        self.head = caret;
        self.redo_stack.clear();

        let coalesced = if coalescible && !self.coalesce_broken {
            if let Some(last) = self.undo_stack.last_mut() {
                if last.coalescible
                    && last.old_text.is_empty()
                    && old_text.is_empty()
                    && last.offset + last.new_text.len() == start
                {
                    last.new_text.push_str(new_text);
                    last.anchor_after = caret;
                    last.head_after = caret;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        } else {
            false
        };

        if !coalesced {
            self.undo_stack.push(EditEntry {
                offset: start,
                old_text,
                new_text: new_text.to_string(),
                anchor_before,
                head_before,
                anchor_after: caret,
                head_after: caret,
                coalescible,
            });
            if self.undo_stack.len() > MAX_UNDO_ENTRIES {
                let overflow = self.undo_stack.len() - MAX_UNDO_ENTRIES;
                self.undo_stack.drain(0..overflow);
            }
        }
        self.coalesce_broken = !coalescible;
        true
    }

    fn push_preedit_commit(
        &mut self,
        session: PreeditSession,
        final_text: String,
        anchor_after: usize,
        head_after: usize,
    ) {
        self.coalesce_broken = true;
        if session.original_text == final_text {
            return;
        }
        self.redo_stack.clear();
        self.undo_stack.push(EditEntry {
            offset: session.start_byte,
            old_text: session.original_text,
            new_text: final_text,
            anchor_before: session.anchor_before,
            head_before: session.head_before,
            anchor_after,
            head_after,
            coalescible: false,
        });
        if self.undo_stack.len() > MAX_UNDO_ENTRIES {
            let overflow = self.undo_stack.len() - MAX_UNDO_ENTRIES;
            self.undo_stack.drain(0..overflow);
        }
    }
}

fn count_non_whitespace_graphemes(text: &str) -> usize {
    text.graphemes(true)
        .filter(|g| !g.chars().all(char::is_whitespace))
        .count()
}

fn utf16_offset_to_utf8_in_str(s: &str, utf16_offset: usize) -> usize {
    let mut utf16 = 0usize;
    for (byte_idx, ch) in s.char_indices() {
        if utf16 >= utf16_offset {
            return byte_idx;
        }
        utf16 += ch.len_utf16();
    }
    s.len()
}

pub(crate) fn prev_grapheme_boundary(rope: &Rope, byte_idx: usize) -> usize {
    let len = rope.len_bytes();
    let mut offset = byte_idx.min(len);
    while offset > 0 && offset < len && (rope.byte(offset) & 0xC0) == 0x80 {
        offset -= 1;
    }
    if offset == 0 {
        return 0;
    }
    let mut cursor = GraphemeCursor::new(offset, len, true);
    let (mut chunk, mut chunk_start, _, _) = rope.chunk_at_byte(offset - 1);
    loop {
        match cursor.prev_boundary(chunk, chunk_start) {
            Ok(boundary) => return boundary.unwrap_or(0),
            Err(GraphemeIncomplete::PrevChunk) => {
                if chunk_start == 0 {
                    return 0;
                }
                (chunk, chunk_start, _, _) = rope.chunk_at_byte(chunk_start - 1);
            }
            Err(GraphemeIncomplete::PreContext(end)) => {
                if end == 0 {
                    cursor.provide_context("", 0);
                } else {
                    let (ctx, ctx_start, _, _) = rope.chunk_at_byte(end - 1);
                    cursor.provide_context(ctx, ctx_start);
                }
            }
            Err(_) => return offset.saturating_sub(1),
        }
    }
}

pub(crate) fn next_grapheme_boundary(rope: &Rope, byte_idx: usize) -> usize {
    let len = rope.len_bytes();
    let mut offset = byte_idx.min(len);
    while offset > 0 && offset < len && (rope.byte(offset) & 0xC0) == 0x80 {
        offset -= 1;
    }
    if offset >= len {
        return len;
    }
    let mut cursor = GraphemeCursor::new(offset, len, true);
    let (mut chunk, mut chunk_start, _, _) = rope.chunk_at_byte(offset);
    loop {
        match cursor.next_boundary(chunk, chunk_start) {
            Ok(boundary) => return boundary.unwrap_or(len),
            Err(GraphemeIncomplete::NextChunk) => {
                let next_byte = chunk_start + chunk.len();
                if next_byte >= len {
                    return len;
                }
                (chunk, chunk_start, _, _) = rope.chunk_at_byte(next_byte);
            }
            Err(GraphemeIncomplete::PreContext(end)) => {
                if end == 0 {
                    cursor.provide_context("", 0);
                } else {
                    let (ctx, ctx_start, _, _) = rope.chunk_at_byte(end - 1);
                    cursor.provide_context(ctx, ctx_start);
                }
            }
            Err(_) => return len.min(offset + 1),
        }
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn prev_word_boundary(rope: &Rope, byte_idx: usize) -> usize {
    let mut idx = byte_idx.min(rope.len_bytes());
    if idx == 0 {
        return 0;
    }
    let line_idx = rope.byte_to_line(idx);
    let line_start = rope.line_to_byte(line_idx);
    if idx == line_start {
        return prev_grapheme_boundary(rope, idx);
    }
    let prefix = rope.byte_slice(line_start..idx).to_string();
    let mut chars = prefix.char_indices().rev().peekable();
    while let Some(&(pos, ch)) = chars.peek() {
        if is_word_char(ch) {
            break;
        }
        idx = line_start + pos;
        chars.next();
    }
    while let Some(&(pos, ch)) = chars.peek() {
        if !is_word_char(ch) {
            break;
        }
        idx = line_start + pos;
        chars.next();
    }
    idx
}

fn next_word_boundary(rope: &Rope, byte_idx: usize) -> usize {
    let len = rope.len_bytes();
    let idx = byte_idx.min(len);
    if idx >= len {
        return len;
    }
    let line_idx = rope.byte_to_line(idx);
    let line_start = rope.line_to_byte(line_idx);
    let line_end = {
        let slice = rope.line(line_idx);
        let mut l = slice.len_bytes();
        if l > 0 && slice.byte(l - 1) == b'\n' {
            l -= 1;
            if l > 0 && slice.byte(l - 1) == b'\r' {
                l -= 1;
            }
        }
        line_start + l
    };
    if idx >= line_end {
        return next_grapheme_boundary(rope, idx);
    }
    let suffix = rope.byte_slice(idx..line_end).to_string();
    let mut chars = suffix.char_indices().peekable();
    let mut offset = 0usize;
    while let Some(&(pos, ch)) = chars.peek() {
        if is_word_char(ch) {
            break;
        }
        chars.next();
        offset = pos + ch.len_utf8();
    }
    while let Some(&(pos, ch)) = chars.peek() {
        if !is_word_char(ch) {
            break;
        }
        chars.next();
        offset = pos + ch.len_utf8();
    }
    idx + offset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_bidirectional_mapping_with_cjk_and_emoji_surrogates() {
        let mut model = EditorModel::new();
        model.set_text("A中🦀Z");
        // Byte offsets: A(0..1), 中(1..4), 🦀(4..8), Z(8..9)
        // UTF-16 offsets: A(0..1), 中(1..2), 🦀(2..4), Z(4..5)
        assert_eq!(model.len_bytes(), 9);
        assert_eq!(model.len_utf16(), 5);

        assert_eq!(model.byte_to_utf16(0), 0);
        assert_eq!(model.byte_to_utf16(1), 1);
        assert_eq!(model.byte_to_utf16(4), 2);
        assert_eq!(model.byte_to_utf16(8), 4);
        assert_eq!(model.byte_to_utf16(9), 5);

        assert_eq!(model.utf16_to_byte(0), 0);
        assert_eq!(model.utf16_to_byte(1), 1);
        assert_eq!(model.utf16_to_byte(2), 4);
        assert_eq!(model.utf16_to_byte(4), 8);
        assert_eq!(model.utf16_to_byte(5), 9);

        // Mid-surrogate and out-of-bounds clamping never panics.
        assert_eq!(model.utf16_to_byte(3), 4);
        assert_eq!(model.utf16_to_byte(999), 9);
        assert_eq!(model.byte_to_utf16(5), 2);
        assert_eq!(model.byte_to_utf16(999), 5);

        let (adjusted, text) = model.text_for_utf16_range(2..4);
        assert_eq!(adjusted, 2..4);
        assert_eq!(text, "🦀");
    }

    #[test]
    fn char_count_counts_non_whitespace_graphemes() {
        let mut model = EditorModel::new();
        model.set_text("");
        assert_eq!(model.char_count(), 0);

        model.set_text("   \t\n\u{3000} ");
        assert_eq!(model.char_count(), 0);

        model.set_text("今天想写点什么");
        assert_eq!(model.char_count(), 7);

        model.set_text("Hello world\n  你好 🦀 👨‍👩‍👧 ");
        // H e l l o w o r l d (10) + 你 好 (2) + 🦀 (1) + 👨‍👩‍👧 (1) = 14
        assert_eq!(model.char_count(), 14);
    }

    #[test]
    fn undo_coalesces_consecutive_inserts_and_separates_on_boundary() {
        let mut model = EditorModel::new();
        for ch in ["h", "e", "l", "l", "o"] {
            model.replace_text_in_range(None, ch, true);
        }
        assert_eq!(model.text(), "hello");
        assert!(model.undo());
        assert_eq!(model.text(), "");
        assert!(model.redo());
        assert_eq!(model.text(), "hello");

        model.move_left(false);
        model.move_right(false);
        for ch in [" ", "a", "b"] {
            model.replace_text_in_range(None, ch, true);
        }
        assert_eq!(model.text(), "hello ab");
        assert!(model.undo());
        assert_eq!(model.text(), "hello");
        assert!(model.undo());
        assert_eq!(model.text(), "");
    }

    #[test]
    fn ime_preedit_cancel_and_unmark_semantics() {
        let mut model = EditorModel::new();
        model.set_text("A🦀");
        model.replace_and_mark_text_in_range(None, "ni", Some(2..2));
        assert!(model.has_ime_preedit());
        assert_eq!(model.text(), "A🦀ni");

        // Cancel preedit leaves no undo entry.
        model.replace_and_mark_text_in_range(None, "", None);
        assert!(!model.has_ime_preedit());
        assert_eq!(model.text(), "A🦀");
        assert!(!model.undo());

        // Compose then unmark retains text as one undo entry.
        model.replace_and_mark_text_in_range(None, "ni", None);
        model.replace_and_mark_text_in_range(None, "你好", None);
        assert!(model.unmark_text());
        assert!(!model.has_ime_preedit());
        assert_eq!(model.text(), "A🦀你好");
        assert!(model.undo());
        assert_eq!(model.text(), "A🦀");
    }
}
