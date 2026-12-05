pub mod commands;
mod highlight;
mod layout;
mod live;
mod math;
mod model;

use gpui_kit::{
    App, Bounds, BoxShadow, ClipboardEntry, ClipboardItem, Context, ElementInputHandler,
    EntityInputHandler, ExternalPaths, FocusHandle, Focusable, Hsla, InteractiveElement,
    IntoElement, KeyBinding, KeyBindingContextPredicate, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, OperatingSystem, ParentElement, Pixels, Point, Render,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, TestSupportExt,
    UTF16Selection, Window, canvas, div, point, prelude::FluentBuilder, px, rgb, rgba, size,
    EventEmitter,
};
use layout::{EditorLayout, LayoutParams, PaintParams};
use math::MathRenderCache;
use model::EditorModel;
pub use commands::FormatCommand;
use naoi_md::{
    DiffChangeKind, FrontMatterSpan, GutterHunk, InlineDiffKind, ParagraphDiff, ParsedDocument,
};
use naoi_theme::{ResolvedPalette, ThemeMode};
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

const EDITOR_CONTEXT: &str = "NaoiEditor";
const DEFAULT_PLACEHOLDER: &str = "今天想写点什么";

pub mod actions {
    gpui_kit::actions!(
        naoi_editor,
        [
            MoveLeft,
            MoveRight,
            MoveUp,
            MoveDown,
            MoveToBeginningOfLine,
            MoveToEndOfLine,
            MoveToBeginning,
            MoveToEnd,
            MoveToPreviousWordStart,
            MoveToNextWordEnd,
            MovePageUp,
            MovePageDown,
            SelectLeft,
            SelectRight,
            SelectUp,
            SelectDown,
            SelectToBeginningOfLine,
            SelectToEndOfLine,
            SelectToBeginning,
            SelectToEnd,
            SelectToPreviousWordStart,
            SelectToNextWordEnd,
            SelectPageUp,
            SelectPageDown,
            SelectAll,
            Backspace,
            Delete,
            DeleteToPreviousWordStart,
            DeleteToNextWordEnd,
            DeleteToBeginningOfLine,
            DeleteToEndOfLine,
            InsertNewline,
            Copy,
            Cut,
            Paste,
            Undo,
            Redo,
            ToggleSourceMode,
            ExitVersionDiff,
            InsertLineBreak,
            ToggleBold,
            ToggleItalic,
            ToggleStrikethrough,
            ToggleInlineCode,
            InsertLink,
            SetParagraph,
            SetHeading1,
            SetHeading2,
            SetHeading3,
            SetHeading4,
            SetHeading5,
            SetHeading6,
            ToggleQuote,
            ToggleBulletList,
            ToggleOrderedList,
            ToggleTaskList,
            InsertCodeBlock,
            InsertTable,
            Indent,
            Outdent,
            MoveLineUp,
            MoveLineDown,
            DuplicateLine,
            SelectLine,
        ]
    );
}

/// Reads the bytes of an image file for the editor.
pub type ImageLoader = Arc<dyn Fn(&Path) -> Option<Vec<u8>> + Send + Sync>;

/// Visual styling parameters passed to [`NaoiEditor`].
#[derive(Clone, Debug, PartialEq)]
pub struct EditorStyle {
    pub bg: Hsla,
    pub text: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub selection: Hsla,
    pub font_family: SharedString,
    pub font_size_px: f32,
    pub line_height_ratio: f32,
    pub max_width_px: Option<f32>,
    pub bg_surface: Hsla,
    pub bg_overlay: Hsla,
    pub bg_hover: Hsla,
    pub border: Hsla,
    pub shadow_overlay: Hsla,
    pub alert_note: Hsla,
    pub alert_tip: Hsla,
    pub alert_important: Hsla,
    pub alert_warning: Hsla,
    pub alert_caution: Hsla,
    pub diff_added: Hsla,
    pub diff_modified: Hsla,
    pub diff_deleted: Hsla,
    pub code_bg: Hsla,
    pub link_color: Hsla,
    pub is_dark: bool,
}

impl Default for EditorStyle {
    fn default() -> Self {
        let accent: Hsla = rgb(0xC8743C).into();
        let bg_surface: Hsla = rgb(0xF2ECE1).into();
        Self {
            bg: rgb(0xFAF6EF).into(),
            text: rgb(0x3B3530).into(),
            text_muted: rgb(0x9A8F84).into(),
            accent,
            selection: rgba(0xC8743C2E).into(),
            font_family: SharedString::new_static("JetBrains Mono"),
            font_size_px: 17.0,
            line_height_ratio: 1.8,
            max_width_px: None,
            bg_surface,
            bg_overlay: rgb(0xEFE7DA).into(),
            bg_hover: rgb(0xE9DFCF).into(),
            border: rgb(0xE3DACB).into(),
            shadow_overlay: rgba(0x503C2814).into(),
            alert_note: rgb(0x5E8C8A).into(),
            alert_tip: rgb(0x6E8F6B).into(),
            alert_important: rgb(0xC8743C).into(),
            alert_warning: rgb(0xC98A3B).into(),
            alert_caution: rgb(0xB8584A).into(),
            diff_added: rgb(0x6E8F6B).into(),
            diff_modified: rgb(0xC98A3B).into(),
            diff_deleted: rgb(0xB8584A).into(),
            code_bg: bg_surface,
            link_color: accent,
            is_dark: false,
        }
    }
}

impl EditorStyle {
    /// Builds an [`EditorStyle`] directly from a resolved theme palette.
    pub fn from_palette(palette: &ResolvedPalette, focus_mode: bool) -> Self {
        Self {
            bg: palette.bg_editor,
            text: palette.text,
            text_muted: palette.text_muted,
            accent: palette.accent,
            selection: palette.selection,
            font_family: palette.editor_font_family.clone(),
            font_size_px: palette.editor_font_size_px,
            line_height_ratio: palette.editor_line_height,
            max_width_px: if focus_mode { Some(680.0) } else { None },
            bg_surface: palette.bg_surface,
            bg_overlay: palette.bg_overlay,
            bg_hover: palette.bg_hover,
            border: palette.border,
            shadow_overlay: palette.shadow_overlay,
            alert_note: palette.alert_note,
            alert_tip: palette.alert_tip,
            alert_important: palette.alert_important,
            alert_warning: palette.alert_warning,
            alert_caution: palette.alert_caution,
            diff_added: palette.diff_added,
            diff_modified: palette.diff_modified,
            diff_deleted: palette.diff_deleted,
            code_bg: palette.bg_surface,
            link_color: palette.accent,
            is_dark: palette.mode == ThemeMode::Night,
        }
    }
}

/// Upload state tracked per placeholder token for inline image rendering.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageUploadStatus {
    Uploading { percent: u8 },
    Failed { error: String },
}

/// Find and replace session state inside [`NaoiEditor`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FindReplaceState {
    pub open: bool,
    pub query: String,
    pub replacement: String,
    pub case_sensitive: bool,
    pub matches: Vec<Range<usize>>,
    pub active_match: Option<usize>,
}

/// Events emitted by [`NaoiEditor`] to its parent view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorEvent {
    BufferChanged,
    SavedStateChanged { saving: bool },
    SourceModeToggled { source_mode: bool },
    LinkClicked { url: String },
    ImagePasteRequested {
        bytes: Vec<u8>,
        ext: String,
        insert_byte_offset: usize,
    },
    RetryImageUpload { token: String },
    ExitVersionDiff,
}

#[derive(Clone)]
struct HoveredFootnote {
    label: String,
    text: String,
    rect: Bounds<Pixels>,
}

#[derive(Clone)]
struct VersionDiffState {
    diffs: Vec<ParagraphDiff>,
}

/// Rope-backed Markdown editor with Typora-style live rendering, IME support, and diff overlays.
pub struct NaoiEditor {
    model: EditorModel,
    layout: EditorLayout,
    style: EditorStyle,
    placeholder: SharedString,
    source_mode: bool,
    hide_front_matter: bool,
    paragraph_focus: bool,
    typewriter_mode: bool,
    front_matter: Option<FrontMatterSpan>,
    parsed: ParsedDocument,
    article_dir: Option<PathBuf>,
    upload_statuses: HashMap<String, ImageUploadStatus>,
    image_preview_paths: HashMap<String, PathBuf>,
    math_cache: MathRenderCache,
    find_state: FindReplaceState,
    diff_base: Option<String>,
    gutter_hunks: Vec<GutterHunk>,
    active_gutter_popover: Option<usize>,
    version_diff: Option<VersionDiffState>,
    hovered_link: Option<Range<usize>>,
    hovered_footnote: Option<HoveredFootnote>,
    focus_handle: FocusHandle,
    scroll_offset_y: Pixels,
    preferred_x: Option<Pixels>,
    selecting: bool,
    last_bounds: Option<Bounds<Pixels>>,
    pending_scroll_byte: Option<usize>,
    pending_scroll_center: bool,
    reading_minutes: usize,
}

impl NaoiEditor {
    /// Creates a new editor instance with default styling and Step 0 placeholder text.
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let style = EditorStyle::default();
        Self {
            model: EditorModel::new(),
            layout: EditorLayout::new(&style),
            style,
            placeholder: SharedString::new_static(DEFAULT_PLACEHOLDER),
            source_mode: false,
            hide_front_matter: true,
            paragraph_focus: false,
            typewriter_mode: false,
            front_matter: None,
            parsed: ParsedDocument::default(),
            article_dir: None,
            upload_statuses: HashMap::new(),
            image_preview_paths: HashMap::new(),
            math_cache: MathRenderCache::new(),
            find_state: FindReplaceState::default(),
            diff_base: None,
            gutter_hunks: Vec::new(),
            active_gutter_popover: None,
            version_diff: None,
            hovered_link: None,
            hovered_footnote: None,
            focus_handle: cx.focus_handle(),
            scroll_offset_y: px(0.0),
            preferred_x: None,
            selecting: false,
            last_bounds: None,
            pending_scroll_byte: None,
            pending_scroll_center: false,
            reading_minutes: 0,
        }
    }

    /// Runs a formatting command on the current selection as one undo step.
    pub fn apply_format(&mut self, cmd: FormatCommand, cx: &mut Context<Self>) -> bool {
        if self.version_diff.is_some() {
            return false;
        }
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        let text = self.model.text();
        let Some(edit) = commands::apply_format(&text, self.model.selected_range(), cmd) else {
            return false;
        };
        if edit.range.start < min_byte {
            return false;
        }
        let changed = self.model.apply_text_edit(&edit);
        self.after_programmatic_edit(changed, cx);
        changed
    }

    fn run_format(&mut self, cmd: FormatCommand, window: &mut Window, cx: &mut Context<Self>) {
        if self.apply_format(cmd, cx) {
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    fn run_line_edit(
        &mut self,
        f: impl FnOnce(&str, Range<usize>, usize) -> Option<commands::TextEdit>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.version_diff.is_some() {
            return;
        }
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        let text = self.model.text();
        let Some(edit) = f(&text, self.model.selected_range(), min_byte) else {
            return;
        };
        if edit.range.start < min_byte {
            return;
        }
        let changed = self.model.apply_text_edit(&edit);
        self.after_text_edit(changed, window, cx);
    }

    /// Visible characters in the current selection, counted like [`Self::char_count`].
    pub fn selection_char_count(&self) -> usize {
        let sel = self.model.selected_range();
        if sel.is_empty() {
            return 0;
        }
        self.model
            .selected_text()
            .chars()
            .filter(|c| !c.is_whitespace())
            .count()
    }

    /// Estimated minutes to read the body, without front matter.
    pub fn reading_minutes(&self) -> usize {
        self.reading_minutes
    }

    /// Builder helper to initialize the editor with starting text.
    pub fn with_text(mut self, text: impl AsRef<str>, _cx: &mut Context<Self>) -> Self {
        self.model.set_text(text.as_ref());
        self.refresh_parsed_and_derived();
        self.layout.mark_dirty();
        self.scroll_offset_y = px(0.0);
        self.preferred_x = None;
        self
    }

    /// Replaces the entire buffer contents and resets selection and undo history.
    pub fn set_text(&mut self, text: impl AsRef<str>, cx: &mut Context<Self>) {
        self.model.set_text(text.as_ref());
        self.refresh_parsed_and_derived();
        self.layout.mark_dirty();
        self.scroll_offset_y = px(0.0);
        self.preferred_x = None;
        self.active_gutter_popover = None;
        cx.emit(EditorEvent::BufferChanged);
        cx.notify();
    }

    /// Loads a full document (preserving Front Matter in Rope) and places the caret at body start.
    pub fn set_document(&mut self, full_text: impl AsRef<str>, cx: &mut Context<Self>) {
        let s = full_text.as_ref();
        let fm = naoi_md::split_front_matter(s);
        let initial_caret = if !self.source_mode && self.hide_front_matter {
            fm.as_ref().map_or(0, |span| span.body_start)
        } else {
            0
        };
        self.model.set_document(s, initial_caret);
        self.refresh_parsed_and_derived();
        self.layout.mark_dirty();
        self.scroll_offset_y = px(0.0);
        self.preferred_x = None;
        self.active_gutter_popover = None;
        self.hovered_link = None;
        self.hovered_footnote = None;
        cx.emit(EditorEvent::BufferChanged);
        cx.notify();
    }

    /// Updates only the Front Matter prefix when edited from an external Info Card,
    /// keeping the body text, body cursor position, and body undo history intact.
    pub fn update_front_matter_prefix(
        &mut self,
        new_full_text: impl AsRef<str>,
        cx: &mut Context<Self>,
    ) {
        let new_text = new_full_text.as_ref();
        let old_bs = self.body_start();
        let new_bs = naoi_md::split_front_matter(new_text).map_or(0, |span| span.body_start);
        if self
            .model
            .update_front_matter_prefix(new_text, old_bs, new_bs)
        {
            self.refresh_parsed_and_derived();
            self.layout.mark_dirty();
            cx.emit(EditorEvent::BufferChanged);
            cx.notify();
        }
    }

    /// Controls whether Front Matter lines are visible in live-preview mode.
    pub fn set_front_matter_visible_in_editor(
        &mut self,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let new_hide = !visible;
        if self.hide_front_matter == new_hide {
            return;
        }
        self.hide_front_matter = new_hide;
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        self.recompute_find_matches();
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Reports whether Front Matter is currently visible inside the editor.
    pub fn is_front_matter_visible_in_editor(&self) -> bool {
        self.source_mode || !self.hide_front_matter
    }

    /// Returns the byte offset where Markdown body content starts (after Front Matter, or `0`).
    pub fn body_start(&self) -> usize {
        self.front_matter.as_ref().map_or(0, |fm| fm.body_start)
    }

    /// Returns the parsed Markdown structure (with absolute byte offsets into the full buffer).
    pub fn parsed_document(&self) -> &ParsedDocument {
        &self.parsed
    }

    /// Returns the full buffer contents as a UTF-8 string.
    pub fn text(&self) -> String {
        self.model.text()
    }

    /// Updates the placeholder shown when the buffer is empty.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    /// Returns the active placeholder string.
    pub fn placeholder(&self) -> &SharedString {
        &self.placeholder
    }

    /// Updates editor colors, typography, and optional max prose column width.
    pub fn set_style(&mut self, style: EditorStyle, cx: &mut Context<Self>) {
        self.style = style;
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Returns the current editor style.
    pub fn style(&self) -> &EditorStyle {
        &self.style
    }

    /// Toggles whole-document source mode and emits [`EditorEvent::SourceModeToggled`].
    pub fn toggle_source_mode(&mut self, cx: &mut Context<Self>) {
        self.source_mode = !self.source_mode;
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        self.layout.mark_dirty();
        cx.emit(EditorEvent::SourceModeToggled {
            source_mode: self.source_mode,
        });
        cx.notify();
    }

    /// Reports whether whole-document source mode is active.
    pub fn is_source_mode(&self) -> bool {
        self.source_mode
    }

    /// Returns the count of non-whitespace Unicode grapheme clusters in the buffer.
    pub fn char_count(&self) -> usize {
        self.model.char_count()
    }

    /// Reports whether an OS IME composition preedit range is currently active.
    pub fn has_ime_preedit(&self) -> bool {
        self.model.has_ime_preedit()
    }

    /// Returns the current caret head byte offset in the Rope buffer.
    pub fn caret_byte(&self) -> usize {
        self.model.head()
    }

    /// Moves the caret to `byte_offset` (clamped to body when Front Matter is hidden) and scrolls into view.
    pub fn set_caret_byte(&mut self, byte_offset: usize, cx: &mut Context<Self>) {
        let min_byte = self.editable_start_byte();
        self.model.set_caret_byte_clamped(byte_offset, false, min_byte);
        self.pending_scroll_byte = Some(self.model.head());
        self.pending_scroll_center = self.typewriter_mode;
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Returns the current vertical scroll offset in pixels.
    pub fn scroll_offset_y(&self) -> Pixels {
        self.scroll_offset_y
    }

    /// Restores the vertical scroll offset in pixels.
    pub fn set_scroll_offset_y(&mut self, y: Pixels, cx: &mut Context<Self>) {
        self.scroll_offset_y = y;
        self.clamp_scroll();
        self.sync_hitboxes();
        cx.notify();
    }

    /// Jumps caret and viewport scroll to `byte_offset` (for outline jumps and search).
    pub fn scroll_to_byte(&mut self, byte_offset: usize, cx: &mut Context<Self>) {
        let min_byte = self.editable_start_byte();
        self.model.set_caret_byte_clamped(byte_offset, false, min_byte);
        self.pending_scroll_byte = Some(self.model.head());
        self.pending_scroll_center = self.typewriter_mode;
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Inserts a Markdown snippet at `byte_offset` as an undoable edit.
    pub fn insert_markdown_at(
        &mut self,
        byte_offset: usize,
        snippet: &str,
        cx: &mut Context<Self>,
    ) {
        let min_byte = self.editable_start_byte();
        let pos = byte_offset.max(min_byte).min(self.model.len_bytes());
        let changed = self.model.apply_edit_at(pos..pos, snippet, None);
        if changed {
            self.after_programmatic_edit(true, cx);
        }
    }

    /// Replaces how image files are read. `None` reads from the local disk. The loader is
    /// called from the layout pass, so it must return quickly; return `None` while the bytes
    /// are not available yet and call [`Self::invalidate_image_cache`] once they are.
    pub fn set_image_loader(&mut self, loader: Option<ImageLoader>, cx: &mut Context<Self>) {
        self.layout.set_image_loader(loader);
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Forgets decoded local images so the next layout pass loads them again.
    pub fn invalidate_image_cache(&mut self, cx: &mut Context<Self>) {
        self.layout.clear_local_image_cache();
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Sets the directory of the active article for resolving relative image paths.
    pub fn set_article_dir(&mut self, dir: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.article_dir != dir {
            self.article_dir = dir;
            self.layout.clear_local_image_cache();
            self.layout.mark_dirty();
            cx.notify();
        }
    }

    /// Returns the configured article directory for relative asset resolution.
    pub fn article_dir(&self) -> Option<&Path> {
        self.article_dir.as_deref()
    }

    /// Resolves a Markdown image `src` against [`Self::article_dir`] if it is a local path.
    pub fn resolve_image_path(&self, src: &str) -> Option<PathBuf> {
        if src.starts_with("http://") || src.starts_with("https://") || src.starts_with("data:") {
            return None;
        }
        let p = PathBuf::from(src);
        if p.is_absolute() {
            Some(p)
        } else if let Some(ref dir) = self.article_dir {
            Some(dir.join(p))
        } else {
            Some(p)
        }
    }

    /// Sets or clears inline upload progress or failure state for an image token/src.
    pub fn set_image_upload_status(
        &mut self,
        token: impl Into<String>,
        status: Option<ImageUploadStatus>,
        cx: &mut Context<Self>,
    ) {
        let key = token.into();
        match status {
            Some(st) => {
                self.upload_statuses.insert(key, st);
            }
            None => {
                self.upload_statuses.remove(&key);
            }
        }
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Returns the inline upload status for `token` if tracked.
    pub fn image_upload_status(&self, token: &str) -> Option<&ImageUploadStatus> {
        self.upload_statuses.get(token)
    }

    /// Associates a local preview image path with an in-flight upload token.
    pub fn set_image_preview_path(
        &mut self,
        token: impl Into<String>,
        path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let key = token.into();
        match path {
            Some(p) => {
                self.image_preview_paths.insert(key, p);
            }
            None => {
                self.image_preview_paths.remove(&key);
            }
        }
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Replaces a placeholder `token` inside the buffer with `final_url` and clears its upload status.
    pub fn replace_image_token(
        &mut self,
        token: &str,
        final_url: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if token.is_empty() {
            return false;
        }
        self.upload_statuses.remove(token);
        self.image_preview_paths.remove(token);
        let text = self.model.text();
        let Some(pos) = text.find(token) else {
            self.layout.mark_dirty();
            cx.notify();
            return false;
        };
        let orig_caret = self.model.head();
        let changed = self
            .model
            .apply_edit_at(pos..(pos + token.len()), final_url, Some(orig_caret));
        if changed {
            self.after_programmatic_edit(true, cx);
        }
        changed
    }

    /// Enables or disables Paragraph Focus Mode (dims blocks not containing the caret).
    pub fn set_paragraph_focus(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.paragraph_focus != enabled {
            self.paragraph_focus = enabled;
            self.layout.mark_dirty();
            cx.notify();
        }
    }

    /// Reports whether Paragraph Focus Mode is active.
    pub fn is_paragraph_focus(&self) -> bool {
        self.paragraph_focus
    }

    /// Enables or disables Typewriter Mode (keeps the active caret line vertically centered).
    pub fn set_typewriter_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.typewriter_mode != enabled {
            self.typewriter_mode = enabled;
            if enabled {
                self.pending_scroll_byte = Some(self.model.head());
                self.pending_scroll_center = true;
            }
            self.clamp_scroll();
            self.layout.mark_dirty();
            cx.notify();
        }
    }

    /// Reports whether Typewriter Mode is active.
    pub fn is_typewriter_mode(&self) -> bool {
        self.typewriter_mode
    }

    /// Returns the current Find and Replace state.
    pub fn find_state(&self) -> &FindReplaceState {
        &self.find_state
    }

    /// Opens the Find and Replace session.
    pub fn open_find(&mut self, cx: &mut Context<Self>) {
        self.find_state.open = true;
        self.recompute_find_matches();
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Closes the Find and Replace session and clears active match highlights.
    pub fn close_find(&mut self, cx: &mut Context<Self>) {
        self.find_state.open = false;
        self.find_state.query.clear();
        self.find_state.matches.clear();
        self.find_state.active_match = None;
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Updates the search query and recalculates matching ranges.
    pub fn set_find_query(&mut self, query: impl Into<String>, cx: &mut Context<Self>) {
        self.find_state.open = true;
        self.find_state.query = query.into();
        self.recompute_find_matches();
        if !self.find_state.matches.is_empty() && self.find_state.active_match.is_none() {
            let head = self.model.head();
            let idx = self
                .find_state
                .matches
                .iter()
                .position(|r| r.start >= head)
                .unwrap_or(0);
            self.find_state.active_match = Some(idx);
        }
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Updates the replacement text used by `replace_current` and `replace_all`.
    pub fn set_replace_text(&mut self, replacement: impl Into<String>, cx: &mut Context<Self>) {
        self.find_state.replacement = replacement.into();
        cx.notify();
    }

    /// Sets case sensitivity for Find and Replace and refreshes matches.
    pub fn set_find_case_sensitive(&mut self, case_sensitive: bool, cx: &mut Context<Self>) {
        if self.find_state.case_sensitive != case_sensitive {
            self.find_state.case_sensitive = case_sensitive;
            self.recompute_find_matches();
            self.layout.mark_dirty();
            cx.notify();
        }
    }

    /// Advances to the next search match, selects it, and scrolls it into view.
    pub fn find_next(&mut self, cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.recompute_find_matches();
        if self.find_state.matches.is_empty() {
            return None;
        }
        let next_idx = match self.find_state.active_match {
            Some(idx) => {
                let current_range = &self.find_state.matches[idx];
                if self.model.selected_range() == *current_range {
                    (idx + 1) % self.find_state.matches.len()
                } else {
                    let head = self.model.head();
                    self.find_state
                        .matches
                        .iter()
                        .position(|r| r.start >= head)
                        .unwrap_or(0)
                }
            }
            None => {
                let head = self.model.head();
                self.find_state
                    .matches
                    .iter()
                    .position(|r| r.start >= head)
                    .unwrap_or(0)
            }
        };
        let target = self.find_state.matches[next_idx].clone();
        self.find_state.active_match = Some(next_idx);
        let min_byte = self.editable_start_byte();
        self.model
            .set_caret_byte_clamped(target.start, false, min_byte);
        self.model
            .set_caret_byte_clamped(target.end, true, min_byte);
        self.pending_scroll_byte = Some(target.start);
        self.pending_scroll_center = self.typewriter_mode;
        self.layout.mark_dirty();
        cx.notify();
        Some(target)
    }

    /// Moves to the previous search match, selects it, and scrolls it into view.
    pub fn find_prev(&mut self, cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.recompute_find_matches();
        let len = self.find_state.matches.len();
        if len == 0 {
            return None;
        }
        let prev_idx = match self.find_state.active_match {
            Some(idx) => {
                let current_range = &self.find_state.matches[idx];
                if self.model.selected_range() == *current_range {
                    if idx == 0 { len - 1 } else { idx - 1 }
                } else {
                    let head = self.model.head();
                    self.find_state
                        .matches
                        .iter()
                        .rposition(|r| r.start < head)
                        .unwrap_or(len - 1)
                }
            }
            None => {
                let head = self.model.head();
                self.find_state
                    .matches
                    .iter()
                    .rposition(|r| r.start < head)
                    .unwrap_or(len - 1)
            }
        };
        let target = self.find_state.matches[prev_idx].clone();
        self.find_state.active_match = Some(prev_idx);
        let min_byte = self.editable_start_byte();
        self.model
            .set_caret_byte_clamped(target.start, false, min_byte);
        self.model
            .set_caret_byte_clamped(target.end, true, min_byte);
        self.pending_scroll_byte = Some(target.start);
        self.pending_scroll_center = self.typewriter_mode;
        self.layout.mark_dirty();
        cx.notify();
        Some(target)
    }

    /// Replaces the active search match with `find_state.replacement` as an undoable edit.
    pub fn replace_current(&mut self, cx: &mut Context<Self>) -> bool {
        self.recompute_find_matches();
        let Some(idx) = self.find_state.active_match else {
            return false;
        };
        let Some(range) = self.find_state.matches.get(idx).cloned() else {
            return false;
        };
        let replacement = self.find_state.replacement.clone();
        let changed = self.model.apply_edit_at(range.clone(), &replacement, None);
        if changed {
            let after_pos = range.start + replacement.len();
            self.after_programmatic_edit(true, cx);
            if !self.find_state.matches.is_empty() {
                let next = self
                    .find_state
                    .matches
                    .iter()
                    .position(|r| r.start >= after_pos)
                    .unwrap_or(0);
                self.find_state.active_match = Some(next);
            }
            return true;
        }
        false
    }

    /// Replaces all current search matches in one undoable batch and returns replacement count.
    pub fn replace_all(&mut self, cx: &mut Context<Self>) -> usize {
        self.recompute_find_matches();
        if self.find_state.matches.is_empty() {
            return 0;
        }
        let replacement = self.find_state.replacement.clone();
        let pairs: Vec<(Range<usize>, String)> = self
            .find_state
            .matches
            .iter()
            .cloned()
            .map(|r| (r, replacement.clone()))
            .collect();
        let count = self.model.apply_batch_replace(pairs);
        if count > 0 {
            self.after_programmatic_edit(true, cx);
        }
        count
    }

    /// Sets the base Markdown snapshot used to compute left-gutter diff markers.
    pub fn set_diff_base(&mut self, base_md: Option<String>, cx: &mut Context<Self>) {
        self.diff_base = base_md;
        self.active_gutter_popover = None;
        self.recompute_gutter_diff();
        self.layout.mark_dirty();
        cx.notify();
    }

    /// Returns the active base Markdown text for gutter diffs, if set.
    pub fn diff_base(&self) -> Option<&str> {
        self.diff_base.as_deref()
    }

    /// Returns the computed gutter diff hunks against [`Self::diff_base`].
    pub fn gutter_hunks(&self) -> &[GutterHunk] {
        &self.gutter_hunks
    }

    /// Returns the number of unmarked diff hunks relative to the latest tagged version.
    pub fn unmarked_change_count(&self) -> usize {
        self.gutter_hunks.len()
    }

    /// Reverts a single gutter diff hunk into the undo stack.
    pub fn revert_gutter_hunk(&mut self, hunk_index: usize, cx: &mut Context<Self>) -> bool {
        let Some(hunk) = self.gutter_hunks.get(hunk_index).cloned() else {
            return false;
        };
        let current = self.model.text();
        let reverted = naoi_md::revert_hunk(&current, &hunk);
        if reverted == current {
            return false;
        }
        let (byte_range, replacement) = minimal_diff_span(&current, &reverted);
        let changed = self.model.apply_edit_at(byte_range, replacement, None);
        self.active_gutter_popover = None;
        if changed {
            self.after_programmatic_edit(true, cx);
        }
        changed
    }

    /// Enters or exits inline paragraph version diff mode.
    pub fn set_version_diff(
        &mut self,
        diff: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        self.version_diff = diff.map(|(old_md, new_md)| VersionDiffState {
            diffs: naoi_md::diff_paragraphs(&old_md, &new_md),
        });
        self.active_gutter_popover = None;
        self.hovered_footnote = None;
        cx.notify();
    }

    /// Reports whether inline paragraph version diff mode is active.
    pub fn is_version_diff_active(&self) -> bool {
        self.version_diff.is_some()
    }

    /// Returns the paragraph diffs currently displayed in version diff mode.
    pub fn version_diffs(&self) -> &[ParagraphDiff] {
        self.version_diff
            .as_ref()
            .map_or(&[], |v| v.diffs.as_slice())
    }

    /// Exits inline version diff mode and emits [`EditorEvent::ExitVersionDiff`].
    pub fn exit_version_diff(&mut self, cx: &mut Context<Self>) {
        if self.version_diff.take().is_some() {
            cx.emit(EditorEvent::ExitVersionDiff);
            cx.notify();
        }
    }

    /// Registers editor navigation, editing, clipboard, undo/redo, source-mode, and diff-exit keybindings.
    pub fn register_keybindings(cx: &mut App) {
        let predicate = Rc::new(KeyBindingContextPredicate::Identifier(
            EDITOR_CONTEXT.into(),
        ));
        let is_mac = cx.platform_info().os == OperatingSystem::Mac;

        let mut bindings = vec![
            bind_key("left", actions::MoveLeft, &predicate, cx),
            bind_key("right", actions::MoveRight, &predicate, cx),
            bind_key("up", actions::MoveUp, &predicate, cx),
            bind_key("down", actions::MoveDown, &predicate, cx),
            bind_key("home", actions::MoveToBeginningOfLine, &predicate, cx),
            bind_key("end", actions::MoveToEndOfLine, &predicate, cx),
            bind_key("pageup", actions::MovePageUp, &predicate, cx),
            bind_key("pagedown", actions::MovePageDown, &predicate, cx),
            bind_key("shift-left", actions::SelectLeft, &predicate, cx),
            bind_key("shift-right", actions::SelectRight, &predicate, cx),
            bind_key("shift-up", actions::SelectUp, &predicate, cx),
            bind_key("shift-down", actions::SelectDown, &predicate, cx),
            bind_key("shift-home", actions::SelectToBeginningOfLine, &predicate, cx),
            bind_key("shift-end", actions::SelectToEndOfLine, &predicate, cx),
            bind_key("shift-pageup", actions::SelectPageUp, &predicate, cx),
            bind_key("shift-pagedown", actions::SelectPageDown, &predicate, cx),
            bind_key("backspace", actions::Backspace, &predicate, cx),
            bind_key("shift-backspace", actions::Backspace, &predicate, cx),
            bind_key("delete", actions::Delete, &predicate, cx),
            bind_key("shift-delete", actions::Delete, &predicate, cx),
            bind_key("enter", actions::InsertNewline, &predicate, cx),
            bind_key("shift-enter", actions::InsertLineBreak, &predicate, cx),
            bind_key("secondary-shift-b", actions::ToggleBold, &predicate, cx),
            bind_key("secondary-i", actions::ToggleItalic, &predicate, cx),
            bind_key("secondary-shift-x", actions::ToggleStrikethrough, &predicate, cx),
            bind_key("secondary-e", actions::ToggleInlineCode, &predicate, cx),
            bind_key("secondary-k", actions::InsertLink, &predicate, cx),
            bind_key("secondary-0", actions::SetParagraph, &predicate, cx),
            bind_key("secondary-1", actions::SetHeading1, &predicate, cx),
            bind_key("secondary-2", actions::SetHeading2, &predicate, cx),
            bind_key("secondary-3", actions::SetHeading3, &predicate, cx),
            bind_key("secondary-4", actions::SetHeading4, &predicate, cx),
            bind_key("secondary-5", actions::SetHeading5, &predicate, cx),
            bind_key("secondary-6", actions::SetHeading6, &predicate, cx),
            bind_key("secondary-alt-q", actions::ToggleQuote, &predicate, cx),
            bind_key("secondary-alt-u", actions::ToggleBulletList, &predicate, cx),
            bind_key("secondary-alt-o", actions::ToggleOrderedList, &predicate, cx),
            bind_key("secondary-alt-x", actions::ToggleTaskList, &predicate, cx),
            bind_key("secondary-alt-c", actions::InsertCodeBlock, &predicate, cx),
            bind_key("secondary-alt-t", actions::InsertTable, &predicate, cx),
            bind_key("tab", actions::Indent, &predicate, cx),
            bind_key("shift-tab", actions::Outdent, &predicate, cx),
            bind_key("secondary-]", actions::Indent, &predicate, cx),
            bind_key("secondary-[", actions::Outdent, &predicate, cx),
            bind_key("alt-up", actions::MoveLineUp, &predicate, cx),
            bind_key("alt-down", actions::MoveLineDown, &predicate, cx),
            bind_key("alt-shift-down", actions::DuplicateLine, &predicate, cx),
            bind_key("secondary-l", actions::SelectLine, &predicate, cx),
            bind_key("secondary-a", actions::SelectAll, &predicate, cx),
            bind_key("secondary-c", actions::Copy, &predicate, cx),
            bind_key("secondary-x", actions::Cut, &predicate, cx),
            bind_key("secondary-v", actions::Paste, &predicate, cx),
            bind_key("secondary-z", actions::Undo, &predicate, cx),
            bind_key("secondary-shift-z", actions::Redo, &predicate, cx),
            bind_key("secondary-y", actions::Redo, &predicate, cx),
            bind_key("secondary-/", actions::ToggleSourceMode, &predicate, cx),
            bind_key("escape", actions::ExitVersionDiff, &predicate, cx),
        ];

        if is_mac {
            bindings.extend([
                bind_key("cmd-left", actions::MoveToBeginningOfLine, &predicate, cx),
                bind_key("cmd-right", actions::MoveToEndOfLine, &predicate, cx),
                bind_key("cmd-up", actions::MoveToBeginning, &predicate, cx),
                bind_key("cmd-down", actions::MoveToEnd, &predicate, cx),
                bind_key("cmd-shift-left", actions::SelectToBeginningOfLine, &predicate, cx),
                bind_key("cmd-shift-right", actions::SelectToEndOfLine, &predicate, cx),
                bind_key("cmd-shift-up", actions::SelectToBeginning, &predicate, cx),
                bind_key("cmd-shift-down", actions::SelectToEnd, &predicate, cx),
                bind_key("alt-left", actions::MoveToPreviousWordStart, &predicate, cx),
                bind_key("alt-right", actions::MoveToNextWordEnd, &predicate, cx),
                bind_key("alt-shift-left", actions::SelectToPreviousWordStart, &predicate, cx),
                bind_key("alt-shift-right", actions::SelectToNextWordEnd, &predicate, cx),
                bind_key("alt-backspace", actions::DeleteToPreviousWordStart, &predicate, cx),
                bind_key("alt-delete", actions::DeleteToNextWordEnd, &predicate, cx),
                bind_key("cmd-backspace", actions::DeleteToBeginningOfLine, &predicate, cx),
                bind_key("cmd-delete", actions::DeleteToEndOfLine, &predicate, cx),
            ]);
        } else {
            bindings.extend([
                bind_key("ctrl-left", actions::MoveToPreviousWordStart, &predicate, cx),
                bind_key("ctrl-right", actions::MoveToNextWordEnd, &predicate, cx),
                bind_key("ctrl-shift-left", actions::SelectToPreviousWordStart, &predicate, cx),
                bind_key("ctrl-shift-right", actions::SelectToNextWordEnd, &predicate, cx),
                bind_key("ctrl-home", actions::MoveToBeginning, &predicate, cx),
                bind_key("ctrl-end", actions::MoveToEnd, &predicate, cx),
                bind_key("ctrl-shift-home", actions::SelectToBeginning, &predicate, cx),
                bind_key("ctrl-shift-end", actions::SelectToEnd, &predicate, cx),
                bind_key("ctrl-backspace", actions::DeleteToPreviousWordStart, &predicate, cx),
                bind_key("ctrl-delete", actions::DeleteToNextWordEnd, &predicate, cx),
            ]);
        }

        cx.bind_keys(bindings);
    }

    fn editable_start_byte(&self) -> usize {
        if !self.source_mode && self.hide_front_matter {
            self.body_start()
        } else {
            0
        }
    }

    fn refresh_parsed_and_derived(&mut self) {
        let text = self.model.text();
        self.front_matter = naoi_md::split_front_matter(&text);
        let body_start = self.front_matter.as_ref().map_or(0, |fm| fm.body_start);
        self.parsed = naoi_md::parse_body_with_offset(&text, body_start);
        self.reading_minutes = commands::reading_minutes(&text[body_start.min(text.len())..]);
        self.recompute_gutter_diff_with_text(&text);
        self.recompute_find_matches_with_text(&text);
    }

    fn recompute_gutter_diff(&mut self) {
        let text = self.model.text();
        self.recompute_gutter_diff_with_text(&text);
    }

    fn recompute_gutter_diff_with_text(&mut self, current: &str) {
        if let Some(ref base) = self.diff_base {
            self.gutter_hunks = naoi_md::compute_gutter_diff(base, current);
            if let Some(idx) = self.active_gutter_popover
                && idx >= self.gutter_hunks.len()
            {
                self.active_gutter_popover = None;
            }
        } else {
            self.gutter_hunks.clear();
            self.active_gutter_popover = None;
        }
    }

    fn recompute_find_matches(&mut self) {
        let text = self.model.text();
        self.recompute_find_matches_with_text(&text);
    }

    fn recompute_find_matches_with_text(&mut self, text: &str) {
        if self.find_state.query.is_empty() {
            self.find_state.matches.clear();
            self.find_state.active_match = None;
            return;
        }
        let start = self.editable_start_byte().min(text.len());
        let matches = find_matches_in_text(
            &text[start..],
            start,
            &self.find_state.query,
            self.find_state.case_sensitive,
        );
        self.find_state.matches = matches;
        if self.find_state.matches.is_empty() {
            self.find_state.active_match = None;
        } else if let Some(idx) = self.find_state.active_match
            && idx >= self.find_state.matches.len()
        {
            self.find_state.active_match = Some(0);
        }
    }

    fn sync_hitboxes(&mut self) {
        let min_vis = self.editable_start_byte();
        self.layout.update_hitboxes(
            &self.model,
            &self.gutter_hunks,
            min_vis,
            self.scroll_offset_y,
        );
    }

    fn ensure_layout_for_bounds(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        self.last_bounds = Some(bounds);
        self.layout.ensure_layout(
            LayoutParams {
                model: &self.model,
                parsed: &self.parsed,
                style: &self.style,
                source_mode: self.source_mode,
                hide_front_matter: self.hide_front_matter,
                paragraph_focus: self.paragraph_focus,
                find_state: &self.find_state,
                hovered_link: self.hovered_link.as_ref(),
                upload_statuses: &self.upload_statuses,
                image_preview_paths: &self.image_preview_paths,
                article_dir: self.article_dir.as_deref(),
                math_cache: &mut self.math_cache,
                gutter_hunks: &self.gutter_hunks,
                scroll_offset_y: self.scroll_offset_y,
            },
            bounds,
            window,
            cx,
        );

        if let Some(target_byte) = self.pending_scroll_byte.take() {
            let center = self.pending_scroll_center;
            self.pending_scroll_center = false;
            self.scroll_byte_into_view(target_byte, center);
        }
        self.clamp_scroll();
        self.sync_hitboxes();
    }

    fn ensure_layout_if_bounds(&mut self, window: &mut Window, cx: &App) {
        let bounds = self
            .last_bounds
            .unwrap_or_else(|| Bounds::new(point(px(0.0), px(0.0)), window.viewport_size()));
        self.ensure_layout_for_bounds(bounds, window, cx);
    }

    fn clamp_scroll(&mut self) {
        let bounds = self.layout.geometry.bounds;
        let pad_y = self.layout.geometry.pad_y;
        let line_h = self.layout.geometry.line_height;
        let view_h = (bounds.size.height - pad_y * 2.0).max(line_h);
        if self.typewriter_mode {
            let min_scroll = -((view_h - line_h) * 0.5).max(px(0.0));
            let max_scroll = (self.layout.total_height - view_h * 0.5 + line_h * 0.5).max(px(0.0));
            self.scroll_offset_y = self.scroll_offset_y.clamp(min_scroll, max_scroll);
        } else {
            let max_scroll =
                (self.layout.total_height + pad_y * 2.0 - bounds.size.height).max(px(0.0));
            self.scroll_offset_y = self.scroll_offset_y.clamp(px(0.0), max_scroll);
        }
    }

    fn scroll_byte_into_view(&mut self, byte_idx: usize, force_center: bool) {
        let bounds = self.layout.geometry.bounds;
        let pad_y = self.layout.geometry.pad_y;
        let line_h = self.layout.line_height_at_byte(&self.model, byte_idx);
        let view_h = (bounds.size.height - pad_y * 2.0).max(line_h);
        let pos = self.layout.position_for_byte(&self.model, byte_idx);

        if self.typewriter_mode || force_center {
            self.scroll_offset_y = pos.y + line_h * 0.5 - view_h * 0.5;
        } else if pos.y < self.scroll_offset_y {
            self.scroll_offset_y = pos.y.max(px(0.0));
        } else if pos.y + line_h > self.scroll_offset_y + view_h {
            self.scroll_offset_y = (pos.y + line_h - view_h).max(px(0.0));
        }
        self.clamp_scroll();
        self.sync_hitboxes();
    }

    fn ensure_caret_visible(&mut self, window: &mut Window, cx: &App) {
        self.ensure_layout_if_bounds(window, cx);
        let head = self.model.head();
        self.scroll_byte_into_view(head, self.typewriter_mode);
    }

    fn byte_offset_for_window_point(
        &mut self,
        window_point: Point<Pixels>,
        window: &mut Window,
        cx: &App,
    ) -> usize {
        self.ensure_layout_if_bounds(window, cx);
        let origin_x = self.layout.geometry.origin_x;
        let origin_y =
            self.layout.geometry.bounds.origin.y + self.layout.geometry.pad_y - self.scroll_offset_y;
        let local = point(window_point.x - origin_x, window_point.y - origin_y);
        let min_byte = self.editable_start_byte();
        self.layout.byte_for_local_point(&self.model, local, min_byte)
    }

    fn move_vertical(
        &mut self,
        delta_lines: isize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_layout_if_bounds(window, cx);
        let caret_pos = self.layout.position_for_byte(&self.model, self.model.head());
        let target_x = self.preferred_x.unwrap_or(caret_pos.x);
        let line_h = self.layout.geometry.line_height;
        let target_y = caret_pos.y + line_h * (delta_lines as f32);
        let min_byte = self.editable_start_byte();

        if target_y < px(0.0) {
            self.model.set_caret_byte_clamped(min_byte, extend, min_byte);
        } else if target_y >= self.layout.total_height {
            self.model
                .set_caret_byte_clamped(self.model.len_bytes(), extend, min_byte);
        } else {
            let byte_idx = self.layout.byte_for_local_point(
                &self.model,
                point(target_x, target_y),
                min_byte,
            );
            self.model.set_caret_byte_clamped(byte_idx, extend, min_byte);
        }
        self.preferred_x = Some(target_x);
        self.ensure_caret_visible(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn page_line_count(&self) -> isize {
        let view_h = self.layout.geometry.bounds.size.height;
        let line_h = self.layout.geometry.line_height.max(px(1.0));
        ((view_h / line_h).floor() as isize).max(1)
    }

    fn after_text_edit(&mut self, changed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        if changed {
            self.refresh_parsed_and_derived();
            let min_byte = self.editable_start_byte();
            self.model.clamp_selection_min(min_byte);
            self.layout.mark_dirty();
            self.ensure_caret_visible(window, cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.emit(EditorEvent::BufferChanged);
        } else {
            window.notify_text_selection_changed(&self.focus_handle);
        }
        cx.notify();
    }

    fn after_programmatic_edit(&mut self, changed: bool, cx: &mut Context<Self>) {
        self.preferred_x = None;
        if changed {
            self.refresh_parsed_and_derived();
            let min_byte = self.editable_start_byte();
            self.model.clamp_selection_min(min_byte);
            self.layout.mark_dirty();
            self.pending_scroll_byte = Some(self.model.head());
            self.pending_scroll_center = self.typewriter_mode;
            cx.emit(EditorEvent::BufferChanged);
        }
        cx.notify();
    }

    fn after_selection_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.preferred_x = None;
        self.layout.mark_dirty();
        self.ensure_caret_visible(window, cx);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn toggle_task_checkbox_at(&mut self, cb_range: Range<usize>, checked: bool, cx: &mut Context<Self>) {
        let replacement = if checked { "[ ]" } else { "[x]" };
        let orig_head = self.model.head();
        let changed = self
            .model
            .apply_edit_at(cb_range, replacement, Some(orig_head));
        if changed {
            self.after_programmatic_edit(true, cx);
        }
    }

    fn handle_clipboard_paste(
        &mut self,
        item: ClipboardItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        let insert_offset = self.model.selected_range().start.max(min_byte);
        let mut handled_image = false;

        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(img) => {
                    let ext = image_format_ext(img.format);
                    cx.emit(EditorEvent::ImagePasteRequested {
                        bytes: img.bytes.clone(),
                        ext: ext.to_string(),
                        insert_byte_offset: insert_offset,
                    });
                    handled_image = true;
                }
                ClipboardEntry::ExternalPaths(paths) => {
                    for path in paths.paths() {
                        if let Some(ext) = supported_image_ext(path)
                            && let Ok(bytes) = std::fs::read(path)
                        {
                            cx.emit(EditorEvent::ImagePasteRequested {
                                bytes,
                                ext,
                                insert_byte_offset: insert_offset,
                            });
                            handled_image = true;
                        }
                    }
                }
                ClipboardEntry::String(_) => {}
            }
        }

        if !handled_image && let Some(text) = item.text() {
            // A URL pasted over selected text turns the selection into a link.
            if let Some(edit) =
                commands::paste_url_as_link(&self.model.text(), self.model.selected_range(), &text)
            {
                let changed = self.model.apply_text_edit(&edit);
                self.after_text_edit(changed, window, cx);
                return;
            }
            let changed = self.model.paste(&text);
            self.after_text_edit(changed, window, cx);
        }
    }

    fn on_external_drop(
        &mut self,
        paths: &ExternalPaths,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        let insert_offset = self.model.selected_range().start.max(min_byte);
        for path in paths.paths() {
            if let Some(ext) = supported_image_ext(path)
                && let Ok(bytes) = std::fs::read(path)
            {
                cx.emit(EditorEvent::ImagePasteRequested {
                    bytes,
                    ext,
                    insert_byte_offset: insert_offset,
                });
            }
        }
    }

    fn gutter_popover_bounds(&self, hunk_index: usize) -> Option<Bounds<Pixels>> {
        let gm = self
            .layout
            .gutter_hitboxes
            .iter()
            .find(|g| g.hunk_index == hunk_index)?;
        let editor_bounds = self.last_bounds.unwrap_or(self.layout.geometry.bounds);
        let pop_w = px(300.0).min((editor_bounds.size.width - px(40.0)).max(px(160.0)));
        let pop_h = px(136.0);
        let x = (gm.bounds.right() + px(8.0))
            .min((editor_bounds.right() - pop_w - px(8.0)).max(editor_bounds.origin.x + px(8.0)));
        let y = gm
            .bounds
            .origin
            .y
            .min((editor_bounds.bottom() - pop_h - px(8.0)).max(editor_bounds.origin.y + px(8.0)));
        Some(Bounds::new(point(x, y), size(pop_w, pop_h)))
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if self.version_diff.is_some() {
            return;
        }
        self.ensure_layout_if_bounds(window, cx);
        self.active_gutter_popover = None;

        // Cmd+Click (macOS) / Ctrl+Click (Win/Linux) on a rendered link opens/emits LinkClicked.
        if event.modifiers.secondary(cx)
            && !self.source_mode
            && let Some(hit) = self
                .layout
                .link_hitboxes
                .iter()
                .find(|l| l.bounds.contains(&event.position))
                .cloned()
        {
            self.selecting = false;
            if hit.url.starts_with("http://")
                || hit.url.starts_with("https://")
                || hit.url.starts_with("mailto:")
            {
                cx.open_url(&hit.url);
            }
            cx.emit(EditorEvent::LinkClicked { url: hit.url });
            cx.notify();
            return;
        }

        let byte_idx = self.byte_offset_for_window_point(event.position, window, cx);
        let min_byte = self.editable_start_byte();
        match event.click_count {
            2 => {
                self.model.select_word_at(byte_idx);
                self.model.clamp_selection_min(min_byte);
                self.selecting = false;
            }
            3 => {
                self.model.select_line_at(byte_idx);
                self.model.clamp_selection_min(min_byte);
                self.selecting = false;
            }
            _ => {
                self.model
                    .set_caret_byte_clamped(byte_idx, event.modifiers.shift, min_byte);
                self.selecting = true;
            }
        }
        self.after_selection_move(window, cx);
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.version_diff.is_some() {
            return;
        }
        if self.selecting && event.pressed_button == Some(MouseButton::Left) {
            let byte_idx = self.byte_offset_for_window_point(event.position, window, cx);
            let min_byte = self.editable_start_byte();
            if byte_idx != self.model.head() {
                self.model.set_caret_byte_clamped(byte_idx, true, min_byte);
                self.after_selection_move(window, cx);
            }
            return;
        }

        // Update link hover, footnote hover, and gutter marker hover.
        let mut changed = false;

        let next_link = if !self.source_mode {
            self.layout
                .link_hitboxes
                .iter()
                .find(|l| l.bounds.contains(&event.position))
                .map(|l| l.full_range.clone())
        } else {
            None
        };
        if next_link != self.hovered_link {
            self.hovered_link = next_link;
            self.layout.mark_dirty();
            changed = true;
        }

        let next_fn = if !self.source_mode {
            self.layout
                .footnote_hitboxes
                .iter()
                .find(|f| f.bounds.contains(&event.position))
                .map(|f| {
                    let preview = self
                        .parsed
                        .footnotes
                        .get(&f.label)
                        .cloned()
                        .unwrap_or_else(|| "未找到脚注定义".to_string());
                    HoveredFootnote {
                        label: f.label.clone(),
                        text: preview,
                        rect: f.bounds,
                    }
                })
        } else {
            None
        };
        let fn_changed = match (&self.hovered_footnote, &next_fn) {
            (None, None) => false,
            (Some(a), Some(b)) => a.label != b.label || a.rect != b.rect,
            _ => true,
        };
        if fn_changed {
            self.hovered_footnote = next_fn;
            changed = true;
        }

        let hit_gutter = self
            .layout
            .gutter_hitboxes
            .iter()
            .find(|g| g.bounds.contains(&event.position))
            .map(|g| g.hunk_index);
        if let Some(hunk_idx) = hit_gutter {
            if self.active_gutter_popover != Some(hunk_idx) {
                self.active_gutter_popover = Some(hunk_idx);
                changed = true;
            }
        } else if let Some(open_idx) = self.active_gutter_popover {
            let inside_popover = self
                .gutter_popover_bounds(open_idx)
                .is_some_and(|b| b.contains(&event.position));
            if !inside_popover && event.pressed_button.is_none() {
                // Leave clicked popovers or keep when inside popover; close only when pointer moves away from gutter/popover.
                self.active_gutter_popover = None;
                changed = true;
            }
        }

        if changed {
            cx.notify();
        }
    }

    fn on_mouse_up(
        &mut self,
        _event: &MouseUpEvent,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) {
        self.selecting = false;
    }

    fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ensure_layout_if_bounds(window, cx);
        let delta = event.delta.pixel_delta(self.layout.geometry.line_height);
        self.scroll_offset_y -= delta.y;
        self.clamp_scroll();
        self.sync_hitboxes();
        cx.notify();
    }

    fn render_version_diff(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ref vdiff) = self.version_diff else {
            return div().into_any_element();
        };
        let style = &self.style;
        let max_w = style.max_width_px;

        let mut rows_col = div().w_full().flex().flex_col().gap(px(8.0));
        for (idx, p) in vdiff.diffs.iter().enumerate() {
            let (bar_col, row_bg, badge) = match p.kind {
                DiffChangeKind::Equal => (gpui_kit::transparent_black(), gpui_kit::transparent_black(), None),
                DiffChangeKind::Added => (style.diff_added, style.diff_added.alpha(0.10), Some("新增")),
                DiffChangeKind::Deleted => (style.diff_deleted, style.diff_deleted.alpha(0.10), Some("删除")),
                DiffChangeKind::Modified => (style.diff_modified, style.diff_modified.alpha(0.08), Some("修改")),
            };

            let mut content = div().flex_1().flex().flex_row().flex_wrap().gap_x(px(0.0));
            if p.kind == DiffChangeKind::Equal {
                let txt = p.new_text.clone().or_else(|| p.old_text.clone()).unwrap_or_default();
                content = content.child(div().text_color(style.text).child(txt));
            } else {
                for span in &p.inline_spans {
                    let el = match span.kind {
                        InlineDiffKind::Equal => {
                            div().text_color(style.text).child(span.text.clone())
                        }
                        InlineDiffKind::Deleted => div()
                            .px(px(2.0))
                            .rounded(px(2.0))
                            .bg(style.diff_deleted.alpha(0.22))
                            .text_color(style.diff_deleted)
                            .line_through()
                            .child(span.text.clone()),
                        InlineDiffKind::Inserted => div()
                            .px(px(2.0))
                            .rounded(px(2.0))
                            .bg(style.diff_added.alpha(0.22))
                            .text_color(style.diff_added)
                            .child(span.text.clone()),
                    };
                    content = content.child(el);
                }
            }

            let row = div()
                .id(("version-diff-row", idx))
                .test_support()
                .w_full()
                .flex()
                .flex_row()
                .items_start()
                .gap(px(10.0))
                .pl(px(10.0))
                .pr(px(12.0))
                .py(px(6.0))
                .bg(row_bg)
                .border_l_3()
                .border_color(bar_col)
                .when_some(badge, |r, label| {
                    r.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(bar_col)
                            .w(px(34.0))
                            .flex_shrink_0()
                            .child(label),
                    )
                })
                .child(content);
            rows_col = rows_col.child(row);
        }

        let inner = div()
            .w_full()
            .when_some(max_w, |el, mw| el.max_w(px(mw)).mx_auto())
            .px(px(32.0))
            .py(px(24.0))
            .flex()
            .flex_col()
            .gap(px(16.0))
            .child(
                div()
                    .w_full()
                    .pb(px(10.0))
                    .border_b_1()
                    .border_color(style.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(style.text)
                            .child("版本对比"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(style.text_muted)
                            .child("按 Esc 返回编辑"),
                    ),
            )
            .child(rows_col);

        div()
            .id("naoi-version-diff")
            .test_support()
            .size_full()
            .bg(style.bg)
            .text_color(style.text)
            .font(layout::editor_font(&style.font_family))
            .text_size(px(style.font_size_px))
            .overflow_y_scroll()
            .track_focus(&self.focus_handle)
            .key_context(EDITOR_CONTEXT)
            .on_action(cx.listener(|this, _: &actions::ExitVersionDiff, _window, cx| {
                this.exit_version_diff(cx);
            }))
            .child(inner)
            .into_any_element()
    }
}

fn bind_key<A: gpui_kit::Action>(
    keys: &str,
    action: A,
    predicate: &Rc<KeyBindingContextPredicate>,
    cx: &App,
) -> KeyBinding {
    KeyBinding::load(keys, action.boxed_clone(), Some(predicate.clone()), false, None, cx)
        .expect("valid editor keybinding")
}

impl Focusable for NaoiEditor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EventEmitter<EditorEvent> for NaoiEditor {}

impl EntityInputHandler for NaoiEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (adjusted, text) = self.model.text_for_utf16_range(range);
        *adjusted_range = Some(adjusted);
        Some(text)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let range_bytes = self.model.selected_range();
        let start = self.model.byte_to_utf16(range_bytes.start);
        let end = self.model.byte_to_utf16(range_bytes.end);
        Some(UTF16Selection {
            range: start..end,
            reversed: self.model.is_selection_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.model
            .marked_range()
            .map(|r| self.model.byte_to_utf16(r.start)..self.model.byte_to_utf16(r.end))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.unmark_text() {
            self.preferred_x = None;
            self.refresh_parsed_and_derived();
            self.layout.mark_dirty();
            self.ensure_caret_visible(window, cx);
            window.notify_text_input_changed(&self.focus_handle);
            cx.notify();
        }
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        self.handle_clipboard_paste(item, window, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let min_byte = self.editable_start_byte();
        if range.is_none() {
            self.model.clamp_selection_min(min_byte);
            let sel = self.model.selected_range();
            if !sel.is_empty()
                && !self.model.has_ime_preedit()
                && let Some((open, close)) = commands::wrap_pair_for(text)
                && let Some(edit) =
                    commands::wrap_selection(&self.model.text(), sel, open, close)
            {
                let changed = self.model.apply_text_edit(&edit);
                self.after_text_edit(changed, window, cx);
                return;
            }
        }
        let changed = self.model.replace_text_in_range(range, text, true);
        self.after_text_edit(changed, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let min_byte = self.editable_start_byte();
        if range.is_none() {
            self.model.clamp_selection_min(min_byte);
        }
        let changed =
            self.model
                .replace_and_mark_text_in_range(range, new_text, new_selected_range);
        self.preferred_x = None;
        if changed {
            self.refresh_parsed_and_derived();
        }
        self.layout.mark_dirty();
        self.ensure_caret_visible(window, cx);
        window.notify_text_input_changed(&self.focus_handle);
        if changed {
            cx.emit(EditorEvent::BufferChanged);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.ensure_layout_for_bounds(element_bounds, window, cx);
        let byte_range = self.model.utf16_range_to_bytes(range_utf16);
        self.layout
            .bounds_for_byte_range(&self.model, byte_range, self.scroll_offset_y)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let byte_idx = self.byte_offset_for_window_point(point, window, cx);
        Some(self.model.byte_to_utf16(byte_idx))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.model.set_selected_utf16_range(range_utf16);
        let min_byte = self.editable_start_byte();
        self.model.clamp_selection_min(min_byte);
        self.after_selection_move(window, cx);
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.model.len_utf16())
    }

    fn text_input_editable_range(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let start = self.model.byte_to_utf16(self.editable_start_byte());
        Some(start..self.model.len_utf16())
    }
}

impl Render for NaoiEditor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.version_diff.is_some() {
            return self.render_version_diff(cx).into_any_element();
        }

        // Sync layout up front using known bounds (or viewport size) so overlay hitboxes
        // align cleanly on the very first frame.
        self.ensure_layout_if_bounds(window, cx);

        let entity = cx.entity();
        let focus_handle = self.focus_handle.clone();
        let origin = self
            .last_bounds
            .map(|b| b.origin)
            .unwrap_or_else(|| point(px(0.0), px(0.0)));

        let task_boxes = self.layout.task_checkboxes.clone();
        let gutter_boxes = self.layout.gutter_hitboxes.clone();
        let retry_boxes = self.layout.image_retry_hitboxes.clone();

        let popover_el = if let Some(hunk_idx) = self.active_gutter_popover
            && let Some(hunk) = self.gutter_hunks.get(hunk_idx).cloned()
            && let Some(pop_bounds) = self.gutter_popover_bounds(hunk_idx)
        {
            let header = if hunk.old_text.is_empty() {
                "新增内容"
            } else {
                "原内容"
            };
            let preview_body = if hunk.old_text.is_empty() {
                clip_preview_lines(&hunk.new_text, 6)
            } else {
                clip_preview_lines(&hunk.old_text, 6)
            };
            let style = &self.style;
            Some(
                div()
                    .id("gutter-diff-popover")
                    .test_support()
                    .absolute()
                    .left(pop_bounds.origin.x - origin.x)
                    .top(pop_bounds.origin.y - origin.y)
                    .w(pop_bounds.size.width)
                    .p(px(10.0))
                    .rounded(px(4.0))
                    .bg(style.bg_overlay)
                    .border_1()
                    .border_color(style.border)
                    .shadow(vec![BoxShadow {
                        color: style.shadow_overlay,
                        offset: point(px(0.0), px(4.0)),
                        blur_radius: px(12.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(style.text_muted)
                                    .child(header),
                            )
                            .child(
                                div()
                                    .id("gutter-revert-button")
                                    .test_support()
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(3.0))
                                    .bg(style.bg_surface)
                                    .border_1()
                                    .border_color(style.border)
                                    .text_size(px(12.0))
                                    .text_color(style.accent)
                                    .hover(|s| s.bg(style.bg_hover))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.revert_gutter_hunk(hunk_idx, cx);
                                        window.focus(&this.focus_handle, cx);
                                    }))
                                    .child("撤回此处"),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .p(px(6.0))
                            .rounded(px(3.0))
                            .bg(style.bg)
                            .font(layout::editor_font(&style.font_family))
                            .text_size(px(12.0))
                            .text_color(style.text)
                            .child(preview_body),
                    ),
            )
        } else {
            None
        };

        let footnote_el = if let Some(ref hf) = self.hovered_footnote {
            let style = &self.style;
            let editor_b = self.last_bounds.unwrap_or(self.layout.geometry.bounds);
            let tip_w = px(280.0).min((editor_b.size.width - px(32.0)).max(px(140.0)));
            let tx = (hf.rect.origin.x - origin.x)
                .min((editor_b.size.width - tip_w - px(8.0)).max(px(8.0)));
            let ty = hf.rect.bottom() - origin.y + px(4.0);
            Some(
                div()
                    .id("footnote-popover")
                    .test_support()
                    .absolute()
                    .left(tx)
                    .top(ty)
                    .w(tip_w)
                    .p(px(8.0))
                    .rounded(px(4.0))
                    .bg(style.bg_overlay)
                    .border_1()
                    .border_color(style.border)
                    .shadow(vec![BoxShadow {
                        color: style.shadow_overlay,
                        offset: point(px(0.0), px(4.0)),
                        blur_radius: px(10.0),
                        spread_radius: px(0.0),
                        inset: false,
                    }])
                    .text_size(px(12.0))
                    .text_color(style.text)
                    .child(hf.text.clone()),
            )
        } else {
            None
        };

        div()
            .id("naoi-editor")
            .relative()
            .size_full()
            .bg(self.style.bg)
            .cursor_text()
            .overflow_hidden()
            .test_support()
            .track_focus(&self.focus_handle)
            .key_context(EDITOR_CONTEXT)
            .on_drop(cx.listener(Self::on_external_drop))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_action(cx.listener(|this, _: &actions::MoveLeft, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.move_left_clamped(false, min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveRight, window, cx| {
                this.model.move_right(false);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveUp, window, cx| {
                this.move_vertical(-1, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveDown, window, cx| {
                this.move_vertical(1, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveToBeginningOfLine, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.move_to_line_start_clamped(false, min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveToEndOfLine, window, cx| {
                this.model.move_to_line_end(false);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveToBeginning, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.move_to_doc_start_clamped(false, min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveToEnd, window, cx| {
                this.model.move_to_doc_end(false);
                this.after_selection_move(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &actions::MoveToPreviousWordStart, window, cx| {
                    let min_byte = this.editable_start_byte();
                    this.model.move_word_left_clamped(false, min_byte);
                    this.after_selection_move(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::MoveToNextWordEnd, window, cx| {
                this.model.move_word_right(false);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MovePageUp, window, cx| {
                let n = this.page_line_count();
                this.move_vertical(-n, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MovePageDown, window, cx| {
                let n = this.page_line_count();
                this.move_vertical(n, false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectLeft, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.move_left_clamped(true, min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectRight, window, cx| {
                this.model.move_right(true);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectUp, window, cx| {
                this.move_vertical(-1, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectDown, window, cx| {
                this.move_vertical(1, true, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &actions::SelectToBeginningOfLine, window, cx| {
                    let min_byte = this.editable_start_byte();
                    this.model.move_to_line_start_clamped(true, min_byte);
                    this.after_selection_move(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::SelectToEndOfLine, window, cx| {
                this.model.move_to_line_end(true);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectToBeginning, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.move_to_doc_start_clamped(true, min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectToEnd, window, cx| {
                this.model.move_to_doc_end(true);
                this.after_selection_move(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &actions::SelectToPreviousWordStart, window, cx| {
                    let min_byte = this.editable_start_byte();
                    this.model.move_word_left_clamped(true, min_byte);
                    this.after_selection_move(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::SelectToNextWordEnd, window, cx| {
                    this.model.move_word_right(true);
                    this.after_selection_move(window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::SelectPageUp, window, cx| {
                let n = this.page_line_count();
                this.move_vertical(-n, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectPageDown, window, cx| {
                let n = this.page_line_count();
                this.move_vertical(n, true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectAll, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.select_all_from(min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Backspace, window, cx| {
                let min_byte = this.editable_start_byte();
                let changed = this.model.backspace_clamped(min_byte);
                this.after_text_edit(changed, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Delete, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.clamp_selection_min(min_byte);
                let changed = this.model.delete();
                this.after_text_edit(changed, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &actions::DeleteToPreviousWordStart, window, cx| {
                    let min_byte = this.editable_start_byte();
                    let changed = this.model.delete_word_backward_clamped(min_byte);
                    this.after_text_edit(changed, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::DeleteToNextWordEnd, window, cx| {
                    let min_byte = this.editable_start_byte();
                    this.model.clamp_selection_min(min_byte);
                    let changed = this.model.delete_word_forward();
                    this.after_text_edit(changed, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::DeleteToBeginningOfLine, window, cx| {
                    let min_byte = this.editable_start_byte();
                    let changed = this.model.delete_to_line_start_clamped(min_byte);
                    this.after_text_edit(changed, window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &actions::DeleteToEndOfLine, window, cx| {
                    let min_byte = this.editable_start_byte();
                    this.model.clamp_selection_min(min_byte);
                    let changed = this.model.delete_to_line_end();
                    this.after_text_edit(changed, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &actions::InsertNewline, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.clamp_selection_min(min_byte);
                let text = this.model.text();
                let changed = match commands::smart_newline(&text, this.model.selected_range()) {
                    Some(edit) => this.model.apply_text_edit(&edit),
                    _ => this.model.insert_newline(),
                };
                this.after_text_edit(changed, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertLineBreak, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.clamp_selection_min(min_byte);
                let changed = this.model.insert_newline();
                this.after_text_edit(changed, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleBold, window, cx| {
                this.run_format(FormatCommand::Bold, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleItalic, window, cx| {
                this.run_format(FormatCommand::Italic, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleStrikethrough, window, cx| {
                this.run_format(FormatCommand::Strikethrough, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleInlineCode, window, cx| {
                this.run_format(FormatCommand::InlineCode, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertLink, window, cx| {
                this.run_format(FormatCommand::Link, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetParagraph, window, cx| {
                this.run_format(FormatCommand::Heading(0), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetHeading1, window, cx| {
                this.run_format(FormatCommand::Heading(1), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetHeading2, window, cx| {
                this.run_format(FormatCommand::Heading(2), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetHeading3, window, cx| {
                this.run_format(FormatCommand::Heading(3), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetHeading4, window, cx| {
                this.run_format(FormatCommand::Heading(4), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetHeading5, window, cx| {
                this.run_format(FormatCommand::Heading(5), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SetHeading6, window, cx| {
                this.run_format(FormatCommand::Heading(6), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleQuote, window, cx| {
                this.run_format(FormatCommand::Quote, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleBulletList, window, cx| {
                this.run_format(FormatCommand::BulletList, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleOrderedList, window, cx| {
                this.run_format(FormatCommand::OrderedList, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleTaskList, window, cx| {
                this.run_format(FormatCommand::TaskList, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertCodeBlock, window, cx| {
                this.run_format(FormatCommand::CodeBlock, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::InsertTable, window, cx| {
                this.run_format(FormatCommand::Table, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Indent, window, cx| {
                this.run_line_edit(|text, sel, _| commands::indent(text, sel), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Outdent, window, cx| {
                this.run_line_edit(|text, sel, _| commands::outdent(text, sel), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveLineUp, window, cx| {
                this.run_line_edit(|text, sel, min| commands::move_lines(text, sel, true, min), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::MoveLineDown, window, cx| {
                this.run_line_edit(|text, sel, min| commands::move_lines(text, sel, false, min), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::DuplicateLine, window, cx| {
                this.run_line_edit(|text, sel, _| commands::duplicate_lines(text, sel), window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SelectLine, window, cx| {
                let text = this.model.text();
                let span = commands::line_span(&text, this.model.selected_range());
                let end = if span.end < text.len() { span.end + 1 } else { span.end };
                let min_byte = this.editable_start_byte();
                this.model.set_caret_byte_clamped(span.start, false, min_byte);
                this.model.set_caret_byte_clamped(end, true, min_byte);
                this.after_selection_move(window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Copy, _window, cx| {
                let selected = this.model.selected_text();
                if !selected.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(selected));
                }
            }))
            .on_action(cx.listener(|this, _: &actions::Cut, window, cx| {
                let min_byte = this.editable_start_byte();
                this.model.clamp_selection_min(min_byte);
                if let Some(cut) = this.model.cut() {
                    cx.write_to_clipboard(ClipboardItem::new_string(cut));
                    this.after_text_edit(true, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &actions::Paste, window, cx| {
                if let Some(item) = cx.read_from_clipboard() {
                    this.handle_clipboard_paste(item, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &actions::Undo, window, cx| {
                let changed = this.model.undo();
                this.after_text_edit(changed, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::Redo, window, cx| {
                let changed = this.model.redo();
                this.after_text_edit(changed, window, cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleSourceMode, _window, cx| {
                this.toggle_source_mode(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::ExitVersionDiff, _window, cx| {
                if this.version_diff.is_some() {
                    this.exit_version_diff(cx);
                } else if this.active_gutter_popover.take().is_some() {
                    cx.notify();
                } else if this.find_state.open {
                    this.close_find(cx);
                } else {
                    cx.propagate();
                }
            }))
            .child(
                canvas(
                    {
                        let entity = entity.clone();
                        move |bounds, window, cx| {
                            entity.update(cx, |editor, cx| {
                                editor.ensure_layout_for_bounds(bounds, window, cx);
                            });
                        }
                    },
                    move |bounds, (), window, cx| {
                        window.handle_input(
                            &focus_handle,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                        let focused = focus_handle.is_focused(window);
                        entity.update(cx, |editor, cx| {
                            let body_start = editor.body_start();
                            editor.layout.paint(
                                &editor.model,
                                PaintParams {
                                    style: &editor.style,
                                    placeholder: &editor.placeholder,
                                    focused,
                                    scroll_offset_y: editor.scroll_offset_y,
                                    hide_front_matter: editor.hide_front_matter,
                                    source_mode: editor.source_mode,
                                    body_start,
                                    gutter_hunks: &editor.gutter_hunks,
                                    active_gutter_hunk: editor.active_gutter_popover,
                                },
                                window,
                                cx,
                            );
                        });
                    },
                )
                .size_full(),
            )
            .children(task_boxes.into_iter().enumerate().map(|(idx, cb)| {
                let cb_range = cb.cb_range;
                let checked = cb.checked;
                div()
                    .id(SharedString::from(format!("task-checkbox-{idx}")))
                    .test_support()
                    .cursor_pointer()
                    .absolute()
                    .left(cb.bounds.origin.x - origin.x)
                    .top(cb.bounds.origin.y - origin.y)
                    .w(cb.bounds.size.width)
                    .h(cb.bounds.size.height)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.toggle_task_checkbox_at(cb_range.clone(), checked, cx);
                        window.focus(&this.focus_handle, cx);
                    }))
            }))
            .children(gutter_boxes.into_iter().map(|gm| {
                let hunk_idx = gm.hunk_index;
                div()
                    .id(SharedString::from(format!("gutter-marker-{hunk_idx}")))
                    .test_support()
                    .cursor_pointer()
                    .absolute()
                    .left(gm.bounds.origin.x - origin.x)
                    .top(gm.bounds.origin.y - origin.y)
                    .w(gm.bounds.size.width)
                    .h(gm.bounds.size.height)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.active_gutter_popover = Some(hunk_idx);
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
            }))
            .children(retry_boxes.into_iter().enumerate().map(|(idx, rb)| {
                let token = rb.token;
                div()
                    .id(SharedString::from(format!("image-retry-{idx}")))
                    .test_support()
                    .cursor_pointer()
                    .absolute()
                    .left(rb.bounds.origin.x - origin.x)
                    .top(rb.bounds.origin.y - origin.y)
                    .w(rb.bounds.size.width)
                    .h(rb.bounds.size.height)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.emit(EditorEvent::RetryImageUpload {
                            token: token.clone(),
                        });
                        window.focus(&this.focus_handle, cx);
                    }))
            }))
            .when_some(popover_el, |root, pop| root.child(pop))
            .when_some(footnote_el, |root, tip| root.child(tip))
            .into_any_element()
    }
}

fn find_matches_in_text(
    haystack: &str,
    base_offset: usize,
    query: &str,
    case_sensitive: bool,
) -> Vec<Range<usize>> {
    if query.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    if case_sensitive {
        return haystack
            .match_indices(query)
            .map(|(idx, m)| (base_offset + idx)..(base_offset + idx + m.len()))
            .collect();
    }

    let q_lower: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if q_lower.is_empty() {
        return Vec::new();
    }
    let hay_chars: Vec<(usize, char)> = haystack.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0usize;

    while i < hay_chars.len() {
        let mut h_idx = i;
        let mut q_idx = 0usize;
        let mut matched = true;

        while q_idx < q_lower.len() {
            if h_idx >= hay_chars.len() {
                matched = false;
                break;
            }
            let ch = hay_chars[h_idx].1;
            let mut lower_it = ch.to_lowercase();
            let mut char_ok = true;
            for lc in &mut lower_it {
                if q_idx >= q_lower.len() || lc != q_lower[q_idx] {
                    char_ok = false;
                    break;
                }
                q_idx += 1;
            }
            if !char_ok {
                matched = false;
                break;
            }
            h_idx += 1;
        }

        if matched && q_idx == q_lower.len() {
            let start_byte = base_offset + hay_chars[i].0;
            let end_byte = if h_idx < hay_chars.len() {
                base_offset + hay_chars[h_idx].0
            } else {
                base_offset + haystack.len()
            };
            out.push(start_byte..end_byte);
            i = h_idx;
        } else {
            i += 1;
        }
    }
    out
}

fn minimal_diff_span<'a>(old_s: &str, new_s: &'a str) -> (Range<usize>, &'a str) {
    let old_b = old_s.as_bytes();
    let new_b = new_s.as_bytes();
    let mut prefix = 0usize;
    let max_prefix = old_b.len().min(new_b.len());
    while prefix < max_prefix && old_b[prefix] == new_b[prefix] {
        prefix += 1;
    }
    while prefix > 0 && (!old_s.is_char_boundary(prefix) || !new_s.is_char_boundary(prefix)) {
        prefix -= 1;
    }

    let mut suffix = 0usize;
    while suffix < (old_b.len() - prefix).min(new_b.len() - prefix)
        && old_b[old_b.len() - 1 - suffix] == new_b[new_b.len() - 1 - suffix]
    {
        suffix += 1;
    }
    while suffix > 0
        && (!old_s.is_char_boundary(old_b.len() - suffix)
            || !new_s.is_char_boundary(new_b.len() - suffix))
    {
        suffix -= 1;
    }

    let old_end = old_b.len() - suffix;
    let new_end = new_b.len() - suffix;
    (prefix..old_end, &new_s[prefix..new_end])
}

fn clip_preview_lines(s: &str, max_lines: usize) -> String {
    let trimmed = s.trim_end_matches(['\r', '\n']);
    let mut out = Vec::new();
    for line in trimmed.lines().take(max_lines) {
        out.push(line);
    }
    if trimmed.lines().count() > max_lines {
        out.push("...");
    }
    out.join("\n")
}

fn image_format_ext(fmt: gpui_kit::ImageFormat) -> &'static str {
    match fmt {
        gpui_kit::ImageFormat::Png => "png",
        gpui_kit::ImageFormat::Jpeg => "jpg",
        gpui_kit::ImageFormat::Webp => "webp",
        gpui_kit::ImageFormat::Gif => "gif",
        gpui_kit::ImageFormat::Svg => "svg",
        gpui_kit::ImageFormat::Bmp => "bmp",
        gpui_kit::ImageFormat::Tiff => "tiff",
        gpui_kit::ImageFormat::Ico => "ico",
        gpui_kit::ImageFormat::Pnm => "pnm",
    }
}

fn supported_image_ext(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" => Some(ext),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{
        AppContext, Entity, Image as GpuiImage, ImageFormat as GpuiImageFormat, InputEvent,
        InputHandler, Modifiers, TestAppContext,
        test::{TestInput, TestWindowExt},
    };
    use naoi_md::Block;
    use naoi_theme::NaoiTheme;
    use std::cell::RefCell;
    use std::rc::Rc;

    fn mount_editor(
        cx: &mut TestAppContext,
    ) -> (
        gpui_kit::WindowHandle<NaoiEditor>,
        Entity<NaoiEditor>,
        Rc<RefCell<Vec<EditorEvent>>>,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            NaoiEditor::register_keybindings(cx);
        });
        let events = Rc::new(RefCell::new(Vec::new()));
        let events_clone = events.clone();
        let window = cx.add_window(NaoiEditor::new);
        let editor = window.root(cx).expect("root editor entity");
        cx.update(|cx| {
            cx.subscribe(&editor, move |_, event, _| {
                events_clone.borrow_mut().push(event.clone());
            })
            .detach();
        });
        cx.update_window(window.into(), |_, window, cx| {
            let focus = editor.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            window.render_frame(cx);
        })
        .expect("focus and initial render");
        (window, editor, events)
    }

    fn handler_for(
        editor: &Entity<NaoiEditor>,
        window: &Window,
    ) -> ElementInputHandler<NaoiEditor> {
        let bounds = window.find("naoi-editor").bounds();
        ElementInputHandler::new(bounds, editor.clone())
    }

    fn minimal_1x1_png() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }

    // -------------------------------------------------------------------------
    // Step 0 IME and Core Keybinding Regression Tests
    // -------------------------------------------------------------------------

    #[gpui_kit::test]
    fn macos_pinyin_segmented_preedit_and_commit(cx: &mut TestAppContext) {
        let (handle, editor, events) = mount_editor(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            let bounds = window.find("naoi-editor").bounds();
            let mut input = TestInput::new(ElementInputHandler::new(bounds, editor.clone()), window);

            input.compose_text(None, "ni hao", Some(0..2), cx);
            assert!(editor.read(cx).has_ime_preedit());
            assert_eq!(input.marked_text_range(cx), Some(0..6));
            assert_eq!(input.selected_text_range(cx).unwrap().range, 0..2);
            assert_eq!(editor.read(cx).text(), "ni hao");

            let mut raw = ElementInputHandler::new(bounds, editor.clone());
            raw.replace_and_mark_text_in_range(Some(0..2), "你", Some(1..1), window, cx);
            assert_eq!(editor.read(cx).text(), "你 hao");
            assert_eq!(raw.marked_text_range(window, cx), Some(0..5));
            assert_eq!(raw.selected_text_range(false, window, cx).unwrap().range, 1..1);

            raw.replace_text_in_range(None, "你好", window, cx);
            window.render_frame(cx);
            assert!(!editor.read(cx).has_ime_preedit());
            assert_eq!(editor.read(cx).text(), "你好");
            assert_eq!(raw.marked_text_range(window, cx), None);
            assert_eq!(raw.selected_text_range(false, window, cx).unwrap().range, 2..2);

            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "");
        })
        .unwrap();

        assert!(events
            .borrow()
            .iter()
            .any(|e| matches!(e, EditorEvent::BufferChanged)));
    }

    #[gpui_kit::test]
    fn windows_ime_replacement_and_emoji_surrogate_pair_utf16_offsets(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            window.input("A🦀Z", cx);
            assert_eq!(editor.read(cx).text(), "A🦀Z");

            let mut handler = handler_for(&editor, window);
            assert_eq!(handler.selected_text_range(false, window, cx).unwrap().range, 4..4);

            handler.replace_and_mark_text_in_range(Some(1..3), "に🦀", Some(1..3), window, cx);
            window.render_frame(cx);
            assert_eq!(editor.read(cx).text(), "Aに🦀Z");
            assert_eq!(handler.marked_text_range(window, cx), Some(1..4));
            assert_eq!(handler.selected_text_range(false, window, cx).unwrap().range, 2..4);

            let mut adjusted = None;
            assert_eq!(
                handler.text_for_range(2..4, &mut adjusted, window, cx),
                Some("🦀".to_string())
            );
            assert_eq!(adjusted, Some(2..4));

            handler.replace_and_mark_text_in_range(None, "日本", Some(2..2), window, cx);
            window.render_frame(cx);
            assert_eq!(editor.read(cx).text(), "A日本Z");
            assert_eq!(handler.marked_text_range(window, cx), Some(1..3));
            assert_eq!(handler.selected_text_range(false, window, cx).unwrap().range, 3..3);

            handler.replace_text_in_range(None, "日本語", window, cx);
            window.render_frame(cx);
            assert_eq!(editor.read(cx).text(), "A日本語Z");
            assert_eq!(handler.marked_text_range(window, cx), None);
            assert_eq!(handler.selected_text_range(false, window, cx).unwrap().range, 4..4);

            window.input("x", cx);
            assert_eq!(editor.read(cx).text(), "A日本語xZ");
            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "A日本語Z");
            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "A🦀Z");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn linux_ibus_fcitx5_unmark_text_and_monotonic_bounds_for_range(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            let bounds = window.find("naoi-editor").bounds();
            let mut input = TestInput::new(ElementInputHandler::new(bounds, editor.clone()), window);

            input.compose_text(None, "に", None, cx);
            input.compose_text(None, "日本", None, cx);
            input.unmark_text(cx);

            assert!(!editor.read(cx).has_ime_preedit());
            assert_eq!(input.marked_text_range(cx), None);
            assert_eq!(input.selected_text_range(cx).unwrap().range, 2..2);
            assert_eq!(editor.read(cx).text(), "日本");

            let mut handler = ElementInputHandler::new(bounds, editor.clone());
            handler.replace_and_mark_text_in_range(None, "\n第二行🦀", None, window, cx);

            let b0 = handler.bounds_for_range(0..0, window, cx).unwrap();
            let b1 = handler.bounds_for_range(1..1, window, cx).unwrap();
            let b2 = handler.bounds_for_range(2..2, window, cx).unwrap();
            let b3 = handler.bounds_for_range(3..3, window, cx).unwrap();
            let b4 = handler.bounds_for_range(6..6, window, cx).unwrap();
            let b5 = handler.bounds_for_range(8..8, window, cx).unwrap();

            assert!(b0.origin.x < b1.origin.x && b1.origin.x < b2.origin.x);
            assert!((b0.origin.y - b1.origin.y).abs() < px(0.5));
            assert!(b3.origin.y > b0.origin.y);
            assert!(b3.origin.x < b4.origin.x && b4.origin.x < b5.origin.x);

            let span = handler.bounds_for_range(0..2, window, cx).unwrap();
            assert!(span.size.width > px(5.0));
            assert!(span.size.height > px(10.0));

            handler.unmark_text(window, cx);
            assert_eq!(editor.read(cx).text(), "日本\n第二行🦀");
            assert_eq!(editor.read(cx).char_count(), 6);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn keybindings_undo_coalescing_clipboard_and_source_mode(cx: &mut TestAppContext) {
        let (handle, editor, events) = mount_editor(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            assert_eq!(editor.read(cx).placeholder().as_ref(), "今天想写点什么");
            assert!(!editor.read(cx).is_source_mode());

            window.input("hello", cx);
            assert_eq!(editor.read(cx).text(), "hello");
            assert_eq!(editor.read(cx).char_count(), 5);

            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "");
            window.press("secondary-shift-z", cx);
            assert_eq!(editor.read(cx).text(), "hello");

            window.press("secondary-a", cx);
            window.press("secondary-c", cx);
            window.press("backspace", cx);
            assert_eq!(editor.read(cx).text(), "");
            window.press("secondary-v", cx);
            assert_eq!(editor.read(cx).text(), "hello");
            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "");
            window.press("secondary-y", cx);
            assert_eq!(editor.read(cx).text(), "hello");

            window.press("enter", cx);
            window.input("世界", cx);
            assert_eq!(editor.read(cx).text(), "hello\n世界");
            assert_eq!(editor.read(cx).char_count(), 7);

            window.press("shift-left", cx);
            let mut handler = handler_for(&editor, window);
            let sel = handler.selected_text_range(false, window, cx).unwrap();
            assert!(sel.reversed);
            assert_eq!(sel.range, 7..8);

            window.press("secondary-/", cx);
            assert!(editor.read(cx).is_source_mode());
            window.press("secondary-/", cx);
            assert!(!editor.read(cx).is_source_mode());
        })
        .unwrap();

        let source_toggles: Vec<bool> = events
            .borrow()
            .iter()
            .filter_map(|e| match e {
                EditorEvent::SourceModeToggled { source_mode } => Some(*source_mode),
                _ => None,
            })
            .collect();
        assert_eq!(source_toggles, vec![true, false]);
    }

    #[gpui_kit::test]
    fn formatting_shortcuts_lists_and_line_moves(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            // Enter continues a list and an empty item ends it.
            window.input("- one", cx);
            window.press("enter", cx);
            window.input("two", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two");
            window.press("enter", cx);
            window.press("enter", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two\n");
            // Shift-Enter is a plain newline.
            window.input("1. a", cx);
            window.press("shift-enter", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two\n1. a\n");
            window.press("secondary-z", cx);

            // Bold wraps the selection, undo restores it in one step.
            window.press("shift-left", cx);
            window.press("secondary-shift-b", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two\n1. **a**");
            assert_eq!(editor.read(cx).selection_char_count(), 1);
            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two\n1. a");

            // Typing a bracket around a selection wraps it. Undo kept "a" selected.
            window.input("[", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two\n1. [a]");
            window.press("secondary-z", cx);

            // Headings and line moves.
            window.press("secondary-2", cx);
            assert_eq!(editor.read(cx).text(), "- one\n- two\n## 1. a");
            window.press("secondary-0", cx);
            window.press("alt-up", cx);
            assert_eq!(editor.read(cx).text(), "- one\n1. a\n- two");
            window.press("alt-shift-down", cx);
            assert_eq!(editor.read(cx).text(), "- one\n1. a\n1. a\n- two");

            // Tab indents a list item.
            window.press("down", cx);
            window.press("tab", cx);
            assert_eq!(editor.read(cx).text(), "- one\n1. a\n1. a\n  - two");
            window.press("shift-tab", cx);
            assert_eq!(editor.read(cx).text(), "- one\n1. a\n1. a\n- two");
        })
        .unwrap();
    }

    // -------------------------------------------------------------------------
    // Steps 2, 3, and 6 Feature Tests
    // -------------------------------------------------------------------------

    #[test]
    fn style_from_palette_populates_day_and_night_semantic_colors() {
        let day = NaoiTheme::day().palette();
        let day_style = EditorStyle::from_palette(&day, false);
        assert_eq!(day_style.bg, day.bg_editor);
        assert_eq!(day_style.bg_surface, day.bg_surface);
        assert_eq!(day_style.border, day.border);
        assert_eq!(day_style.alert_note, day.alert_note);
        assert_eq!(day_style.alert_caution, day.alert_caution);
        assert_eq!(day_style.diff_added, day.diff_added);
        assert_eq!(day_style.diff_modified, day.diff_modified);
        assert_eq!(day_style.diff_deleted, day.diff_deleted);
        assert_eq!(day_style.code_bg, day.bg_surface);
        assert_eq!(day_style.link_color, day.accent);
        assert_eq!(day_style.max_width_px, None);
        assert!(!day_style.is_dark);

        let night = NaoiTheme::night().palette();
        let night_focus = EditorStyle::from_palette(&night, true);
        assert_eq!(night_focus.max_width_px, Some(680.0));
        assert!(night_focus.is_dark);
        assert_eq!(night_focus.alert_tip, night.alert_tip);
    }

    #[gpui_kit::test]
    fn front_matter_hiding_and_prefix_update_preserve_body_cursor(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let initial_doc = "---\ntitle: Draft One\ntags: [a]\n---\n\n# Body Heading\n\nBody text.";
        let updated_fm_doc =
            "---\ntitle: Updated Title\ntags: [a, b, c]\ndraft: false\n---\n\n# Body Heading\n\nBody text.";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(initial_doc, cx);
            });
            window.render_frame(cx);

            let fm_len = editor.read(cx).body_start();
            assert!(fm_len > 0);
            assert!(!editor.read(cx).is_front_matter_visible_in_editor());
            // Visual items must skip the Front Matter lines.
            let has_fm_line = editor.read(cx).layout.items.iter().any(|item| match item {
                layout::VisualItem::TextLine(l) => l.raw_start < fm_len,
                _ => false,
            });
            assert!(!has_fm_line);

            // Place caret inside "Body text." and verify Cmd+A + Backspace never touches Front Matter.
            let body_pos = initial_doc.find("Body text.").unwrap() + 4;
            editor.update(cx, |ed, cx| {
                ed.set_caret_byte(body_pos, cx);
                ed.update_front_matter_prefix(updated_fm_doc, cx);
            });
            window.render_frame(cx);

            let expected_pos = updated_fm_doc.find("Body text.").unwrap() + 4;
            assert_eq!(editor.read(cx).caret_byte(), expected_pos);
            assert_eq!(editor.read(cx).text(), updated_fm_doc);

            // Select All and Backspace removes only body, preserving Front Matter intact.
            window.press("secondary-a", cx);
            window.press("backspace", cx);
            assert_eq!(
                editor.read(cx).text(),
                "---\ntitle: Updated Title\ntags: [a, b, c]\ndraft: false\n---\n"
            );

            // Toggle Front Matter visibility on.
            editor.update(cx, |ed, cx| {
                ed.set_front_matter_visible_in_editor(true, cx);
            });
            window.render_frame(cx);
            assert!(editor.read(cx).is_front_matter_visible_in_editor());
            let shows_fm = editor.read(cx).layout.items.iter().any(|item| match item {
                layout::VisualItem::TextLine(l) => l.raw_start == 0,
                _ => false,
            });
            assert!(shows_fm);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn live_rendering_hides_and_reveals_delimiters_without_mutating_rope(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let md = "# Heading One\n\nParagraph with **bold**, *italic*, ~~strike~~, `code`, ^2^, ~3~.\n";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(md, cx);
                // Place caret at end (empty line after paragraph) so both Heading and Paragraph are inactive.
                ed.set_caret_byte(md.len(), cx);
            });
            window.render_frame(cx);

            let items = &editor.read(cx).layout.items;
            let h_text = match &items[0] {
                layout::VisualItem::TextLine(l) => l.display_text.as_ref().to_string(),
                _ => panic!("expected heading text line"),
            };
            let p_text = match &items[2] {
                layout::VisualItem::TextLine(l) => l.display_text.as_ref().to_string(),
                _ => panic!("expected paragraph text line"),
            };
            assert_eq!(h_text, "Heading One");
            assert!(!p_text.contains("**"));
            assert!(!p_text.contains('*'));
            assert!(!p_text.contains("~~"));
            assert!(!p_text.contains('`'));
            assert!(p_text.contains("bold"));
            assert!(p_text.contains("italic"));
            assert!(p_text.contains("strike"));
            assert!(p_text.contains("code"));
            // Rope text remains untouched.
            assert_eq!(editor.read(cx).text(), md);

            // Move caret inside Heading -> reveals `# `.
            editor.update(cx, |ed, cx| {
                ed.set_caret_byte(3, cx);
            });
            window.render_frame(cx);
            let h_active = match &editor.read(cx).layout.items[0] {
                layout::VisualItem::TextLine(l) => l.display_text.as_ref().to_string(),
                _ => panic!("expected heading text line"),
            };
            assert_eq!(h_active, "# Heading One");
            assert_eq!(editor.read(cx).text(), md);

            // Move caret inside Paragraph -> reveals `**`, `*`, `~~`, `` ` ``.
            let para_pos = md.find("bold").unwrap();
            editor.update(cx, |ed, cx| {
                ed.set_caret_byte(para_pos, cx);
            });
            window.render_frame(cx);
            let p_active = match &editor.read(cx).layout.items[2] {
                layout::VisualItem::TextLine(l) => l.display_text.as_ref().to_string(),
                _ => panic!("expected paragraph text line"),
            };
            assert!(p_active.contains("**bold**"));
            assert!(p_active.contains("*italic*"));
            assert!(p_active.contains("~~strike~~"));
            assert!(p_active.contains("`code`"));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn task_list_checkbox_click_toggles_rope_undoably(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let md = "- [ ] First task\n- [x] Second task\n\nTrailing";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(md, cx);
                ed.set_caret_byte(md.len(), cx);
            });
            window.render_frame(cx);

            // Click first task checkbox -> toggles `[ ]` to `[x]`.
            window.click("task-checkbox-0", cx);
            assert_eq!(
                editor.read(cx).text(),
                "- [x] First task\n- [x] Second task\n\nTrailing"
            );

            // Click second task checkbox -> toggles `[x]` to `[ ]`.
            window.click("task-checkbox-1", cx);
            assert_eq!(
                editor.read(cx).text(),
                "- [x] First task\n- [ ] Second task\n\nTrailing"
            );

            // Undo reverts the checkbox toggle.
            window.press("secondary-z", cx);
            assert_eq!(
                editor.read(cx).text(),
                "- [x] First task\n- [x] Second task\n\nTrailing"
            );
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn alerts_tables_code_footnotes_links_math_and_images_render_and_interact(
        cx: &mut TestAppContext,
    ) {
        let tmp = tempfile::tempdir().expect("temp dir");
        let img_path = tmp.path().join("assets").join("dot.png");
        std::fs::create_dir_all(img_path.parent().unwrap()).unwrap();
        std::fs::write(&img_path, minimal_1x1_png()).unwrap();

        let md = "\
> [!NOTE]
> Note text

> [!TIP]
> Tip text

> [!IMPORTANT]
> Important text

> [!WARNING]
> Warning text

> [!CAUTION]
> Caution text

| ColA | ColB |
| :--- | ---: |
| left | 123  |

```rust
let answer = 42;
```

Visit [NAoi](https://naoi.example) and check[^fn1] and $x^2$.

$$
\\frac{1}{2}
$$

$$
\\unknowncmdnaoi
$$

![pixel](assets/dot.png)

![uploading](naoi-upload://99)

[^fn1]: Footnote body text.
";

        let (handle, editor, events) = mount_editor(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_article_dir(Some(tmp.path().to_path_buf()), cx);
                ed.set_document(md, cx);
                ed.set_image_upload_status(
                    "naoi-upload://99",
                    Some(ImageUploadStatus::Uploading { percent: 45 }),
                    cx,
                );
                ed.set_caret_byte(md.len(), cx);
            });
            window.render_frame(cx);

            let parsed_blocks = &editor.read(cx).parsed_document().blocks;
            let alert_count = parsed_blocks
                .iter()
                .filter(|b| matches!(b, Block::BlockQuote { alert: Some(_), .. }))
                .count();
            assert_eq!(alert_count, 5);

            // Verify relative image resolution.
            assert_eq!(
                editor.read(cx).resolve_image_path("assets/dot.png"),
                Some(tmp.path().join("assets/dot.png"))
            );

            // Verify table, valid math block, invalid math fallback, and images rendered as widgets.
            let mut saw_table = false;
            let mut saw_valid_math = false;
            let mut saw_fallback_math = false;
            let mut saw_local_img = false;
            let mut saw_upload_img = false;

            for item in &editor.read(cx).layout.items {
                if let layout::VisualItem::WidgetBlock(w) = item {
                    match &w.kind {
                        layout::WidgetBlockKind::Table(t) => {
                            saw_table = true;
                            assert_eq!(t.rows.len(), 2);
                        }
                        layout::WidgetBlockKind::MathBlock { rendered, .. } => {
                            if rendered.is_some() {
                                saw_valid_math = true;
                            } else {
                                saw_fallback_math = true;
                            }
                        }
                        layout::WidgetBlockKind::ImageBlock(img) => {
                            if img.src == "assets/dot.png" {
                                assert!(img.local_image.is_some());
                                saw_local_img = true;
                            } else if img.src == "naoi-upload://99" {
                                assert_eq!(
                                    img.upload_status,
                                    Some(ImageUploadStatus::Uploading { percent: 45 })
                                );
                                saw_upload_img = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            assert!(saw_table);
            assert!(saw_valid_math);
            assert!(saw_fallback_math);
            assert!(saw_local_img);
            assert!(saw_upload_img);

            // Hover over footnote ref shows footnote popover.
            let fn_bounds = editor.read(cx).layout.footnote_hitboxes[0].bounds;
            window.dispatch_event(
                gpui_kit::MouseMoveEvent {
                    position: fn_bounds.center(),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            assert!(window.try_find("footnote-popover").is_some());

            // Cmd/Ctrl+Click on link emits LinkClicked without moving caret into link source;
            // normal click enters link source.
            let link_center = editor.read(cx).layout.link_hitboxes[0].bounds.center();
            let caret_before_link_click = editor.read(cx).caret_byte();
            let sec_mods = Modifiers::secondary_key(cx);
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: link_center,
                    modifiers: sec_mods,
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                MouseUpEvent {
                    button: MouseButton::Left,
                    position: link_center,
                    modifiers: sec_mods,
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            assert_eq!(editor.read(cx).caret_byte(), caret_before_link_click);

            // Normal click on the link moves caret inside link text and reveals raw source.
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: link_center,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.dispatch_event(
                MouseUpEvent {
                    button: MouseButton::Left,
                    position: link_center,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            let link_start = md.find("[NAoi]").unwrap();
            let link_end = link_start + "[NAoi](https://naoi.example)".len();
            let caret = editor.read(cx).caret_byte();
            assert!(caret >= link_start && caret <= link_end);

            // Switch upload status to Failed and click Retry button.
            editor.update(cx, |ed, cx| {
                ed.set_image_upload_status(
                    "naoi-upload://99",
                    Some(ImageUploadStatus::Failed {
                        error: "timeout".to_string(),
                    }),
                    cx,
                );
                ed.set_caret_byte(md.len(), cx);
            });
            window.render_frame(cx);
            window.click("image-retry-0", cx);

            // Replace placeholder token with final remote URL.
            let replaced = editor.update(cx, |ed, cx| {
                ed.replace_image_token("naoi-upload://99", "https://cdn.example/img.webp", cx)
            });
            assert!(replaced);
            assert!(editor
                .read(cx)
                .text()
                .contains("![uploading](https://cdn.example/img.webp)"));

            // Click into rendered table switches table to raw pipe source.
            let table_pos = editor
                .read(cx)
                .layout
                .items
                .iter()
                .find_map(|it| match it {
                    layout::VisualItem::WidgetBlock(w)
                        if matches!(w.kind, layout::WidgetBlockKind::Table(_)) =>
                    {
                        Some((w.y, w.height))
                    }
                    _ => None,
                })
                .expect("table widget");
            let origin_x = editor.read(cx).layout.geometry.origin_x;
            let origin_y = editor.read(cx).layout.geometry.bounds.origin.y
                + editor.read(cx).layout.geometry.pad_y
                - editor.read(cx).scroll_offset_y();
            let table_click = point(origin_x + px(20.0), origin_y + table_pos.0 + px(12.0));
            window.dispatch_event(
                MouseDownEvent {
                    button: MouseButton::Left,
                    position: table_click,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }
                .to_platform_input(),
                cx,
            );
            window.render_frame(cx);
            let has_raw_table_line = editor.read(cx).layout.items.iter().any(|it| match it {
                layout::VisualItem::TextLine(l) => l.display_text.contains("| ColA |"),
                _ => false,
            });
            assert!(has_raw_table_line);
        })
        .unwrap();

        assert!(events.borrow().iter().any(|e| matches!(
            e,
            EditorEvent::LinkClicked { url } if url == "https://naoi.example"
        )));
        assert!(events.borrow().iter().any(|e| matches!(
            e,
            EditorEvent::RetryImageUpload { token } if token == "naoi-upload://99"
        )));
    }

    #[gpui_kit::test]
    fn paragraph_focus_and_typewriter_centering(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let mut lines = Vec::new();
        for i in 0..40 {
            lines.push(format!("Paragraph line {i}\n"));
        }
        let md = lines.join("\n");

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(&md, cx);
                ed.set_paragraph_focus(true, cx);
                ed.set_typewriter_mode(true, cx);
                let mid = md.find("Paragraph line 20").unwrap();
                ed.set_caret_byte(mid, cx);
            });
            window.render_frame(cx);

            let dimmed_count = editor
                .read(cx)
                .layout
                .items
                .iter()
                .filter(|it| matches!(it, layout::VisualItem::TextLine(l) if l.decor.dimmed))
                .count();
            let active_count = editor
                .read(cx)
                .layout
                .items
                .iter()
                .filter(|it| matches!(it, layout::VisualItem::TextLine(l) if !l.decor.dimmed))
                .count();
            assert!(dimmed_count > 10);
            assert!(active_count >= 1);

            // Verify caret line stays centered vertically in viewport.
            let ed = editor.read(cx);
            let bounds = ed.layout.geometry.bounds;
            let pad_y = ed.layout.geometry.pad_y;
            let line_h = ed.layout.line_height_at_byte(&ed.model, ed.caret_byte());
            let caret_local = ed.layout.position_for_byte(&ed.model, ed.caret_byte());
            let screen_center_y =
                bounds.origin.y + pad_y - ed.scroll_offset_y() + caret_local.y + line_h * 0.5;
            let viewport_center_y = bounds.origin.y + pad_y + (bounds.size.height - pad_y * 2.0) * 0.5;
            assert!((screen_center_y - viewport_center_y).abs() < px(2.0));
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn find_and_replace_next_prev_replace_and_replace_all(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let doc = "Alpha beta ALPHA gamma alpha";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(doc, cx);
                ed.open_find(cx);
                ed.set_find_case_sensitive(false, cx);
                ed.set_find_query("alpha", cx);
            });
            window.render_frame(cx);
            assert_eq!(editor.read(cx).find_state().matches.len(), 3);

            let first = editor.update(cx, |ed, cx| ed.find_next(cx)).unwrap();
            assert_eq!(&doc[first.clone()], "Alpha");
            let second = editor.update(cx, |ed, cx| ed.find_next(cx)).unwrap();
            assert_eq!(&doc[second.clone()], "ALPHA");
            let back = editor.update(cx, |ed, cx| ed.find_prev(cx)).unwrap();
            assert_eq!(&doc[back], "Alpha");

            editor.update(cx, |ed, cx| {
                ed.set_replace_text("One", cx);
                assert!(ed.replace_current(cx));
            });
            assert_eq!(editor.read(cx).text(), "One beta ALPHA gamma alpha");

            // Case-sensitive search matches only lowercase "alpha".
            editor.update(cx, |ed, cx| {
                ed.set_find_case_sensitive(true, cx);
            });
            assert_eq!(editor.read(cx).find_state().matches.len(), 1);

            // Replace all case-insensitive.
            editor.update(cx, |ed, cx| {
                ed.set_find_case_sensitive(false, cx);
                ed.set_replace_text("Z", cx);
                let count = ed.replace_all(cx);
                assert_eq!(count, 2);
            });
            assert_eq!(editor.read(cx).text(), "One beta Z gamma Z");

            // Single undo reverts replace_all cleanly.
            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), "One beta ALPHA gamma alpha");
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn gutter_diff_markers_and_undoable_hunk_revert(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let base = "line 1\nline 2\nline 3\n";
        let current = "line 1\nline TWO\nline 3\nline 4\n";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(current, cx);
                ed.set_diff_base(Some(base.to_string()), cx);
            });
            window.render_frame(cx);

            assert_eq!(editor.read(cx).unmarked_change_count(), 2);
            window.click("gutter-marker-0", cx);
            assert!(window.try_find("gutter-diff-popover").is_some());

            window.click("gutter-revert-button", cx);
            assert_eq!(editor.read(cx).text(), "line 1\nline 2\nline 3\nline 4\n");
            assert_eq!(editor.read(cx).unmarked_change_count(), 1);

            // Undo reverts the hunk revert.
            window.press("secondary-z", cx);
            assert_eq!(editor.read(cx).text(), current);
            assert_eq!(editor.read(cx).unmarked_change_count(), 2);
        })
        .unwrap();
    }

    #[gpui_kit::test]
    fn version_diff_mode_and_escape_exit(cx: &mut TestAppContext) {
        let (handle, editor, events) = mount_editor(cx);
        let old_md = "# Title\n\nOld sentence.";
        let new_md = "# Title\n\nNew sentence.";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(new_md, cx);
                ed.set_version_diff(Some((old_md.to_string(), new_md.to_string())), cx);
            });
            window.render_frame(cx);
            assert!(editor.read(cx).is_version_diff_active());
            assert_eq!(editor.read(cx).version_diffs().len(), 2);
            assert!(window.try_find("naoi-version-diff").is_some());

            window.press("escape", cx);
            window.render_frame(cx);
            assert!(!editor.read(cx).is_version_diff_active());
            assert!(window.try_find("naoi-editor").is_some());
        })
        .unwrap();

        assert!(events
            .borrow()
            .iter()
            .any(|e| matches!(e, EditorEvent::ExitVersionDiff)));
    }

    #[gpui_kit::test]
    fn clipboard_image_paste_and_file_drop_emit_image_paste_requested(cx: &mut TestAppContext) {
        let (handle, editor, events) = mount_editor(cx);
        let tmp = tempfile::tempdir().unwrap();
        let drop_img = tmp.path().join("shot.png");
        std::fs::write(&drop_img, minimal_1x1_png()).unwrap();

        cx.update_window(handle.into(), |_, window, cx| {
            let png = minimal_1x1_png();
            let img = GpuiImage::from_bytes(GpuiImageFormat::Png, png.clone());
            cx.write_to_clipboard(ClipboardItem::new_image(&img));
            window.press("secondary-v", cx);

            // Simulate file drop via ExternalPaths directly onto handler.
            editor.update(cx, |ed, cx| {
                let paths = ExternalPaths(vec![drop_img.clone()].into());
                ed.on_external_drop(&paths, window, cx);
            });
        })
        .unwrap();

        let paste_events: Vec<(usize, String, usize)> = events
            .borrow()
            .iter()
            .filter_map(|e| match e {
                EditorEvent::ImagePasteRequested {
                    bytes,
                    ext,
                    insert_byte_offset,
                } => Some((bytes.len(), ext.clone(), *insert_byte_offset)),
                _ => None,
            })
            .collect();
        assert_eq!(paste_events.len(), 2);
        assert_eq!(paste_events[0].1, "png");
        assert_eq!(paste_events[1].1, "png");
    }

    #[gpui_kit::test]
    fn headings_inline_math_rule_and_deleted_gutter_revert(cx: &mut TestAppContext) {
        let (handle, editor, _events) = mount_editor(cx);
        let md = "# H1 Title\n\n## H2 Title\n\nInline $a+b$ and bad $\\frac{1}{$ here.\n\n---\n\nEnd line.";

        cx.update_window(handle.into(), |_, window, cx| {
            editor.update(cx, |ed, cx| {
                ed.set_document(md, cx);
                ed.set_caret_byte(md.len(), cx);
            });
            window.render_frame(cx);

            let items = &editor.read(cx).layout.items;
            let h1_lh = match &items[0] {
                layout::VisualItem::TextLine(l) => l.line_height,
                _ => panic!("expected H1 line"),
            };
            let h2_lh = match &items[2] {
                layout::VisualItem::TextLine(l) => l.line_height,
                _ => panic!("expected H2 line"),
            };
            let p_overlays = match &items[4] {
                layout::VisualItem::TextLine(l) => &l.inline_overlays,
                _ => panic!("expected inline math paragraph"),
            };
            assert!(h1_lh > h2_lh);
            assert!(p_overlays
                .iter()
                .any(|o| matches!(o.kind, layout::InlineOverlayKind::InlineMath(_))));
            assert!(items.iter().any(|it| matches!(
                it,
                layout::VisualItem::WidgetBlock(w)
                    if matches!(w.kind, layout::WidgetBlockKind::ThematicBreak { .. })
            )));

            // Deleted line hunk in gutter reverts cleanly back to base.
            let base = "alpha\nremoved\nomega\n";
            let cur = "alpha\nomega\n";
            editor.update(cx, |ed, cx| {
                ed.set_document(cur, cx);
                ed.set_diff_base(Some(base.to_string()), cx);
            });
            window.render_frame(cx);
            assert_eq!(editor.read(cx).unmarked_change_count(), 1);
            window.click("gutter-marker-0", cx);
            window.click("gutter-revert-button", cx);
            assert_eq!(editor.read(cx).text(), base);
            assert_eq!(editor.read(cx).unmarked_change_count(), 0);
        })
        .unwrap();
    }
}
