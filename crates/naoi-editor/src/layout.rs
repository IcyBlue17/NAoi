use crate::highlight::highlight_code_lines;
use crate::live::{
    ActiveAnalysis, DisplaySegment, InactiveWidgetSpan, alert_color, alert_label,
    analyze_active_blocks, detect_list_marker_on_line, disp_to_raw, effective_block_end,
    heading_scale, merge_ranges, raw_to_disp,
};
use crate::math::{CachedMath, MathRenderCache};
use crate::model::EditorModel;
use crate::{EditorStyle, FindReplaceState, ImageLoader, ImageUploadStatus};
use gpui_kit::{
    App, BorderStyle, Bounds, Corners, Edges, Font, FontFallbacks, FontStyle, FontWeight, Hsla,
    Image as GpuiImage, ImageFormat as GpuiImageFormat, ImgResourceLoader, PathBuilder, Pixels,
    Point, RenderImage, Resource, SharedString, SharedUri, Size, StrikethroughStyle, TextAlign,
    TextRun, UnderlineStyle, Window, WrappedLine, fill, font, outline, point, px, quad, size,
};
use naoi_md::{AlertKind, Block, GutterHunk, GutterHunkKind, Inline, ParsedDocument, TableAlignment};
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) fn editor_font(family: &SharedString) -> Font {
    let mut f = font(family.clone());
    f.fallbacks = Some(FontFallbacks::from_fonts(vec![
        "LXGW WenKai".to_string(),
        "霞鹜文楷".to_string(),
        "Source Han Serif SC".to_string(),
        "思源宋体".to_string(),
        "PingFang SC".to_string(),
        "Noto Sans CJK SC".to_string(),
    ]));
    f
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct LayoutGeometry {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) origin_x: Pixels,
    pub(crate) pad_y: Pixels,
    pub(crate) wrap_width: Pixels,
    pub(crate) line_height: Pixels,
    pub(crate) font_size: Pixels,
}

impl Default for LayoutGeometry {
    fn default() -> Self {
        Self {
            bounds: Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0))),
            origin_x: px(32.0),
            pad_y: px(24.0),
            wrap_width: px(736.0),
            line_height: px(17.0 * 1.8),
            font_size: px(17.0),
        }
    }
}

pub(crate) struct LayoutParams<'a> {
    pub(crate) model: &'a EditorModel,
    pub(crate) parsed: &'a ParsedDocument,
    pub(crate) style: &'a EditorStyle,
    pub(crate) source_mode: bool,
    pub(crate) hide_front_matter: bool,
    pub(crate) paragraph_focus: bool,
    pub(crate) find_state: &'a FindReplaceState,
    pub(crate) hovered_link: Option<&'a Range<usize>>,
    pub(crate) upload_statuses: &'a HashMap<String, ImageUploadStatus>,
    pub(crate) image_preview_paths: &'a HashMap<String, PathBuf>,
    pub(crate) article_dir: Option<&'a Path>,
    pub(crate) math_cache: &'a mut MathRenderCache,
    pub(crate) gutter_hunks: &'a [GutterHunk],
    pub(crate) scroll_offset_y: Pixels,
}

pub(crate) struct PaintParams<'a> {
    pub(crate) style: &'a EditorStyle,
    pub(crate) placeholder: &'a SharedString,
    pub(crate) focused: bool,
    pub(crate) scroll_offset_y: Pixels,
    pub(crate) hide_front_matter: bool,
    pub(crate) source_mode: bool,
    pub(crate) body_start: usize,
    pub(crate) gutter_hunks: &'a [GutterHunk],
    pub(crate) active_gutter_hunk: Option<usize>,
}

#[derive(Clone)]
pub(crate) struct TaskCheckboxHitbox {
    pub(crate) cb_range: Range<usize>,
    pub(crate) checked: bool,
    pub(crate) bounds: Bounds<Pixels>,
}

#[derive(Clone)]
pub(crate) struct LinkHitbox {
    pub(crate) full_range: Range<usize>,
    pub(crate) url: String,
    pub(crate) bounds: Bounds<Pixels>,
}

#[derive(Clone)]
pub(crate) struct FootnoteHitbox {
    pub(crate) label: String,
    pub(crate) bounds: Bounds<Pixels>,
}

#[derive(Clone)]
pub(crate) struct ImageRetryHitbox {
    pub(crate) token: String,
    pub(crate) bounds: Bounds<Pixels>,
}

#[derive(Clone)]
pub(crate) struct GutterHitbox {
    pub(crate) hunk_index: usize,
    pub(crate) bounds: Bounds<Pixels>,
}

pub(crate) enum InlineOverlayKind {
    ShapedSuper(gpui_kit::ShapedLine),
    ShapedSub(gpui_kit::ShapedLine),
    FootnoteRef {
        label: String,
        line: gpui_kit::ShapedLine,
    },
    InlineMath(CachedMath),
    InlineImageBadge(gpui_kit::ShapedLine),
}

pub(crate) struct InlineOverlay {
    pub(crate) disp_range: Range<usize>,
    pub(crate) kind: InlineOverlayKind,
}

#[derive(Clone)]
pub(crate) struct LinkSpanInfo {
    pub(crate) disp_range: Range<usize>,
    pub(crate) full_range: Range<usize>,
    pub(crate) url: String,
}

struct RawLinkInfo {
    line_text_range: Range<usize>,
    full_range: Range<usize>,
    url: String,
}

#[derive(Default)]
pub(crate) struct LineDecor {
    pub(crate) blockquote: Option<(Option<AlertKind>, bool, bool)>,
    pub(crate) alert_header: Option<AlertKind>,
    pub(crate) alert_header_inline: Option<AlertKind>,
    pub(crate) list_bullet: bool,
    pub(crate) indent_px: Pixels,
    pub(crate) task_checkbox: Option<(Range<usize>, bool, usize)>,
    pub(crate) code_block: Option<(bool, bool, Option<String>)>,
    pub(crate) empty_code_placeholder: bool,
    pub(crate) dimmed: bool,
}

pub(crate) struct VisualTextLine {
    pub(crate) raw_start: usize,
    pub(crate) raw_end: usize,
    pub(crate) y: Pixels,
    pub(crate) height: Pixels,
    pub(crate) x_offset: Pixels,
    pub(crate) text_y_offset: Pixels,
    pub(crate) wrapped_height: Pixels,
    pub(crate) line_height: Pixels,
    pub(crate) segments: Vec<DisplaySegment>,
    pub(crate) display_text: SharedString,
    pub(crate) style_hash: u64,
    pub(crate) wrapped: WrappedLine,
    pub(crate) inline_backgrounds: Vec<(Range<usize>, Hsla, f32, Option<Hsla>)>,
    pub(crate) inline_overlays: Vec<InlineOverlay>,
    pub(crate) link_spans: Vec<LinkSpanInfo>,
    pub(crate) decor: LineDecor,
}

pub(crate) struct RenderedTableCell {
    pub(crate) raw_range: Range<usize>,
    pub(crate) wrapped: WrappedLine,
    pub(crate) align: TextAlign,
    pub(crate) line_height: Pixels,
}

pub(crate) struct RenderedTableRow {
    pub(crate) is_header: bool,
    pub(crate) cells: Vec<RenderedTableCell>,
}

pub(crate) struct RenderedTable {
    pub(crate) raw_range: Range<usize>,
    pub(crate) col_widths: Vec<Pixels>,
    pub(crate) row_heights: Vec<Pixels>,
    pub(crate) rows: Vec<RenderedTableRow>,
    pub(crate) total_width: Pixels,
}

pub(crate) struct RenderedImageWidget {
    pub(crate) raw_range: Range<usize>,
    pub(crate) alt: String,
    pub(crate) src: String,
    pub(crate) is_remote: bool,
    pub(crate) upload_status: Option<ImageUploadStatus>,
    pub(crate) local_image: Option<Arc<RenderImage>>,
    pub(crate) display_size: Size<Pixels>,
}

pub(crate) enum WidgetBlockKind {
    ThematicBreak { raw_range: Range<usize> },
    Table(RenderedTable),
    MathBlock {
        raw_range: Range<usize>,
        content_range: Range<usize>,
        latex: String,
        rendered: Option<CachedMath>,
    },
    ImageBlock(RenderedImageWidget),
}

pub(crate) struct VisualWidgetBlock {
    pub(crate) y: Pixels,
    pub(crate) height: Pixels,
    pub(crate) dimmed: bool,
    pub(crate) kind: WidgetBlockKind,
}

impl VisualWidgetBlock {
    pub(crate) fn raw_range(&self) -> &Range<usize> {
        match &self.kind {
            WidgetBlockKind::ThematicBreak { raw_range } => raw_range,
            WidgetBlockKind::Table(t) => &t.raw_range,
            WidgetBlockKind::MathBlock { raw_range, .. } => raw_range,
            WidgetBlockKind::ImageBlock(img) => &img.raw_range,
        }
    }

    pub(crate) fn click_target_byte(&self, local_point: Point<Pixels>) -> usize {
        match &self.kind {
            WidgetBlockKind::ThematicBreak { raw_range } => raw_range.start,
            WidgetBlockKind::MathBlock { content_range, .. } => content_range.start,
            WidgetBlockKind::ImageBlock(img) => img.raw_range.start,
            WidgetBlockKind::Table(table) => {
                let mut row_y = self.y;
                for (r_idx, row) in table.rows.iter().enumerate() {
                    let rh = table.row_heights.get(r_idx).copied().unwrap_or(px(28.0));
                    if local_point.y <= row_y + rh || r_idx + 1 == table.rows.len() {
                        let mut col_x = px(0.0);
                        for (c_idx, cell) in row.cells.iter().enumerate() {
                            let cw = table.col_widths.get(c_idx).copied().unwrap_or(px(80.0));
                            if local_point.x <= col_x + cw || c_idx + 1 == row.cells.len() {
                                return cell.raw_range.start;
                            }
                            col_x += cw;
                        }
                        return table.raw_range.start;
                    }
                    row_y += rh;
                }
                table.raw_range.start
            }
        }
    }
}

pub(crate) enum VisualItem {
    TextLine(VisualTextLine),
    WidgetBlock(VisualWidgetBlock),
}

impl VisualItem {
    pub(crate) fn y(&self) -> Pixels {
        match self {
            Self::TextLine(l) => l.y,
            Self::WidgetBlock(w) => w.y,
        }
    }

    pub(crate) fn height(&self) -> Pixels {
        match self {
            Self::TextLine(l) => l.height,
            Self::WidgetBlock(w) => w.height,
        }
    }
}

pub(crate) struct EditorLayout {
    pub(crate) items: Vec<VisualItem>,
    pub(crate) line_to_item: Vec<Option<usize>>,
    pub(crate) geometry: LayoutGeometry,
    pub(crate) total_height: Pixels,
    pub(crate) task_checkboxes: Vec<TaskCheckboxHitbox>,
    pub(crate) link_hitboxes: Vec<LinkHitbox>,
    pub(crate) footnote_hitboxes: Vec<FootnoteHitbox>,
    pub(crate) image_retry_hitboxes: Vec<ImageRetryHitbox>,
    pub(crate) gutter_hitboxes: Vec<GutterHitbox>,
    local_image_cache: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    image_loader: Option<ImageLoader>,
    remote_image_sizes: HashMap<String, Size<Pixels>>,
    dirty: bool,
    last_revision: u64,
    last_caret: usize,
    last_sel: Range<usize>,
    last_source_mode: bool,
    last_hide_front_matter: bool,
    last_paragraph_focus: bool,
    last_find_hash: u64,
    last_hovered_link: Option<Range<usize>>,
    last_style_hash: u64,
    last_wrap_width: Pixels,
}

impl EditorLayout {
    pub(crate) fn new(style: &EditorStyle) -> Self {
        Self {
            items: Vec::new(),
            line_to_item: Vec::new(),
            geometry: LayoutGeometry::default(),
            total_height: px(0.0),
            task_checkboxes: Vec::new(),
            link_hitboxes: Vec::new(),
            footnote_hitboxes: Vec::new(),
            image_retry_hitboxes: Vec::new(),
            gutter_hitboxes: Vec::new(),
            local_image_cache: HashMap::new(),
            image_loader: None,
            remote_image_sizes: HashMap::new(),
            dirty: true,
            last_revision: u64::MAX,
            last_caret: usize::MAX,
            last_sel: 0..0,
            last_source_mode: false,
            last_hide_front_matter: true,
            last_paragraph_focus: false,
            last_find_hash: 0,
            last_hovered_link: None,
            last_style_hash: hash_style(style),
            last_wrap_width: px(0.0),
        }
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn clear_local_image_cache(&mut self) {
        self.local_image_cache.clear();
    }

    pub(crate) fn set_image_loader(&mut self, loader: Option<ImageLoader>) {
        self.image_loader = loader;
        self.local_image_cache.clear();
    }

    pub(crate) fn compute_geometry(
        style: &EditorStyle,
        bounds: Bounds<Pixels>,
    ) -> LayoutGeometry {
        let pad_x = if bounds.size.width > px(160.0) {
            px(32.0)
        } else {
            px(8.0)
        };
        let pad_y = if bounds.size.height > px(120.0) {
            px(24.0)
        } else {
            px(8.0)
        };
        let avail_w = (bounds.size.width - pad_x * 2.0).max(px(80.0));
        let wrap_width = match style.max_width_px {
            Some(max_w) => avail_w.min(px(max_w.max(80.0))),
            None => avail_w,
        };
        let origin_x = match style.max_width_px {
            Some(_) => bounds.origin.x + ((bounds.size.width - wrap_width) / 2.0).max(pad_x),
            None => bounds.origin.x + pad_x,
        };
        let font_size = px(style.font_size_px.max(8.0));
        let line_height = px((style.font_size_px * style.line_height_ratio).max(12.0));
        LayoutGeometry {
            bounds,
            origin_x,
            pad_y,
            wrap_width,
            line_height,
            font_size,
        }
    }

    pub(crate) fn ensure_layout(
        &mut self,
        params: LayoutParams<'_>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &App,
    ) {
        let LayoutParams {
            model,
            parsed,
            style,
            source_mode,
            hide_front_matter,
            paragraph_focus,
            find_state,
            hovered_link,
            upload_statuses,
            image_preview_paths,
            article_dir,
            math_cache,
            gutter_hunks,
            scroll_offset_y,
        } = params;

        let geometry = Self::compute_geometry(style, bounds);
        let style_hash = hash_style(style);
        let find_hash = hash_find(find_state);
        let revision = model.revision();
        let caret = model.head();
        let sel = model.selected_range();
        let hovered_owned = hovered_link.cloned();
        let wrap_matches = (self.last_wrap_width - geometry.wrap_width).abs() < px(0.25);

        let unchanged = !self.dirty
            && self.last_revision == revision
            && self.last_caret == caret
            && self.last_sel == sel
            && self.last_source_mode == source_mode
            && self.last_hide_front_matter == hide_front_matter
            && self.last_paragraph_focus == paragraph_focus
            && self.last_find_hash == find_hash
            && self.last_hovered_link == hovered_owned
            && self.last_style_hash == style_hash
            && wrap_matches
            && !self.items.is_empty();

        let min_visible_byte = if !source_mode && hide_front_matter {
            parsed.body_start
        } else {
            0
        };

        self.geometry = geometry;
        if unchanged {
            self.update_hitboxes(model, gutter_hunks, min_visible_byte, scroll_offset_y);
            return;
        }

        // Reuse unchanged wrapped lines by (display_text, style_hash) when geometry wrap matches.
        let can_reuse = self.last_style_hash == style_hash && wrap_matches;
        let previous = std::mem::take(&mut self.items);
        let mut line_cache: HashMap<(SharedString, u64), VecDeque<WrappedLine>> = HashMap::new();
        if can_reuse {
            for item in previous {
                if let VisualItem::TextLine(line) = item {
                    line_cache
                        .entry((line.display_text, line.style_hash))
                        .or_default()
                        .push_back(line.wrapped);
                }
            }
        }

        let doc = model.text();
        let rope = model.rope();
        let line_count = rope.len_lines().max(1);
        let mut line_ranges = Vec::with_capacity(line_count);
        for line_idx in 0..line_count {
            let s = rope.line_to_byte(line_idx);
            let e = model.line_content_end_byte(line_idx);
            line_ranges.push((s, e));
        }

        let analysis = analyze_active_blocks(
            &doc,
            parsed,
            caret,
            &sel,
            source_mode,
            hide_front_matter,
            &line_ranges,
        );

        let base_font = editor_font(&style.font_family);
        let base_font_id = window.text_system().resolve_font(&base_font);
        let base_space_w = window
            .text_system()
            .advance(base_font_id, geometry.font_size, ' ')
            .map(|s| s.width.as_f32())
            .unwrap_or(style.font_size_px * 0.55)
            .max(2.0);
        let dpr = window.scale_factor();

        // Precompute footnote index map (order of appearance).
        let mut footnote_numbers: HashMap<String, usize> = HashMap::new();
        for inline in &parsed.inlines {
            if let Inline::FootnoteRef { label, .. } = inline
                && !footnote_numbers.contains_key(label)
            {
                let next_idx = footnote_numbers.len() + 1;
                footnote_numbers.insert(label.clone(), next_idx);
            }
        }

        // Precompute syntect highlight spans for all fenced/indented code blocks.
        let mut code_line_colors: HashMap<usize, Vec<(Range<usize>, Hsla)>> = HashMap::new();
        for block in &parsed.blocks {
            if let Block::CodeBlock {
                lang,
                code_range,
                fence_ranges,
                ..
            } = block
            {
                let mut code_lines_meta: Vec<(usize, usize, usize)> = Vec::new();
                for (l_idx, &(ls, le)) in line_ranges.iter().enumerate() {
                    if analysis.skipped_lines.contains(&l_idx) {
                        continue;
                    }
                    let is_fence = fence_ranges
                        .iter()
                        .any(|fr| fr.start >= ls && fr.end <= le && fr.start <= fr.end);
                    if !is_fence && le >= code_range.start && ls < code_range.end {
                        let c_start = ls.max(code_range.start);
                        let c_end = le.min(code_range.end);
                        code_lines_meta.push((l_idx, c_start, c_end));
                    }
                }
                if !code_lines_meta.is_empty() {
                    let slices: Vec<&str> = code_lines_meta
                        .iter()
                        .map(|&(_, s, e)| doc.get(s..e).unwrap_or(""))
                        .collect();
                    let highlighted = highlight_code_lines(
                        lang.as_deref(),
                        &slices,
                        style.is_dark,
                        style.text,
                    );
                    for ((l_idx, c_start, _), spans) in code_lines_meta.into_iter().zip(highlighted)
                    {
                        let abs_spans = spans
                            .into_iter()
                            .map(|(r, col)| ((c_start + r.start)..(c_start + r.end), col))
                            .collect();
                        code_line_colors.insert(l_idx, abs_spans);
                    }
                }
            }
        }

        let marked = model.marked_range();
        let mut items: Vec<VisualItem> = Vec::with_capacity(line_count);
        let mut line_to_item: Vec<Option<usize>> = vec![None; line_count];
        let mut task_counter = 0usize;
        let mut y = px(0.0);

        for line_idx in 0..line_count {
            if let Some(widget_idx) = analysis.line_to_widget[line_idx] {
                if analysis.skipped_lines.contains(&line_idx) {
                    continue;
                }
                if let Some(widget) = self.build_widget_block(
                    &analysis.widgets[widget_idx],
                    &doc,
                    parsed,
                    &analysis,
                    paragraph_focus,
                    caret,
                    style,
                    geometry.wrap_width,
                    geometry.line_height,
                    dpr,
                    upload_statuses,
                    image_preview_paths,
                    article_dir,
                    math_cache,
                    &base_font,
                    y,
                    window,
                    cx,
                ) {
                    let item_idx = items.len();
                    let span_lines = match &analysis.widgets[widget_idx] {
                        InactiveWidgetSpan::Table {
                            start_line,
                            end_line,
                            ..
                        }
                        | InactiveWidgetSpan::MathBlock {
                            start_line,
                            end_line,
                            ..
                        }
                        | InactiveWidgetSpan::StandaloneImage {
                            start_line,
                            end_line,
                            ..
                        } => *start_line..=*end_line,
                        InactiveWidgetSpan::ThematicBreak { line_idx: l, .. } => *l..=*l,
                    };
                    for l in span_lines {
                        if l < line_to_item.len() {
                            line_to_item[l] = Some(item_idx);
                        }
                    }
                    y += widget.height;
                    items.push(VisualItem::WidgetBlock(widget));
                    continue;
                }
            }

            if analysis.skipped_lines.contains(&line_idx) {
                continue;
            }

            let (raw_start, raw_end) = line_ranges[line_idx];
            let line_str = doc.get(raw_start..raw_end).unwrap_or("");
            let line_is_caret = caret >= raw_start && caret <= raw_end;
            let dimmed = paragraph_focus
                && !line_is_caret
                && !analysis
                    .focus_ranges
                    .iter()
                    .any(|r| r.start <= raw_end && r.end >= raw_start);

            let line_item = build_visual_text_line(
                line_idx,
                raw_start,
                raw_end,
                line_str,
                &doc,
                parsed,
                &analysis,
                source_mode,
                dimmed,
                style,
                &geometry,
                &base_font,
                base_space_w,
                dpr,
                marked.as_ref(),
                find_state,
                hovered_link,
                code_line_colors.get(&line_idx).map(Vec::as_slice),
                &footnote_numbers,
                math_cache,
                &mut task_counter,
                &mut line_cache,
                y,
                window,
            );

            let item_idx = items.len();
            line_to_item[line_idx] = Some(item_idx);
            y += line_item.height;
            items.push(VisualItem::TextLine(line_item));
        }

        // For skipped fence lines in inactive CodeBlocks, point line_to_item to the nearest visible code line.
        if !source_mode {
            for l_idx in 0..line_count {
                if line_to_item[l_idx].is_none() && analysis.hidden_fence_lines.contains(&l_idx) {
                    if let Some(next_vis) = (l_idx + 1..line_count).find_map(|i| line_to_item[i]) {
                        line_to_item[l_idx] = Some(next_vis);
                    } else if let Some(prev_vis) = (0..l_idx).rev().find_map(|i| line_to_item[i]) {
                        line_to_item[l_idx] = Some(prev_vis);
                    }
                }
            }
        }

        self.items = items;
        self.line_to_item = line_to_item;
        self.total_height = y;
        self.dirty = false;
        self.last_revision = revision;
        self.last_caret = caret;
        self.last_sel = sel;
        self.last_source_mode = source_mode;
        self.last_hide_front_matter = hide_front_matter;
        self.last_paragraph_focus = paragraph_focus;
        self.last_find_hash = find_hash;
        self.last_hovered_link = hovered_owned;
        self.last_style_hash = style_hash;
        self.last_wrap_width = geometry.wrap_width;
        self.update_hitboxes(model, gutter_hunks, min_visible_byte, scroll_offset_y);
    }

    pub(crate) fn update_hitboxes(
        &mut self,
        model: &EditorModel,
        gutter_hunks: &[GutterHunk],
        min_visible_byte: usize,
        scroll_offset_y: Pixels,
    ) {
        self.task_checkboxes.clear();
        self.link_hitboxes.clear();
        self.footnote_hitboxes.clear();
        self.image_retry_hitboxes.clear();
        self.gutter_hitboxes.clear();

        let origin_x = self.geometry.origin_x;
        let origin_y = self.geometry.bounds.origin.y + self.geometry.pad_y - scroll_offset_y;

        for item in &self.items {
            let item_top = origin_y + item.y();
            match item {
                VisualItem::TextLine(line) => {
                    let marker_base_x = origin_x + line.decor.indent_px;
                    if let Some((ref cb_range, checked, _)) = line.decor.task_checkbox {
                        let cb_bounds = Bounds::new(
                            point(
                                marker_base_x + px(2.0),
                                item_top + line.text_y_offset + (line.line_height - px(14.0)) * 0.5,
                            ),
                            size(px(14.0), px(14.0)),
                        );
                        self.task_checkboxes.push(TaskCheckboxHitbox {
                            cb_range: cb_range.clone(),
                            checked,
                            bounds: cb_bounds,
                        });
                    }

                    let line_x = origin_x + line.x_offset;
                    let text_top = item_top + line.text_y_offset;

                    for overlay in &line.inline_overlays {
                        if let InlineOverlayKind::FootnoteRef { ref label, .. } = overlay.kind {
                            for rect in wrapped_sub_rects(
                                &line.wrapped,
                                &overlay.disp_range,
                                line_x,
                                text_top,
                                line.line_height,
                            ) {
                                self.footnote_hitboxes.push(FootnoteHitbox {
                                    label: label.clone(),
                                    bounds: rect,
                                });
                            }
                        }
                    }

                    for ls in &line.link_spans {
                        for rect in wrapped_sub_rects(
                            &line.wrapped,
                            &ls.disp_range,
                            line_x,
                            text_top,
                            line.line_height,
                        ) {
                            self.link_hitboxes.push(LinkHitbox {
                                full_range: ls.full_range.clone(),
                                url: ls.url.clone(),
                                bounds: rect,
                            });
                        }
                    }
                }
                VisualItem::WidgetBlock(widget) => {
                    if let WidgetBlockKind::ImageBlock(ref img_w) = widget.kind
                        && matches!(img_w.upload_status, Some(ImageUploadStatus::Failed { .. }))
                    {
                        let btn_bounds = if img_w.local_image.is_some() {
                            let bar_bounds = Bounds::new(
                                point(
                                    origin_x,
                                    item_top + px(6.0) + img_w.display_size.height + px(4.0),
                                ),
                                size(img_w.display_size.width.max(px(220.0)), px(26.0)),
                            );
                            Bounds::new(
                                point(
                                    bar_bounds.origin.x + bar_bounds.size.width - px(56.0),
                                    bar_bounds.origin.y + px(2.0),
                                ),
                                size(px(50.0), px(22.0)),
                            )
                        } else {
                            let card_bounds = Bounds::new(
                                point(origin_x, item_top + px(6.0)),
                                img_w.display_size,
                            );
                            Bounds::new(
                                point(
                                    card_bounds.origin.x + card_bounds.size.width - px(68.0),
                                    card_bounds.origin.y + px(17.0),
                                ),
                                size(px(56.0), px(28.0)),
                            )
                        };
                        self.image_retry_hitboxes.push(ImageRetryHitbox {
                            token: img_w.src.clone(),
                            bounds: btn_bounds,
                        });
                    }
                }
            }
        }

        if !gutter_hunks.is_empty() {
            let gutter_x = (origin_x - px(14.0)).max(self.geometry.bounds.origin.x + px(3.0));
            for (idx, hunk) in gutter_hunks.iter().enumerate() {
                match hunk.kind {
                    GutterHunkKind::Added | GutterHunkKind::Modified => {
                        let Some((start_y, _)) = self.line_y_bounds_for_1based(
                            model,
                            hunk.new_lines.start,
                            min_visible_byte,
                        ) else {
                            continue;
                        };
                        let end_line =
                            hunk.new_lines.end.saturating_sub(1).max(hunk.new_lines.start);
                        let end_y = self
                            .line_y_bounds_for_1based(model, end_line, min_visible_byte)
                            .map(|(_, b)| b)
                            .unwrap_or(start_y + self.geometry.line_height);
                        let top = origin_y + start_y + px(2.0);
                        let height = (end_y - start_y - px(4.0)).max(px(12.0));
                        self.gutter_hitboxes.push(GutterHitbox {
                            hunk_index: idx,
                            bounds: Bounds::new(
                                point(gutter_x - px(4.0), top),
                                size(px(12.0), height),
                            ),
                        });
                    }
                    GutterHunkKind::Deleted => {
                        let Some((anchor_y, _)) = self.line_y_bounds_for_1based(
                            model,
                            hunk.new_lines.start,
                            min_visible_byte,
                        ) else {
                            continue;
                        };
                        let cy = origin_y + anchor_y;
                        self.gutter_hitboxes.push(GutterHitbox {
                            hunk_index: idx,
                            bounds: Bounds::new(
                                point(gutter_x - px(4.0), cy - px(7.0)),
                                size(px(14.0), px(14.0)),
                            ),
                        });
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_widget_block(
        &mut self,
        spec: &InactiveWidgetSpan,
        doc: &str,
        parsed: &ParsedDocument,
        analysis: &ActiveAnalysis,
        paragraph_focus: bool,
        caret: usize,
        style: &EditorStyle,
        wrap_width: Pixels,
        base_line_height: Pixels,
        dpr: f32,
        upload_statuses: &HashMap<String, ImageUploadStatus>,
        image_preview_paths: &HashMap<String, PathBuf>,
        article_dir: Option<&Path>,
        math_cache: &mut MathRenderCache,
        base_font: &Font,
        y: Pixels,
        window: &mut Window,
        cx: &App,
    ) -> Option<VisualWidgetBlock> {
        let focus_dim = |range: &Range<usize>| -> bool {
            paragraph_focus
                && !(caret >= range.start && caret <= range.end)
                && !analysis
                    .focus_ranges
                    .iter()
                    .any(|r| r.start <= range.end && r.end >= range.start)
        };

        match spec {
            InactiveWidgetSpan::ThematicBreak { block_idx, .. } => {
                let Block::ThematicBreak { range } = &parsed.blocks[*block_idx] else {
                    return None;
                };
                Some(VisualWidgetBlock {
                    y,
                    height: px(22.0),
                    dimmed: focus_dim(range),
                    kind: WidgetBlockKind::ThematicBreak {
                        raw_range: range.clone(),
                    },
                })
            }
            InactiveWidgetSpan::MathBlock { block_idx, .. } => {
                let Block::MathBlock {
                    range,
                    content_range,
                } = &parsed.blocks[*block_idx]
                else {
                    return None;
                };
                let dimmed = focus_dim(range);
                let latex = doc
                    .get(content_range.clone())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let color = apply_dim(style.text, dimmed);
                let rendered = math_cache.get_or_render(
                    &latex,
                    true,
                    style.font_size_px,
                    dpr,
                    color,
                );
                let height = if let Some(ref m) = rendered {
                    px(m.height + 16.0).max(px(36.0))
                } else {
                    base_line_height + px(14.0)
                };
                Some(VisualWidgetBlock {
                    y,
                    height,
                    dimmed,
                    kind: WidgetBlockKind::MathBlock {
                        raw_range: range.clone(),
                        content_range: content_range.clone(),
                        latex,
                        rendered,
                    },
                })
            }
            InactiveWidgetSpan::Table { block_idx, .. } => {
                let Block::Table {
                    range,
                    alignments,
                    rows,
                } = &parsed.blocks[*block_idx]
                else {
                    return None;
                };
                let dimmed = focus_dim(range);
                let col_count = alignments
                    .len()
                    .max(rows.iter().map(|r| r.cells.len()).max().unwrap_or(1))
                    .max(1);
                let cell_font_size = px((style.font_size_px * 0.92).max(12.0));
                let cell_line_height = px((cell_font_size.as_f32() * 1.55).max(18.0));
                let cell_pad_x = px(10.0);
                let cell_pad_y = px(6.0);

                let mut natural_widths = vec![px(48.0); col_count];
                for row in rows {
                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        if c_idx >= col_count {
                            break;
                        }
                        let mut f = base_font.clone();
                        if row.is_header {
                            f = f.bold();
                        }
                        let txt = SharedString::from(cell.text.clone());
                        if !txt.is_empty() {
                            let runs = [TextRun {
                                len: txt.len(),
                                font: f,
                                color: apply_dim(style.text, dimmed),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }];
                            let shaped = window.text_system().shape_line(
                                txt,
                                cell_font_size,
                                &runs,
                                None,
                            );
                            let w = shaped.width() + cell_pad_x * 2.0;
                            if w > natural_widths[c_idx] {
                                natural_widths[c_idx] = w;
                            }
                        }
                    }
                }

                let total_natural: Pixels = natural_widths.iter().copied().sum();
                let mut col_widths = natural_widths;
                if total_natural > wrap_width && total_natural > px(0.0) {
                    let scale = wrap_width / total_natural;
                    for cw in &mut col_widths {
                        *cw = (*cw * scale).max(px(40.0));
                    }
                } else if total_natural < wrap_width && col_count > 0 {
                    let min_table_w = (wrap_width * 0.6).max(total_natural).min(wrap_width);
                    if min_table_w > total_natural {
                        let extra = (min_table_w - total_natural) / (col_count as f32);
                        for cw in &mut col_widths {
                            *cw += extra;
                        }
                    }
                }
                let total_width: Pixels = col_widths.iter().copied().sum();

                let mut rendered_rows = Vec::with_capacity(rows.len());
                let mut row_heights = Vec::with_capacity(rows.len());
                let mut total_h = px(0.0);

                for row in rows {
                    let mut cells = Vec::with_capacity(col_count);
                    let mut max_h = cell_line_height;
                    for (c_idx, &cw) in col_widths.iter().enumerate() {
                        let content_w = (cw - cell_pad_x * 2.0).max(px(16.0));
                        let align = match alignments.get(c_idx).copied().unwrap_or(TableAlignment::None)
                        {
                            TableAlignment::Center => TextAlign::Center,
                            TableAlignment::Right => TextAlign::Right,
                            TableAlignment::None | TableAlignment::Left => TextAlign::Left,
                        };
                        let (cell_range, cell_text) = row
                            .cells
                            .get(c_idx)
                            .map(|c| (c.range.clone(), c.text.clone()))
                            .unwrap_or_else(|| (range.start..range.start, String::new()));
                        let mut f = base_font.clone();
                        if row.is_header {
                            f = f.bold();
                        }
                        let txt = SharedString::from(cell_text);
                        let wrapped = if txt.is_empty() {
                            WrappedLine::default()
                        } else {
                            let runs = [TextRun {
                                len: txt.len(),
                                font: f,
                                color: apply_dim(style.text, dimmed),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }];
                            window
                                .text_system()
                                .shape_text(txt, cell_font_size, &runs, Some(content_w), None)
                                .ok()
                                .and_then(|mut v| (!v.is_empty()).then(|| v.swap_remove(0)))
                                .unwrap_or_default()
                        };
                        let ch = wrapped.size(cell_line_height).height.max(cell_line_height);
                        if ch > max_h {
                            max_h = ch;
                        }
                        cells.push(RenderedTableCell {
                            raw_range: cell_range,
                            wrapped,
                            align,
                            line_height: cell_line_height,
                        });
                    }
                    let rh = max_h + cell_pad_y * 2.0;
                    row_heights.push(rh);
                    total_h += rh;
                    rendered_rows.push(RenderedTableRow {
                        is_header: row.is_header,
                        cells,
                    });
                }

                Some(VisualWidgetBlock {
                    y,
                    height: (total_h + px(8.0)).max(px(32.0)),
                    dimmed,
                    kind: WidgetBlockKind::Table(RenderedTable {
                        raw_range: range.clone(),
                        col_widths,
                        row_heights,
                        rows: rendered_rows,
                        total_width,
                    }),
                })
            }
            InactiveWidgetSpan::StandaloneImage { inline_idx, .. } => {
                let Inline::Image {
                    full_range,
                    alt,
                    src,
                    ..
                } = &parsed.inlines[*inline_idx]
                else {
                    return None;
                };
                let dimmed = focus_dim(full_range);
                let upload_status = upload_statuses.get(src).cloned();
                let preview_path = image_preview_paths.get(src).cloned();
                let is_remote = src.starts_with("http://") || src.starts_with("https://");
                let resolved_path = if let Some(ref p) = preview_path {
                    Some(p.clone())
                } else if !is_remote && !src.starts_with("data:") && !src.starts_with("naoi-upload://")
                {
                    Some(resolve_relative_path(article_dir, src))
                } else {
                    None
                };

                let local_image = resolved_path.as_ref().and_then(|p| {
                    if let Some(cached) = self.local_image_cache.get(p) {
                        return cached.clone();
                    }
                    let decoded = load_local_image_sync(p, self.image_loader.as_ref(), cx);
                    self.local_image_cache.insert(p.clone(), decoded.clone());
                    decoded
                });

                let max_img_w = wrap_width;
                let max_img_h = px(420.0);

                let display_size = if let Some(ref img) = local_image {
                    fit_image_size(img.size(0), max_img_w, max_img_h)
                } else if is_remote && let Some(&sz) = self.remote_image_sizes.get(src) {
                    sz
                } else if upload_status.is_some() {
                    size(wrap_width.min(px(400.0)), px(64.0))
                } else {
                    size(wrap_width.min(px(360.0)), px(52.0))
                };

                let extra_upload_bar = if local_image.is_some() && upload_status.is_some() {
                    px(32.0)
                } else {
                    px(0.0)
                };

                Some(VisualWidgetBlock {
                    y,
                    height: display_size.height + extra_upload_bar + px(12.0),
                    dimmed,
                    kind: WidgetBlockKind::ImageBlock(RenderedImageWidget {
                        raw_range: full_range.clone(),
                        alt: alt.clone(),
                        src: src.clone(),
                        is_remote,
                        upload_status,
                        local_image,
                        display_size,
                    }),
                })
            }
        }
    }

    pub(crate) fn position_for_byte(
        &self,
        model: &EditorModel,
        byte_idx: usize,
    ) -> Point<Pixels> {
        if self.items.is_empty() {
            return point(px(0.0), px(0.0));
        }
        let clipped = model.clip_byte(byte_idx);
        let line_idx = model
            .rope()
            .byte_to_line(clipped)
            .min(self.line_to_item.len().saturating_sub(1));

        if let Some(Some(item_idx)) = self.line_to_item.get(line_idx) {
            return self.position_inside_item(*item_idx, clipped);
        }

        // Line was skipped (e.g. hidden Front Matter): find nearest visible item after, or before.
        if let Some(item_idx) = self.line_to_item.iter().skip(line_idx).flatten().next() {
            return point(px(0.0), self.items[*item_idx].y());
        }
        if let Some(item_idx) = self.line_to_item[..line_idx].iter().rev().flatten().next() {
            let item = &self.items[*item_idx];
            return point(px(0.0), item.y() + item.height());
        }
        point(px(0.0), px(0.0))
    }

    fn position_inside_item(&self, item_idx: usize, clipped_byte: usize) -> Point<Pixels> {
        match &self.items[item_idx] {
            VisualItem::TextLine(line) => {
                let disp = raw_to_disp(
                    &line.segments,
                    line.raw_start,
                    line.display_text.len(),
                    clipped_byte,
                )
                .min(line.wrapped.len());
                let pos = line
                    .wrapped
                    .position_for_index(disp, line.line_height)
                    .unwrap_or_default();
                point(line.x_offset + pos.x, line.y + line.text_y_offset + pos.y)
            }
            VisualItem::WidgetBlock(widget) => point(px(0.0), widget.y),
        }
    }

    pub(crate) fn line_height_at_byte(&self, model: &EditorModel, byte_idx: usize) -> Pixels {
        let clipped = model.clip_byte(byte_idx);
        let line_idx = model
            .rope()
            .byte_to_line(clipped)
            .min(self.line_to_item.len().saturating_sub(1));
        if let Some(Some(item_idx)) = self.line_to_item.get(line_idx)
            && let VisualItem::TextLine(line) = &self.items[*item_idx]
        {
            return line.line_height;
        }
        self.geometry.line_height
    }

    pub(crate) fn byte_for_local_point(
        &self,
        model: &EditorModel,
        local_point: Point<Pixels>,
        min_byte: usize,
    ) -> usize {
        if self.items.is_empty() {
            return model.clip_byte(min_byte);
        }
        let target = if local_point.y < px(0.0) {
            &self.items[0]
        } else {
            self.items
                .iter()
                .find(|item| local_point.y < item.y() + item.height())
                .unwrap_or_else(|| &self.items[self.items.len() - 1])
        };

        let raw = match target {
            VisualItem::TextLine(line) => {
                let x = (local_point.x - line.x_offset).max(px(0.0));
                let y_in_text = (local_point.y - (line.y + line.text_y_offset)).clamp(
                    px(0.0),
                    (line.wrapped_height - px(0.01)).max(px(0.0)),
                );
                let disp = match line
                    .wrapped
                    .closest_index_for_position(point(x, y_in_text), line.line_height)
                {
                    Ok(ix) | Err(ix) => ix,
                };
                disp_to_raw(&line.segments, line.raw_start, line.raw_end, disp)
            }
            VisualItem::WidgetBlock(widget) => widget.click_target_byte(local_point),
        };
        model.clip_byte(raw.max(min_byte))
    }

    pub(crate) fn bounds_for_byte_range(
        &self,
        model: &EditorModel,
        byte_range: Range<usize>,
        scroll_offset_y: Pixels,
    ) -> Option<Bounds<Pixels>> {
        if self.items.is_empty() {
            return None;
        }
        let start_byte = model.clip_byte(byte_range.start);
        let end_byte = model.clip_byte(byte_range.end.max(start_byte));
        let line_idx = model
            .rope()
            .byte_to_line(start_byte)
            .min(self.line_to_item.len().saturating_sub(1));

        let item_idx = match self.line_to_item.get(line_idx) {
            Some(Some(idx)) => *idx,
            _ => return None,
        };

        let origin_y = self.geometry.bounds.origin.y + self.geometry.pad_y - scroll_offset_y;

        match &self.items[item_idx] {
            VisualItem::TextLine(line) => {
                let local_start = raw_to_disp(
                    &line.segments,
                    line.raw_start,
                    line.display_text.len(),
                    start_byte,
                )
                .min(line.wrapped.len());
                let start_pos = line
                    .wrapped
                    .position_for_index(local_start, line.line_height)
                    .unwrap_or_default();

                let width = if start_byte == end_byte {
                    px(2.0)
                } else if end_byte <= line.raw_end {
                    let local_end = raw_to_disp(
                        &line.segments,
                        line.raw_start,
                        line.display_text.len(),
                        end_byte,
                    )
                    .min(line.wrapped.len());
                    let end_pos = line
                        .wrapped
                        .position_for_index(local_end, line.line_height)
                        .unwrap_or(start_pos);
                    if (end_pos.y - start_pos.y).abs() < px(0.5) {
                        (end_pos.x - start_pos.x).max(px(1.0))
                    } else {
                        (self.geometry.wrap_width - line.x_offset - start_pos.x).max(px(1.0))
                    }
                } else {
                    (line.wrapped.width() - start_pos.x).max(px(1.0))
                };

                let origin = point(
                    self.geometry.origin_x + line.x_offset + start_pos.x,
                    origin_y + line.y + line.text_y_offset + start_pos.y,
                );
                Some(Bounds::new(origin, size(width, line.line_height)))
            }
            VisualItem::WidgetBlock(widget) => Some(Bounds::new(
                point(self.geometry.origin_x, origin_y + widget.y),
                size(px(2.0), self.geometry.line_height),
            )),
        }
    }

    pub(crate) fn line_y_bounds_for_1based(
        &self,
        model: &EditorModel,
        one_based_line: usize,
        min_visible_byte: usize,
    ) -> Option<(Pixels, Pixels)> {
        if self.items.is_empty() {
            return None;
        }
        let line_idx = one_based_line.saturating_sub(1);
        let rope = model.rope();
        if line_idx < rope.len_lines() {
            if rope.line_to_byte(line_idx) < min_visible_byte {
                return None;
            }
            if let Some(Some(item_idx)) = self.line_to_item.get(line_idx) {
                let item = &self.items[*item_idx];
                return Some((item.y(), item.y() + item.height()));
            }
        }
        let last = self.items.last()?;
        Some((last.y() + last.height(), last.y() + last.height()))
    }

    pub(crate) fn paint(
        &mut self,
        model: &EditorModel,
        params: PaintParams<'_>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let PaintParams {
            style,
            placeholder,
            focused,
            scroll_offset_y,
            hide_front_matter,
            source_mode,
            body_start,
            gutter_hunks,
            active_gutter_hunk,
        } = params;

        let origin_x = self.geometry.origin_x;
        let origin_y = self.geometry.bounds.origin.y + self.geometry.pad_y - scroll_offset_y;
        let view_top = self.geometry.bounds.origin.y - self.geometry.line_height * 2.0;
        let view_bottom = self.geometry.bounds.bottom() + self.geometry.line_height * 2.0;
        let min_visible_byte = if !source_mode && hide_front_matter {
            body_start
        } else {
            0
        };

        let show_placeholder = (model.len_bytes() == 0
            || (min_visible_byte > 0 && min_visible_byte >= model.len_bytes()))
            && !placeholder.is_empty();

        if show_placeholder {
            let font = editor_font(&style.font_family);
            let runs = [TextRun {
                len: placeholder.len(),
                font,
                color: style.text_muted,
                background_color: None,
                underline: None,
                strikethrough: None,
            }];
            if let Ok(lines) = window.text_system().shape_text(
                placeholder.clone(),
                self.geometry.font_size,
                &runs,
                Some(self.geometry.wrap_width),
                None,
            ) {
                let mut py = origin_y;
                for line in lines {
                    let h = line.size(self.geometry.line_height).height;
                    let _ = line.paint(
                        point(origin_x, py),
                        self.geometry.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                    py += h;
                }
            }
        }

        let sel = model.selected_range();
        if !sel.is_empty() {
            self.paint_selection(&sel, style.selection, origin_x, origin_y, window);
        }

        let mut remote_size_updates: Vec<(String, Size<Pixels>)> = Vec::new();

        for item in &self.items {
            let item_top = origin_y + item.y();
            let item_bottom = item_top + item.height();
            if item_bottom < view_top {
                continue;
            }
            if item_top > view_bottom {
                break;
            }

            match item {
                VisualItem::TextLine(line) => {
                    self.paint_text_line(
                        line,
                        origin_x,
                        item_top,
                        style,
                        window,
                        cx,
                    );
                }
                VisualItem::WidgetBlock(widget) => {
                    self.paint_widget_block(
                        widget,
                        origin_x,
                        item_top,
                        style,
                        &mut remote_size_updates,
                        window,
                        cx,
                    );
                }
            }
        }

        // Paint gutter diff markers in the left gutter.
        self.paint_gutter_markers(
            model,
            gutter_hunks,
            active_gutter_hunk,
            min_visible_byte,
            origin_x,
            origin_y,
            style,
            window,
        );

        if focused && sel.is_empty() {
            let head = model.head();
            let caret_local = self.position_for_byte(model, head);
            let caret_h = self.line_height_at_byte(model, head);
            let caret_bounds = Bounds::new(
                point(origin_x + caret_local.x, origin_y + caret_local.y),
                size(px(2.0), caret_h),
            );
            window.paint_quad(fill(caret_bounds, style.accent));
        }

        if !remote_size_updates.is_empty() {
            for (src, fit) in remote_size_updates {
                self.remote_image_sizes.insert(src, fit);
            }
            self.dirty = true;
            window.refresh();
        }
    }

    fn paint_text_line(
        &self,
        line: &VisualTextLine,
        origin_x: Pixels,
        line_top: Pixels,
        style: &EditorStyle,
        window: &mut Window,
        cx: &mut App,
    ) {
        let wrap_w = self.geometry.wrap_width;
        let dim = line.decor.dimmed;

        // 1. BlockQuote / Alert container fill & left bar.
        if let Some((alert_opt, is_first, is_last)) = line.decor.blockquote {
            if let Some(kind) = alert_opt {
                let col = apply_dim(alert_color(kind, style), dim);
                let bg = col.alpha(if dim { 0.04 } else { 0.08 });
                let box_bounds = Bounds::new(
                    point(origin_x, line_top),
                    size(wrap_w, line.height),
                );
                window.paint_quad(fill(box_bounds, bg));
                let bar_bounds = Bounds::new(
                    point(origin_x, line_top),
                    size(px(3.0), line.height),
                );
                window.paint_quad(fill(bar_bounds, col));

                if let Some(header_kind) = line.decor.alert_header.or(line.decor.alert_header_inline)
                {
                    let h_col = apply_dim(alert_color(header_kind, style), dim);
                    let icon_bounds = Bounds::new(
                        point(origin_x + px(14.0), line_top + (line.line_height - px(14.0)) * 0.5),
                        size(px(14.0), px(14.0)),
                    );
                    paint_alert_icon(header_kind, icon_bounds, h_col, window);

                    let label = SharedString::new_static(alert_label(header_kind));
                    let f = editor_font(&style.font_family).bold();
                    let runs = [TextRun {
                        len: label.len(),
                        font: f,
                        color: h_col,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }];
                    let shaped = window.text_system().shape_line(
                        label,
                        px((style.font_size_px * 0.90).max(12.0)),
                        &runs,
                        None,
                    );
                    let _ = shaped.paint(
                        point(origin_x + px(34.0), line_top),
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            } else {
                let _ = (is_first, is_last);
                let bar_col = apply_dim(style.text_muted.alpha(0.55), dim);
                let bar_bounds = Bounds::new(
                    point(origin_x, line_top),
                    size(px(3.0), line.height),
                );
                window.paint_quad(fill(bar_bounds, bar_col));
            }
        }

        // 2. Code block background + subtle 1px border + optional language label.
        if let Some((is_first, is_last, ref lang)) = line.decor.code_block {
            let bg = if dim {
                style.code_bg.alpha(style.code_bg.a * 0.6)
            } else {
                style.code_bg
            };
            let b_col = apply_dim(style.border, dim);
            let box_bounds = Bounds::new(point(origin_x, line_top), size(wrap_w, line.height));
            window.paint_quad(fill(box_bounds, bg));
            window.paint_quad(fill(
                Bounds::new(point(origin_x, line_top), size(px(1.0), line.height)),
                b_col,
            ));
            window.paint_quad(fill(
                Bounds::new(
                    point(origin_x + wrap_w - px(1.0), line_top),
                    size(px(1.0), line.height),
                ),
                b_col,
            ));
            if is_first {
                window.paint_quad(fill(
                    Bounds::new(point(origin_x, line_top), size(wrap_w, px(1.0))),
                    b_col,
                ));
                if let Some(l) = lang {
                    let lang_txt = SharedString::from(l.clone());
                    let runs = [TextRun {
                        len: lang_txt.len(),
                        font: editor_font(&style.font_family),
                        color: apply_dim(style.text_muted, dim),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }];
                    let shaped = window.text_system().shape_line(
                        lang_txt,
                        px(11.0),
                        &runs,
                        None,
                    );
                    let lx = origin_x + wrap_w - shaped.width() - px(10.0);
                    let _ = shaped.paint(
                        point(lx, line_top + px(4.0)),
                        px(16.0),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            if is_last {
                window.paint_quad(fill(
                    Bounds::new(
                        point(origin_x, line_top + line.height - px(1.0)),
                        size(wrap_w, px(1.0)),
                    ),
                    b_col,
                ));
            }
            if line.decor.empty_code_placeholder {
                return;
            }
        }

        // 3. List bullet or interactive task checkbox.
        let marker_base_x = origin_x + line.decor.indent_px;
        if line.decor.list_bullet {
            let dot_col = apply_dim(style.text_muted, dim);
            let dot_bounds = Bounds::new(
                point(
                    marker_base_x + px(6.0),
                    line_top + line.text_y_offset + (line.line_height - px(5.0)) * 0.5,
                ),
                size(px(5.0), px(5.0)),
            );
            window.paint_quad(quad(
                dot_bounds,
                Corners::all(px(2.5)),
                dot_col,
                Edges::default(),
                gpui_kit::transparent_black(),
                BorderStyle::Solid,
            ));
        }
        if let Some((_, checked, _)) = line.decor.task_checkbox {
            let cb_bounds = Bounds::new(
                point(
                    marker_base_x + px(2.0),
                    line_top + line.text_y_offset + (line.line_height - px(14.0)) * 0.5,
                ),
                size(px(14.0), px(14.0)),
            );
            if checked {
                let fill_col = apply_dim(style.accent, dim);
                window.paint_quad(quad(
                    cb_bounds,
                    Corners::all(px(3.0)),
                    fill_col,
                    Edges::default(),
                    gpui_kit::transparent_black(),
                    BorderStyle::Solid,
                ));
                let mut pb = PathBuilder::stroke(px(1.6));
                pb.move_to(point(cb_bounds.origin.x + px(3.0), cb_bounds.origin.y + px(7.2)));
                pb.line_to(point(cb_bounds.origin.x + px(5.8), cb_bounds.origin.y + px(10.2)));
                pb.line_to(point(cb_bounds.origin.x + px(11.0), cb_bounds.origin.y + px(4.0)));
                if let Ok(path) = pb.build() {
                    window.paint_path(path, style.bg);
                }
            } else {
                let border_col = apply_dim(style.text_muted, dim);
                window.paint_quad(quad(
                    cb_bounds,
                    Corners::all(px(3.0)),
                    gpui_kit::transparent_black(),
                    Edges::all(px(1.5)),
                    border_col,
                    BorderStyle::Solid,
                ));
            }
        }

        let line_x = origin_x + line.x_offset;
        let text_top = line_top + line.text_y_offset;

        // 4. Inline background pills (inline code, find matches).
        for (disp_range, bg_col, radius, border_col_opt) in &line.inline_backgrounds {
            for rect in wrapped_sub_rects(&line.wrapped, disp_range, line_x, text_top, line.line_height)
            {
                let mut q = quad(
                    rect,
                    Corners::all(px(*radius)),
                    *bg_col,
                    Edges::default(),
                    gpui_kit::transparent_black(),
                    BorderStyle::Solid,
                );
                if let Some(bc) = border_col_opt {
                    q.border_widths = Edges::all(px(1.0));
                    q.border_color = *bc;
                }
                window.paint_quad(q);
            }
        }

        // 5. Paint wrapped text line itself.
        if !line.display_text.is_empty() {
            let _ = line.wrapped.paint(
                point(line_x, text_top),
                line.line_height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }

        // 6. Paint inline overlays (superscript, subscript, footnote refs, inline math, image badges).
        for overlay in &line.inline_overlays {
            let rects = wrapped_sub_rects(
                &line.wrapped,
                &overlay.disp_range,
                line_x,
                text_top,
                line.line_height,
            );
            let Some(rect) = rects.first().copied() else {
                continue;
            };
            match &overlay.kind {
                InlineOverlayKind::ShapedSuper(sl) => {
                    let _ = sl.paint(
                        point(rect.origin.x, rect.origin.y - line.line_height * 0.16),
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                InlineOverlayKind::ShapedSub(sl) => {
                    let _ = sl.paint(
                        point(rect.origin.x, rect.origin.y + line.line_height * 0.18),
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                InlineOverlayKind::FootnoteRef { line: sl, .. } => {
                    let _ = sl.paint(
                        point(rect.origin.x, rect.origin.y - line.line_height * 0.16),
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
                InlineOverlayKind::InlineMath(math) => {
                    let img_x = rect.origin.x
                        + ((rect.size.width - px(math.width)).max(px(0.0))) * 0.5;
                    let img_y =
                        rect.origin.y + ((rect.size.height - px(math.height)) * 0.5);
                    let img_bounds = Bounds::new(
                        point(img_x, img_y),
                        size(px(math.width), px(math.height)),
                    );
                    let _ = window.paint_image(
                        img_bounds,
                        img_bounds,
                        Corners::default(),
                        math.image.clone(),
                        0,
                        false,
                    );
                }
                InlineOverlayKind::InlineImageBadge(sl) => {
                    window.paint_quad(quad(
                        rect,
                        Corners::all(px(3.0)),
                        style.code_bg,
                        Edges::all(px(1.0)),
                        style.border,
                        BorderStyle::Solid,
                    ));
                    let _ = sl.paint(
                        rect.origin,
                        line.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_widget_block(
        &self,
        widget: &VisualWidgetBlock,
        origin_x: Pixels,
        top_y: Pixels,
        style: &EditorStyle,
        remote_size_updates: &mut Vec<(String, Size<Pixels>)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let wrap_w = self.geometry.wrap_width;
        let dim = widget.dimmed;

        match &widget.kind {
            WidgetBlockKind::ThematicBreak { .. } => {
                let col = apply_dim(style.border, dim);
                let line_bounds = Bounds::new(
                    point(origin_x, top_y + px(10.0)),
                    size(wrap_w, px(1.0)),
                );
                window.paint_quad(fill(line_bounds, col));
            }
            WidgetBlockKind::MathBlock {
                latex, rendered, ..
            } => {
                if let Some(math) = rendered {
                    let img_x = origin_x + ((wrap_w - px(math.width)).max(px(0.0))) * 0.5;
                    let img_y = top_y + (widget.height - px(math.height)) * 0.5;
                    let img_bounds = Bounds::new(
                        point(img_x, img_y),
                        size(px(math.width), px(math.height)),
                    );
                    let _ = window.paint_image(
                        img_bounds,
                        img_bounds,
                        Corners::default(),
                        math.image.clone(),
                        0,
                        false,
                    );
                } else {
                    let box_bounds =
                        Bounds::new(point(origin_x, top_y + px(4.0)), size(wrap_w, widget.height - px(8.0)));
                    window.paint_quad(quad(
                        box_bounds,
                        Corners::all(px(4.0)),
                        style.code_bg,
                        Edges::all(px(1.0)),
                        apply_dim(style.border, dim),
                        BorderStyle::Solid,
                    ));
                    let txt = SharedString::from(format!("$$ {} $$", latex.trim()));
                    let runs = [TextRun {
                        len: txt.len(),
                        font: editor_font(&style.font_family),
                        color: apply_dim(style.text_muted, dim),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }];
                    let shaped = window.text_system().shape_line(
                        txt,
                        px((style.font_size_px * 0.9).max(12.0)),
                        &runs,
                        None,
                    );
                    let _ = shaped.paint(
                        point(origin_x + px(12.0), top_y + px(6.0)),
                        self.geometry.line_height,
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
            WidgetBlockKind::Table(table) => {
                let border_col = apply_dim(style.border, dim);
                let cell_pad_x = px(10.0);
                let cell_pad_y = px(6.0);
                let mut cur_y = top_y + px(4.0);
                let total_h: Pixels = table.row_heights.iter().copied().sum();
                let outer = Bounds::new(point(origin_x, cur_y), size(table.total_width, total_h));
                window.paint_quad(outline(outer, border_col, BorderStyle::Solid));

                for (r_idx, row) in table.rows.iter().enumerate() {
                    let rh = table.row_heights[r_idx];
                    if row.is_header {
                        window.paint_quad(fill(
                            Bounds::new(point(origin_x, cur_y), size(table.total_width, rh)),
                            if dim {
                                style.code_bg.alpha(style.code_bg.a * 0.6)
                            } else {
                                style.code_bg
                            },
                        ));
                    }
                    if r_idx > 0 {
                        window.paint_quad(fill(
                            Bounds::new(point(origin_x, cur_y), size(table.total_width, px(1.0))),
                            border_col,
                        ));
                    }
                    let mut cur_x = origin_x;
                    for (c_idx, cell) in row.cells.iter().enumerate() {
                        let cw = table.col_widths[c_idx];
                        if c_idx > 0 {
                            window.paint_quad(fill(
                                Bounds::new(point(cur_x, cur_y), size(px(1.0), rh)),
                                border_col,
                            ));
                        }
                        if !cell.wrapped.text.is_empty() {
                            let content_w = (cw - cell_pad_x * 2.0).max(px(16.0));
                            let _ = cell.wrapped.paint(
                                point(cur_x + cell_pad_x, cur_y + cell_pad_y),
                                cell.line_height,
                                cell.align,
                                Some(Bounds::new(
                                    point(cur_x + cell_pad_x, cur_y + cell_pad_y),
                                    size(content_w, rh - cell_pad_y * 2.0),
                                )),
                                window,
                                cx,
                            );
                        }
                        cur_x += cw;
                    }
                    cur_y += rh;
                }
            }
            WidgetBlockKind::ImageBlock(img_w) => {
                let resolved_img = img_w.local_image.clone().or_else(|| {
                    if img_w.is_remote {
                        let res = Resource::Uri(SharedUri::from(img_w.src.clone()));
                        if let Some(Ok(loaded)) = window.use_asset::<ImgResourceLoader>(&res, cx) {
                            let fit = fit_image_size(loaded.size(0), wrap_w, px(420.0));
                            if self
                                .remote_image_sizes
                                .get(&img_w.src)
                                .is_none_or(|prev| (*prev - fit).width.abs() > px(1.0) || (*prev - fit).height.abs() > px(1.0))
                            {
                                remote_size_updates.push((img_w.src.clone(), fit));
                            }
                            return Some(loaded);
                        }
                    }
                    None
                });

                if let Some(render_img) = resolved_img {
                    let img_bounds = Bounds::new(
                        point(origin_x, top_y + px(6.0)),
                        img_w.display_size,
                    );
                    let _ = window.paint_image(
                        img_bounds,
                        img_bounds,
                        Corners::all(px(4.0)),
                        render_img,
                        0,
                        false,
                    );
                    if let Some(ref status) = img_w.upload_status {
                        let bar_bounds = Bounds::new(
                            point(origin_x, top_y + px(6.0) + img_w.display_size.height + px(4.0)),
                            size(img_w.display_size.width.max(px(220.0)), px(26.0)),
                        );
                        self.paint_upload_status_bar(
                            bar_bounds,
                            &img_w.src,
                            status,
                            style,
                            dim,
                            window,
                            cx,
                        );
                    }
                } else if let Some(ref status) = img_w.upload_status {
                    let card_bounds = Bounds::new(
                        point(origin_x, top_y + px(6.0)),
                        img_w.display_size,
                    );
                    self.paint_upload_status_card(
                        card_bounds,
                        &img_w.src,
                        status,
                        style,
                        dim,
                        window,
                        cx,
                    );
                } else {
                    let card_bounds = Bounds::new(
                        point(origin_x, top_y + px(6.0)),
                        img_w.display_size,
                    );
                    window.paint_quad(quad(
                        card_bounds,
                        Corners::all(px(4.0)),
                        style.code_bg,
                        Edges::all(px(1.0)),
                        apply_dim(style.border, dim),
                        BorderStyle::Solid,
                    ));
                    let label_text = if img_w.alt.trim().is_empty() {
                        format!("图片: {}", img_w.src)
                    } else {
                        format!("图片: {}", img_w.alt)
                    };
                    let txt = SharedString::from(label_text);
                    let runs = [TextRun {
                        len: txt.len(),
                        font: editor_font(&style.font_family),
                        color: apply_dim(style.text_muted, dim),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }];
                    let shaped = window.text_system().shape_line(txt, px(13.0), &runs, None);
                    let _ = shaped.paint(
                        point(card_bounds.origin.x + px(12.0), card_bounds.origin.y + px(14.0)),
                        px(24.0),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_upload_status_card(
        &self,
        bounds: Bounds<Pixels>,
        token: &str,
        status: &ImageUploadStatus,
        style: &EditorStyle,
        dim: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let border_col = match status {
            ImageUploadStatus::Uploading { .. } => apply_dim(style.border, dim),
            ImageUploadStatus::Failed { .. } => apply_dim(style.alert_caution, dim),
        };
        window.paint_quad(quad(
            bounds,
            Corners::all(px(4.0)),
            style.code_bg,
            Edges::all(px(1.0)),
            border_col,
            BorderStyle::Solid,
        ));
        match status {
            ImageUploadStatus::Uploading { percent } => {
                let label = SharedString::from(format!("上传中 {percent}%"));
                let runs = [TextRun {
                    len: label.len(),
                    font: editor_font(&style.font_family),
                    color: apply_dim(style.text, dim),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = window.text_system().shape_line(label, px(13.0), &runs, None);
                let _ = shaped.paint(
                    point(bounds.origin.x + px(12.0), bounds.origin.y + px(10.0)),
                    px(20.0),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                let bar_w = (bounds.size.width - px(24.0)).max(px(40.0));
                let track = Bounds::new(
                    point(bounds.origin.x + px(12.0), bounds.origin.y + px(40.0)),
                    size(bar_w, px(6.0)),
                );
                window.paint_quad(quad(
                    track,
                    Corners::all(px(3.0)),
                    apply_dim(style.border, dim),
                    Edges::default(),
                    gpui_kit::transparent_black(),
                    BorderStyle::Solid,
                ));
                let ratio = ((*percent).min(100) as f32) / 100.0;
                if ratio > 0.0 {
                    let fill_rect = Bounds::new(track.origin, size(bar_w * ratio, px(6.0)));
                    window.paint_quad(quad(
                        fill_rect,
                        Corners::all(px(3.0)),
                        apply_dim(style.accent, dim),
                        Edges::default(),
                        gpui_kit::transparent_black(),
                        BorderStyle::Solid,
                    ));
                }
            }
            ImageUploadStatus::Failed { error } => {
                let text = if error.is_empty() {
                    "上传失败".to_string()
                } else {
                    format!("上传失败  {error}")
                };
                let label = SharedString::from(text);
                let runs = [TextRun {
                    len: label.len(),
                    font: editor_font(&style.font_family),
                    color: apply_dim(style.alert_caution, dim),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = window.text_system().shape_line(label, px(13.0), &runs, None);
                let _ = shaped.paint(
                    point(bounds.origin.x + px(12.0), bounds.origin.y + px(20.0)),
                    px(22.0),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                let btn_bounds = Bounds::new(
                    point(bounds.origin.x + bounds.size.width - px(68.0), bounds.origin.y + px(17.0)),
                    size(px(56.0), px(28.0)),
                );
                self.paint_retry_button(btn_bounds, token, style, dim, window, cx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_upload_status_bar(
        &self,
        bounds: Bounds<Pixels>,
        token: &str,
        status: &ImageUploadStatus,
        style: &EditorStyle,
        dim: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(quad(
            bounds,
            Corners::all(px(3.0)),
            style.code_bg,
            Edges::all(px(1.0)),
            apply_dim(style.border, dim),
            BorderStyle::Solid,
        ));
        match status {
            ImageUploadStatus::Uploading { percent } => {
                let label = SharedString::from(format!("上传中 {percent}%"));
                let runs = [TextRun {
                    len: label.len(),
                    font: editor_font(&style.font_family),
                    color: apply_dim(style.text_muted, dim),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = window.text_system().shape_line(label, px(12.0), &runs, None);
                let _ = shaped.paint(
                    point(bounds.origin.x + px(8.0), bounds.origin.y + px(4.0)),
                    px(18.0),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            ImageUploadStatus::Failed { .. } => {
                let label = SharedString::new_static("上传失败");
                let runs = [TextRun {
                    len: label.len(),
                    font: editor_font(&style.font_family),
                    color: apply_dim(style.alert_caution, dim),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = window.text_system().shape_line(label, px(12.0), &runs, None);
                let _ = shaped.paint(
                    point(bounds.origin.x + px(8.0), bounds.origin.y + px(4.0)),
                    px(18.0),
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
                let btn_bounds = Bounds::new(
                    point(bounds.origin.x + bounds.size.width - px(56.0), bounds.origin.y + px(2.0)),
                    size(px(50.0), px(22.0)),
                );
                self.paint_retry_button(btn_bounds, token, style, dim, window, cx);
            }
        }
    }

    fn paint_retry_button(
        &self,
        bounds: Bounds<Pixels>,
        _token: &str,
        style: &EditorStyle,
        dim: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(quad(
            bounds,
            Corners::all(px(3.0)),
            style.bg,
            Edges::all(px(1.0)),
            apply_dim(style.accent, dim),
            BorderStyle::Solid,
        ));
        let retry_txt = SharedString::new_static("重试");
        let runs = [TextRun {
            len: retry_txt.len(),
            font: editor_font(&style.font_family),
            color: apply_dim(style.accent, dim),
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
        let shaped = window.text_system().shape_line(retry_txt, px(12.0), &runs, None);
        let tx = bounds.origin.x + (bounds.size.width - shaped.width()) * 0.5;
        let ty = bounds.origin.y + (bounds.size.height - px(16.0)) * 0.5;
        let _ = shaped.paint(
            point(tx, ty),
            px(16.0),
            TextAlign::Left,
            None,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_gutter_markers(
        &self,
        model: &EditorModel,
        hunks: &[GutterHunk],
        active_hunk: Option<usize>,
        min_visible_byte: usize,
        origin_x: Pixels,
        origin_y: Pixels,
        style: &EditorStyle,
        window: &mut Window,
    ) {
        if hunks.is_empty() {
            return;
        }
        let gutter_x = (origin_x - px(14.0)).max(self.geometry.bounds.origin.x + px(3.0));
        let view_top = self.geometry.bounds.origin.y - px(24.0);
        let view_bottom = self.geometry.bounds.bottom() + px(24.0);

        for (idx, hunk) in hunks.iter().enumerate() {
            let color = match hunk.kind {
                GutterHunkKind::Added => style.diff_added,
                GutterHunkKind::Modified => style.diff_modified,
                GutterHunkKind::Deleted => style.diff_deleted,
            };
            let is_active = active_hunk == Some(idx);

            match hunk.kind {
                GutterHunkKind::Added | GutterHunkKind::Modified => {
                    let Some((start_y, _)) =
                        self.line_y_bounds_for_1based(model, hunk.new_lines.start, min_visible_byte)
                    else {
                        continue;
                    };
                    let end_line = hunk.new_lines.end.saturating_sub(1).max(hunk.new_lines.start);
                    let end_y = self
                        .line_y_bounds_for_1based(model, end_line, min_visible_byte)
                        .map(|(_, b)| b)
                        .unwrap_or(start_y + self.geometry.line_height);
                    let top = origin_y + start_y + px(2.0);
                    let height = (end_y - start_y - px(4.0)).max(px(12.0));
                    if top + height < view_top || top > view_bottom {
                        continue;
                    }
                    let bar_w = if is_active { px(4.0) } else { px(3.0) };
                    let marker_bounds = Bounds::new(point(gutter_x, top), size(bar_w, height));
                    window.paint_quad(fill(marker_bounds, color));
                }
                GutterHunkKind::Deleted => {
                    let Some((anchor_y, _)) =
                        self.line_y_bounds_for_1based(model, hunk.new_lines.start, min_visible_byte)
                    else {
                        continue;
                    };
                    let cy = origin_y + anchor_y;
                    if cy + px(10.0) < view_top || cy - px(10.0) > view_bottom {
                        continue;
                    }
                    let mut pb = PathBuilder::fill();
                    pb.move_to(point(gutter_x, cy - px(4.5)));
                    pb.line_to(point(gutter_x + px(6.5), cy));
                    pb.line_to(point(gutter_x, cy + px(4.5)));
                    pb.close();
                    if let Ok(path) = pb.build() {
                        window.paint_path(path, color);
                    }
                }
            }
        }
    }

    fn paint_selection(
        &self,
        sel: &Range<usize>,
        selection_color: Hsla,
        origin_x: Pixels,
        origin_y: Pixels,
        window: &mut Window,
    ) {
        let view_top = self.geometry.bounds.origin.y - self.geometry.line_height;
        let view_bottom = self.geometry.bounds.bottom() + self.geometry.line_height;

        for item in &self.items {
            let item_top = origin_y + item.y();
            if item_top + item.height() < view_top || item_top > view_bottom {
                continue;
            }
            match item {
                VisualItem::TextLine(line) => {
                    if line.raw_end < sel.start || line.raw_start > sel.end {
                        continue;
                    }
                    let disp_start = raw_to_disp(
                        &line.segments,
                        line.raw_start,
                        line.display_text.len(),
                        sel.start.clamp(line.raw_start, line.raw_end),
                    );
                    let disp_end = raw_to_disp(
                        &line.segments,
                        line.raw_start,
                        line.display_text.len(),
                        sel.end.clamp(line.raw_start, line.raw_end),
                    );
                    let line_x = origin_x + line.x_offset;
                    let text_top = item_top + line.text_y_offset;
                    let line_height = line.line_height;
                    let boundaries = line.wrapped.wrap_boundaries();
                    let sub_count = boundaries.len() + 1;
                    let mut sub_start = 0usize;

                    for sub_ix in 0..sub_count {
                        let sub_end = if sub_ix < boundaries.len() {
                            let b = boundaries[sub_ix];
                            line.wrapped.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index
                        } else {
                            line.wrapped.len()
                        };
                        let ov_start = disp_start.max(sub_start);
                        let ov_end = disp_end.min(sub_end);
                        let selects_newline = sub_ix + 1 == sub_count
                            && sel.start <= line.raw_end
                            && sel.end > line.raw_end;

                        if ov_start < ov_end || selects_newline {
                            let x0 = line
                                .wrapped
                                .position_for_index(ov_start, line_height)
                                .map(|p| p.x)
                                .unwrap_or(px(0.0));
                            let mut x1 = line
                                .wrapped
                                .position_for_index(ov_end, line_height)
                                .map(|p| p.x)
                                .unwrap_or(px(0.0));
                            if selects_newline {
                                x1 += px(6.0);
                            }
                            let sub_y = text_top + line_height * (sub_ix as f32);
                            let rect = Bounds::new(
                                point(line_x + x0, sub_y),
                                size((x1 - x0).max(px(2.0)), line_height),
                            );
                            window.paint_quad(fill(rect, selection_color));
                        }
                        sub_start = sub_end;
                    }
                }
                VisualItem::WidgetBlock(widget) => {
                    let r = widget.raw_range();
                    if r.start < sel.end && r.end > sel.start {
                        let rect = Bounds::new(
                            point(origin_x, item_top),
                            size(self.geometry.wrap_width, widget.height),
                        );
                        window.paint_quad(fill(rect, selection_color));
                    }
                }
            }
        }
    }
}

enum ReplacementKind {
    InlineMath(CachedMath),
    FootnoteRef {
        label: String,
        line: gpui_kit::ShapedLine,
    },
    ShapedSuper(gpui_kit::ShapedLine),
    ShapedSub(gpui_kit::ShapedLine),
    InlineImageBadge(gpui_kit::ShapedLine),
}

struct ReplacementSpec {
    raw_range: Range<usize>,
    disp_text: String,
    kind: ReplacementKind,
}

#[allow(clippy::too_many_arguments)]
fn build_visual_text_line(
    line_idx: usize,
    raw_start: usize,
    raw_end: usize,
    line_str: &str,
    doc: &str,
    parsed: &ParsedDocument,
    analysis: &ActiveAnalysis,
    source_mode: bool,
    dimmed: bool,
    style: &EditorStyle,
    geometry: &LayoutGeometry,
    base_font: &Font,
    base_space_w: f32,
    dpr: f32,
    marked: Option<&Range<usize>>,
    find_state: &FindReplaceState,
    hovered_link: Option<&Range<usize>>,
    code_highlights: Option<&[(Range<usize>, Hsla)]>,
    footnote_numbers: &HashMap<String, usize>,
    math_cache: &mut MathRenderCache,
    task_counter: &mut usize,
    line_cache: &mut HashMap<(SharedString, u64), VecDeque<WrappedLine>>,
    y: Pixels,
    window: &mut Window,
) -> VisualTextLine {
    let mut decor = LineDecor {
        dimmed,
        ..Default::default()
    };

    if !source_mode && analysis.empty_code_placeholders.contains(&line_idx) {
        decor.code_block = Some((true, true, None));
        decor.empty_code_placeholder = true;
        return VisualTextLine {
            raw_start,
            raw_end,
            y,
            height: geometry.line_height + px(8.0),
            x_offset: px(14.0),
            text_y_offset: px(4.0),
            wrapped_height: geometry.line_height,
            line_height: geometry.line_height,
            segments: Vec::new(),
            display_text: SharedString::default(),
            style_hash: 0,
            wrapped: WrappedLine::default(),
            inline_backgrounds: Vec::new(),
            inline_overlays: Vec::new(),
            link_spans: Vec::new(),
            decor,
        };
    }

    let mut heading_level: Option<u8> = None;
    let mut in_code_block = false;
    let mut hidden_ranges: Vec<Range<usize>> = Vec::new();
    let mut muted_ranges: Vec<Range<usize>> = Vec::new();
    let mut bold_ranges: Vec<Range<usize>> = Vec::new();
    let mut italic_ranges: Vec<Range<usize>> = Vec::new();
    let mut strike_ranges: Vec<Range<usize>> = Vec::new();
    let mut code_inline_ranges: Vec<Range<usize>> = Vec::new();
    let mut link_infos: Vec<RawLinkInfo> = Vec::new();
    let mut replacements: Vec<ReplacementSpec> = Vec::new();
    let mut x_offset = px(0.0);

    if !source_mode {
        // 1. Inspect blocks covering this line.
        for (b_idx, block) in parsed.blocks.iter().enumerate() {
            let eff_end = effective_block_end(doc, block.range());
            let overlaps = if block.range().start == eff_end {
                block.range().start >= raw_start && block.range().start <= raw_end
            } else {
                raw_end >= block.range().start
                    && raw_start <= eff_end
                    && !(raw_start == eff_end && eff_end > block.range().start)
            };
            if !overlaps {
                continue;
            }
            let is_active = analysis.active_block_indices.contains(&b_idx);

            match block {
                Block::Heading {
                    level,
                    marker_range,
                    text_range,
                    ..
                } => {
                    heading_level = Some(*level);
                    bold_ranges.push(text_range.clone());
                    let mr = clamp_to_line(marker_range, raw_start, raw_end);
                    if !mr.is_empty() {
                        if is_active {
                            muted_ranges.push(mr);
                        } else {
                            hidden_ranges.push(mr);
                        }
                    }
                }
                Block::BlockQuote {
                    range,
                    alert,
                    marker_ranges,
                } => {
                    if !is_active {
                        let is_first = raw_start <= range.start && range.start <= raw_end;
                        let is_last = raw_start <= eff_end && eff_end <= raw_end;
                        decor.blockquote = Some((*alert, is_first, is_last));
                        x_offset += if alert.is_some() { px(18.0) } else { px(16.0) };
                        for mr in marker_ranges {
                            let clamped = clamp_to_line(mr, raw_start, raw_end);
                            if !clamped.is_empty() {
                                // Also hide trailing single space right after [!NOTE] if on line 0.
                                let mut ext_end = clamped.end;
                                if is_first
                                    && doc.as_bytes().get(ext_end) == Some(&b' ')
                                    && ext_end < raw_end
                                {
                                    ext_end += 1;
                                }
                                hidden_ranges.push(clamped.start..ext_end);
                            }
                        }
                        if is_first && let Some(kind) = alert {
                            let merged_tmp = merge_ranges(hidden_ranges.clone());
                            let has_visible = has_non_ws_outside(
                                doc,
                                raw_start..raw_end,
                                &merged_tmp,
                            );
                            if has_visible {
                                decor.alert_header_inline = Some(*kind);
                            } else {
                                decor.alert_header = Some(*kind);
                            }
                        }
                    } else {
                        for mr in marker_ranges {
                            let clamped = clamp_to_line(mr, raw_start, raw_end);
                            if !clamped.is_empty() {
                                muted_ranges.push(clamped);
                            }
                        }
                    }
                }
                Block::CodeBlock {
                    lang,
                    code_range,
                    fence_ranges,
                    ..
                } => {
                    in_code_block = true;
                    let is_fence = fence_ranges
                        .iter()
                        .any(|fr| fr.start >= raw_start && fr.end <= raw_end);
                    if is_fence {
                        muted_ranges.push(raw_start..raw_end);
                    }
                    let first_code_line = if is_active {
                        fence_ranges.first().is_some_and(|fr| fr.start >= raw_start && fr.end <= raw_end)
                    } else {
                        let c_start_line = doc[..code_range.start.min(doc.len())]
                            .bytes()
                            .filter(|&b| b == b'\n')
                            .count();
                        line_idx == c_start_line
                    };
                    let last_code_line = if is_active {
                        fence_ranges.get(1).is_some_and(|fr| fr.start >= raw_start && fr.end <= raw_end)
                            || (fence_ranges.len() < 2 && raw_end >= eff_end)
                    } else {
                        let c_end = effective_block_end(doc, code_range);
                        raw_start <= c_end && c_end <= raw_end
                    };
                    decor.code_block = Some((
                        first_code_line,
                        last_code_line,
                        if is_active { None } else { lang.clone() },
                    ));
                    x_offset += px(14.0);
                }
                Block::ListItem {
                    range,
                    ordered,
                    task_checkbox,
                } => {
                    if let Some((indent_spaces, bullet_range)) =
                        detect_list_marker_on_line(doc, raw_start, raw_end, range, *ordered)
                    {
                        if !is_active {
                            let base_indent = px((indent_spaces as f32) * 8.0);
                            decor.indent_px = base_indent;
                            if let Some((cb_range, checked)) = task_checkbox {
                                let cb_end = cb_range.end.min(raw_end);
                                let hide_end = if doc.as_bytes().get(cb_end) == Some(&b' ')
                                    && cb_end < raw_end
                                {
                                    cb_end + 1
                                } else {
                                    cb_end
                                };
                                hidden_ranges.push(raw_start..hide_end);
                                let id = *task_counter;
                                *task_counter += 1;
                                decor.task_checkbox = Some((cb_range.clone(), *checked, id));
                                x_offset += base_indent + px(24.0);
                            } else if !ordered {
                                hidden_ranges.push(raw_start..bullet_range.end);
                                decor.list_bullet = true;
                                x_offset += base_indent + px(20.0);
                            } else {
                                muted_ranges.push(bullet_range);
                            }
                        } else {
                            let end_mark = task_checkbox
                                .as_ref()
                                .map_or(bullet_range.end, |(cb, _)| cb.end.min(raw_end));
                            muted_ranges.push(bullet_range.start..end_mark);
                        }
                    } else if !is_active {
                        decor.indent_px = px(20.0);
                        x_offset += px(20.0);
                    }
                }
                Block::FootnoteDef { range, label }
                    if range.start >= raw_start && range.start <= raw_end =>
                {
                    let prefix_end = (range.start + label.len() + 4).min(raw_end);
                    muted_ranges.push(range.start..prefix_end);
                }
                _ => {}
            }
        }
    }

    // Determine font size and line height for this line.
    let font_size = if let Some(level) = heading_level {
        px((style.font_size_px * heading_scale(level)).max(12.0))
    } else if in_code_block {
        px((style.font_size_px * 0.90).max(11.0))
    } else {
        geometry.font_size
    };
    let line_height = if heading_level.is_some() {
        px((font_size.as_f32() * 1.45).max(geometry.line_height.as_f32()))
    } else if in_code_block {
        px((font_size.as_f32() * 1.55).max(16.0))
    } else {
        geometry.line_height
    };

    let mut line_font = base_font.clone();
    if heading_level.is_some() {
        line_font = line_font.bold();
    }
    let line_font_id = window.text_system().resolve_font(&line_font);
    let line_space_w = window
        .text_system()
        .advance(line_font_id, font_size, ' ')
        .map(|s| s.width.as_f32())
        .unwrap_or(base_space_w)
        .max(2.0);

    let line_is_active = source_mode
        || analysis.active_block_indices.iter().any(|&idx| {
            let b = &parsed.blocks[idx];
            let eff_end = effective_block_end(doc, b.range());
            raw_end >= b.range().start && raw_start <= eff_end
                && !(raw_start == eff_end && eff_end > b.range().start)
        });

    let base_text_color = apply_dim(style.text, dimmed);
    let muted_color = apply_dim(style.text_muted, dimmed);
    let link_col = apply_dim(style.link_color, dimmed);
    let accent_col = apply_dim(style.accent, dimmed);

    // 2. Inspect inlines overlapping this line.
    if !source_mode && !in_code_block {
        for inline in &parsed.inlines {
            let fr = inline.full_range();
            if fr.end <= raw_start || fr.start >= raw_end {
                continue;
            }
            match inline {
                Inline::Bold {
                    content_range,
                    marker_ranges,
                    ..
                } => {
                    bold_ranges.push(clamp_to_line(content_range, raw_start, raw_end));
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                }
                Inline::Italic {
                    content_range,
                    marker_ranges,
                    ..
                } => {
                    italic_ranges.push(clamp_to_line(content_range, raw_start, raw_end));
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                }
                Inline::Strikethrough {
                    content_range,
                    marker_ranges,
                    ..
                } => {
                    strike_ranges.push(clamp_to_line(content_range, raw_start, raw_end));
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                }
                Inline::InlineCode {
                    content_range,
                    marker_ranges,
                    ..
                } => {
                    code_inline_ranges.push(clamp_to_line(content_range, raw_start, raw_end));
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                }
                Inline::Link {
                    full_range,
                    text_range,
                    url,
                    marker_ranges,
                    ..
                } => {
                    let tr = clamp_to_line(text_range, raw_start, raw_end);
                    if !tr.is_empty() {
                        link_infos.push(RawLinkInfo {
                            line_text_range: tr,
                            full_range: full_range.clone(),
                            url: url.clone(),
                        });
                    }
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                }
                Inline::Superscript {
                    content_range,
                    marker_ranges,
                    ..
                } => {
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                    if !line_is_active {
                        let cr = clamp_to_line(content_range, raw_start, raw_end);
                        if !cr.is_empty()
                            && let Some(txt) = doc.get(cr.clone())
                        {
                            let s_txt = SharedString::from(txt.to_string());
                            let runs = [TextRun {
                                len: s_txt.len(),
                                font: line_font.clone(),
                                color: base_text_color,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }];
                            let shaped = window.text_system().shape_line(
                                s_txt,
                                px((font_size.as_f32() * 0.72).max(10.0)),
                                &runs,
                                None,
                            );
                            let n_spaces =
                                ((shaped.width().as_f32() / line_space_w).ceil() as usize).max(1);
                            replacements.push(ReplacementSpec {
                                raw_range: cr,
                                disp_text: " ".repeat(n_spaces),
                                kind: ReplacementKind::ShapedSuper(shaped),
                            });
                        }
                    }
                }
                Inline::Subscript {
                    content_range,
                    marker_ranges,
                    ..
                } => {
                    for mr in marker_ranges {
                        let c = clamp_to_line(mr, raw_start, raw_end);
                        if !c.is_empty() {
                            if line_is_active {
                                muted_ranges.push(c);
                            } else {
                                hidden_ranges.push(c);
                            }
                        }
                    }
                    if !line_is_active {
                        let cr = clamp_to_line(content_range, raw_start, raw_end);
                        if !cr.is_empty()
                            && let Some(txt) = doc.get(cr.clone())
                        {
                            let s_txt = SharedString::from(txt.to_string());
                            let runs = [TextRun {
                                len: s_txt.len(),
                                font: line_font.clone(),
                                color: base_text_color,
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }];
                            let shaped = window.text_system().shape_line(
                                s_txt,
                                px((font_size.as_f32() * 0.72).max(10.0)),
                                &runs,
                                None,
                            );
                            let n_spaces =
                                ((shaped.width().as_f32() / line_space_w).ceil() as usize).max(1);
                            replacements.push(ReplacementSpec {
                                raw_range: cr,
                                disp_text: " ".repeat(n_spaces),
                                kind: ReplacementKind::ShapedSub(shaped),
                            });
                        }
                    }
                }
                Inline::InlineMath {
                    full_range,
                    content_range,
                    marker_ranges,
                } => {
                    if line_is_active {
                        for mr in marker_ranges {
                            let c = clamp_to_line(mr, raw_start, raw_end);
                            if !c.is_empty() {
                                muted_ranges.push(c);
                            }
                        }
                    } else if full_range.start >= raw_start && full_range.end <= raw_end {
                        let latex = doc.get(content_range.clone()).unwrap_or("");
                        if let Some(math) = math_cache.get_or_render(
                            latex,
                            false,
                            font_size.as_f32(),
                            dpr,
                            base_text_color,
                        ) {
                            let n_spaces =
                                ((math.width / line_space_w).ceil() as usize).max(1);
                            replacements.push(ReplacementSpec {
                                raw_range: full_range.clone(),
                                disp_text: " ".repeat(n_spaces),
                                kind: ReplacementKind::InlineMath(math),
                            });
                        } else {
                            for mr in marker_ranges {
                                hidden_ranges.push(clamp_to_line(mr, raw_start, raw_end));
                            }
                            code_inline_ranges.push(clamp_to_line(content_range, raw_start, raw_end));
                            muted_ranges.push(clamp_to_line(content_range, raw_start, raw_end));
                        }
                    }
                }
                Inline::FootnoteRef { full_range, label } => {
                    if line_is_active {
                        muted_ranges.push(clamp_to_line(full_range, raw_start, raw_end));
                    } else if full_range.start >= raw_start && full_range.end <= raw_end {
                        let num = footnote_numbers.get(label).copied().unwrap_or(1);
                        let badge = SharedString::from(format!("[{num}]"));
                        let runs = [TextRun {
                            len: badge.len(),
                            font: line_font.clone(),
                            color: accent_col,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }];
                        let shaped = window.text_system().shape_line(
                            badge,
                            px((font_size.as_f32() * 0.72).max(10.0)),
                            &runs,
                            None,
                        );
                        let n_spaces =
                            ((shaped.width().as_f32() / line_space_w).ceil() as usize).max(1);
                        replacements.push(ReplacementSpec {
                            raw_range: full_range.clone(),
                            disp_text: " ".repeat(n_spaces),
                            kind: ReplacementKind::FootnoteRef {
                                label: label.clone(),
                                line: shaped,
                            },
                        });
                    }
                }
                Inline::Image {
                    full_range,
                    alt,
                    marker_ranges,
                    ..
                } => {
                    if line_is_active {
                        for mr in marker_ranges {
                            let c = clamp_to_line(mr, raw_start, raw_end);
                            if !c.is_empty() {
                                muted_ranges.push(c);
                            }
                        }
                    } else if full_range.start >= raw_start && full_range.end <= raw_end {
                        let badge_txt = if alt.trim().is_empty() {
                            " 图片 ".to_string()
                        } else {
                            format!(" 图片: {} ", alt.trim())
                        };
                        let s_txt = SharedString::from(badge_txt);
                        let runs = [TextRun {
                            len: s_txt.len(),
                            font: line_font.clone(),
                            color: link_col,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        }];
                        let shaped = window.text_system().shape_line(
                            s_txt,
                            px((font_size.as_f32() * 0.86).max(11.0)),
                            &runs,
                            None,
                        );
                        let n_spaces =
                            ((shaped.width().as_f32() / line_space_w).ceil() as usize).max(1);
                        replacements.push(ReplacementSpec {
                            raw_range: full_range.clone(),
                            disp_text: " ".repeat(n_spaces),
                            kind: ReplacementKind::InlineImageBadge(shaped),
                        });
                    }
                }
            }
        }
    }

    // Merge hidden ranges and filter out anything overlapping replacements.
    replacements.sort_by_key(|r| r.raw_range.start);
    replacements.dedup_by(|a, b| a.raw_range.start < b.raw_range.end && b.raw_range.start < a.raw_range.end);

    hidden_ranges.retain(|hr| {
        !replacements
            .iter()
            .any(|rep| hr.start < rep.raw_range.end && rep.raw_range.start < hr.end)
    });
    let merged_hidden = merge_ranges(hidden_ranges);

    // 3. Build DisplaySegments + display_text.
    let mut segments: Vec<DisplaySegment> = Vec::new();
    let mut display_string = String::with_capacity(line_str.len());
    let mut inline_overlays: Vec<InlineOverlay> = Vec::new();
    let mut spacer_disp_ranges: Vec<Range<usize>> = Vec::new();

    // Combine skips (merged_hidden) and replacements into ordered actions along raw_start..raw_end.
    #[derive(Clone, Copy)]
    enum GapOp {
        Hide(usize, usize),
        Replace(usize, usize, usize), // raw_start, raw_end, rep_idx
    }
    let mut ops: Vec<GapOp> = Vec::new();
    for h in &merged_hidden {
        ops.push(GapOp::Hide(h.start, h.end));
    }
    for (idx, rep) in replacements.iter().enumerate() {
        ops.push(GapOp::Replace(rep.raw_range.start, rep.raw_range.end, idx));
    }
    ops.sort_by_key(|op| match *op {
        GapOp::Hide(s, _) | GapOp::Replace(s, _, _) => s,
    });

    let mut raw_cursor = raw_start;
    for op in ops {
        let op_start = match op {
            GapOp::Hide(s, _) | GapOp::Replace(s, _, _) => s,
        }
        .max(raw_cursor)
        .min(raw_end);
        let op_end = match op {
            GapOp::Hide(_, e) | GapOp::Replace(_, e, _) => e,
        }
        .max(op_start)
        .min(raw_end);

        if op_start > raw_cursor {
            let slice_str = &doc[raw_cursor..op_start];
            let disp_start = display_string.len();
            display_string.push_str(slice_str);
            let disp_end = display_string.len();
            segments.push(DisplaySegment::Slice {
                raw: raw_cursor..op_start,
                disp: disp_start..disp_end,
            });
        }

        if let GapOp::Replace(_, _, rep_idx) = op {
            let rep = &replacements[rep_idx];
            let disp_start = display_string.len();
            display_string.push_str(&rep.disp_text);
            let disp_end = display_string.len();
            segments.push(DisplaySegment::Replaced {
                raw: op_start..op_end,
                disp: disp_start..disp_end,
            });
            spacer_disp_ranges.push(disp_start..disp_end);
            let kind = match &rep.kind {
                ReplacementKind::InlineMath(m) => InlineOverlayKind::InlineMath(m.clone()),
                ReplacementKind::FootnoteRef { label, line } => InlineOverlayKind::FootnoteRef {
                    label: label.clone(),
                    line: line.clone(),
                },
                ReplacementKind::ShapedSuper(sl) => InlineOverlayKind::ShapedSuper(sl.clone()),
                ReplacementKind::ShapedSub(sl) => InlineOverlayKind::ShapedSub(sl.clone()),
                ReplacementKind::InlineImageBadge(sl) => {
                    InlineOverlayKind::InlineImageBadge(sl.clone())
                }
            };
            inline_overlays.push(InlineOverlay {
                disp_range: disp_start..disp_end,
                kind,
            });
        }

        raw_cursor = op_end;
    }

    if raw_cursor < raw_end {
        let slice_str = &doc[raw_cursor..raw_end];
        let disp_start = display_string.len();
        display_string.push_str(slice_str);
        let disp_end = display_string.len();
        segments.push(DisplaySegment::Slice {
            raw: raw_cursor..raw_end,
            disp: disp_start..disp_end,
        });
    }

    let display_len = display_string.len();
    let display_text = SharedString::from(display_string);

    // 4. Map attributes into display byte coordinates and build TextRuns.
    let map_range = |r: &Range<usize>| -> Option<Range<usize>> {
        let rs = r.start.max(raw_start).min(raw_end);
        let re = r.end.max(rs).min(raw_end);
        if rs >= re {
            return None;
        }
        let ds = raw_to_disp(&segments, raw_start, display_len, rs);
        let de = raw_to_disp(&segments, raw_start, display_len, re);
        (ds < de).then_some(ds..de)
    };

    let disp_bold: Vec<Range<usize>> = bold_ranges.iter().filter_map(map_range).collect();
    let disp_italic: Vec<Range<usize>> = italic_ranges.iter().filter_map(map_range).collect();
    let disp_strike: Vec<Range<usize>> = strike_ranges.iter().filter_map(map_range).collect();
    let disp_muted: Vec<Range<usize>> = muted_ranges.iter().filter_map(map_range).collect();
    let disp_code: Vec<Range<usize>> = code_inline_ranges.iter().filter_map(map_range).collect();

    let mut link_spans = Vec::new();
    let mut disp_links: Vec<(Range<usize>, bool)> = Vec::new();
    for info in link_infos {
        if let Some(dr) = map_range(&info.line_text_range) {
            let is_hovered = hovered_link == Some(&info.full_range);
            disp_links.push((dr.clone(), is_hovered));
            link_spans.push(LinkSpanInfo {
                disp_range: dr,
                full_range: info.full_range,
                url: info.url,
            });
        }
    }

    let disp_marked = marked.and_then(&map_range);
    let disp_syntect: Vec<(Range<usize>, Hsla)> = code_highlights
        .unwrap_or(&[])
        .iter()
        .filter_map(|(r, c)| map_range(r).map(|dr| (dr, apply_dim(*c, dimmed))))
        .collect();

    let mut inline_backgrounds: Vec<(Range<usize>, Hsla, f32, Option<Hsla>)> = Vec::new();
    for cr in &disp_code {
        inline_backgrounds.push((
            cr.clone(),
            if dimmed {
                style.code_bg.alpha(style.code_bg.a * 0.5)
            } else {
                style.code_bg
            },
            3.0,
            None,
        ));
    }

    // Find & Replace match backgrounds on this line.
    if !find_state.query.is_empty() {
        for (m_idx, m_range) in find_state.matches.iter().enumerate() {
            if m_range.end <= raw_start || m_range.start >= raw_end {
                continue;
            }
            if let Some(dr) = map_range(m_range) {
                let is_active_match = find_state.active_match == Some(m_idx);
                if is_active_match {
                    inline_backgrounds.push((
                        dr,
                        style.accent.alpha(0.38),
                        2.0,
                        Some(style.accent),
                    ));
                } else {
                    inline_backgrounds.push((dr, style.selection, 2.0, None));
                }
            }
        }
    }

    // Partition 0..display_len at every attribute boundary.
    let mut boundaries = vec![0usize, display_len];
    let push_b = |b: &mut Vec<usize>, r: &Range<usize>| {
        b.push(r.start);
        b.push(r.end);
    };
    for r in &disp_bold {
        push_b(&mut boundaries, r);
    }
    for r in &disp_italic {
        push_b(&mut boundaries, r);
    }
    for r in &disp_strike {
        push_b(&mut boundaries, r);
    }
    for r in &disp_muted {
        push_b(&mut boundaries, r);
    }
    for (r, _) in &disp_links {
        push_b(&mut boundaries, r);
    }
    for (r, _) in &disp_syntect {
        push_b(&mut boundaries, r);
    }
    for r in &spacer_disp_ranges {
        push_b(&mut boundaries, r);
    }
    if let Some(ref mr) = disp_marked {
        push_b(&mut boundaries, mr);
    }
    boundaries.sort_unstable();
    boundaries.dedup();

    let mut runs: Vec<TextRun> = Vec::new();
    for pair in boundaries.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }
        let is_spacer = spacer_disp_ranges.iter().any(|r| s >= r.start && e <= r.end);
        let is_bold = disp_bold.iter().any(|r| s >= r.start && e <= r.end);
        let is_italic = disp_italic.iter().any(|r| s >= r.start && e <= r.end);
        let is_strike = disp_strike.iter().any(|r| s >= r.start && e <= r.end);
        let is_muted = disp_muted.iter().any(|r| s >= r.start && e <= r.end);
        let link_hit = disp_links.iter().find(|(r, _)| s >= r.start && e <= r.end);
        let syntect_hit = disp_syntect.iter().find(|(r, _)| s >= r.start && e <= r.end);
        let is_preedit = disp_marked
            .as_ref()
            .is_some_and(|r| s >= r.start && e <= r.end);

        let mut f = line_font.clone();
        if is_bold {
            f.weight = FontWeight::BOLD;
        }
        if is_italic {
            f.style = FontStyle::Italic;
        }

        let color = if is_spacer {
            gpui_kit::transparent_black()
        } else if is_muted {
            muted_color
        } else if link_hit.is_some() {
            link_col
        } else if let Some((_, col)) = syntect_hit {
            *col
        } else {
            base_text_color
        };

        let underline = if is_preedit {
            Some(UnderlineStyle {
                color: Some(accent_col),
                thickness: px(1.5),
                wavy: false,
            })
        } else if link_hit.is_some_and(|(_, hovered)| *hovered) {
            Some(UnderlineStyle {
                color: Some(link_col),
                thickness: px(1.0),
                wavy: false,
            })
        } else {
            None
        };

        let strikethrough = if is_strike {
            Some(StrikethroughStyle {
                color: Some(color),
                thickness: px(1.2),
            })
        } else {
            None
        };

        let run = TextRun {
            len: e - s,
            font: f,
            color,
            background_color: None,
            underline,
            strikethrough,
        };

        if let Some(last) = runs.last_mut()
            && last.font == run.font
            && last.color == run.color
            && last.underline == run.underline
            && last.strikethrough == run.strikethrough
        {
            last.len += run.len;
        } else {
            runs.push(run);
        }
    }

    let style_hash = hash_runs(font_size, &runs);
    let wrap_w = (geometry.wrap_width - x_offset).max(px(40.0));
    let wrapped = if display_text.is_empty() {
        WrappedLine::default()
    } else if let Some(cached) = line_cache
        .get_mut(&(display_text.clone(), style_hash))
        .and_then(VecDeque::pop_front)
    {
        cached
    } else {
        window
            .text_system()
            .shape_text(display_text.clone(), font_size, &runs, Some(wrap_w), None)
            .ok()
            .and_then(|mut v| (!v.is_empty()).then(|| v.swap_remove(0)))
            .unwrap_or_default()
    };

    let wrapped_height = wrapped.size(line_height).height.max(line_height);
    let extra_top = if decor.alert_header_inline.is_some() {
        line_height
    } else if decor.code_block.as_ref().is_some_and(|(first, _, _)| *first) {
        px(8.0)
    } else {
        px(0.0)
    };
    let extra_bottom = if decor.code_block.as_ref().is_some_and(|(_, last, _)| *last) {
        px(8.0)
    } else {
        px(0.0)
    };

    VisualTextLine {
        raw_start,
        raw_end,
        y,
        height: wrapped_height + extra_top + extra_bottom,
        x_offset,
        text_y_offset: extra_top,
        wrapped_height,
        line_height,
        segments,
        display_text,
        style_hash,
        wrapped,
        inline_backgrounds,
        inline_overlays,
        link_spans,
        decor,
    }
}

fn clamp_to_line(r: &Range<usize>, line_start: usize, line_end: usize) -> Range<usize> {
    let s = r.start.max(line_start).min(line_end);
    let e = r.end.max(s).min(line_end);
    s..e
}

fn has_non_ws_outside(doc: &str, range: Range<usize>, hidden: &[Range<usize>]) -> bool {
    let mut cur = range.start;
    for h in hidden {
        let hs = h.start.max(cur).min(range.end);
        let he = h.end.max(hs).min(range.end);
        if hs > cur && !doc[cur..hs].trim().is_empty() {
            return true;
        }
        cur = he;
    }
    cur < range.end && !doc[cur..range.end].trim().is_empty()
}

fn apply_dim(color: Hsla, dimmed: bool) -> Hsla {
    if dimmed {
        color.alpha(color.a * 0.42)
    } else {
        color
    }
}

fn wrapped_sub_rects(
    wrapped: &WrappedLine,
    disp_range: &Range<usize>,
    origin_x: Pixels,
    origin_y: Pixels,
    line_height: Pixels,
) -> Vec<Bounds<Pixels>> {
    if disp_range.is_empty() {
        return Vec::new();
    }
    let boundaries = wrapped.wrap_boundaries();
    let sub_count = boundaries.len() + 1;
    let mut sub_start = 0usize;
    let mut out = Vec::new();

    for sub_ix in 0..sub_count {
        let sub_end = if sub_ix < boundaries.len() {
            let b = boundaries[sub_ix];
            wrapped.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index
        } else {
            wrapped.len()
        };
        let ov_start = disp_range.start.max(sub_start);
        let ov_end = disp_range.end.min(sub_end);
        if ov_start < ov_end {
            let x0 = wrapped
                .position_for_index(ov_start, line_height)
                .map(|p| p.x)
                .unwrap_or(px(0.0));
            let x1 = wrapped
                .position_for_index(ov_end, line_height)
                .map(|p| p.x)
                .unwrap_or(x0);
            let sub_y = origin_y + line_height * (sub_ix as f32);
            out.push(Bounds::new(
                point(origin_x + x0, sub_y),
                size((x1 - x0).max(px(4.0)), line_height),
            ));
        }
        sub_start = sub_end;
    }
    out
}

fn resolve_relative_path(article_dir: Option<&Path>, src: &str) -> PathBuf {
    let p = PathBuf::from(src);
    if p.is_absolute() {
        p
    } else if let Some(dir) = article_dir {
        dir.join(p)
    } else {
        p
    }
}

fn load_local_image_sync(
    path: &Path,
    loader: Option<&ImageLoader>,
    cx: &App,
) -> Option<Arc<RenderImage>> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    let format = match ext.as_str() {
        "png" => GpuiImageFormat::Png,
        "jpg" | "jpeg" => GpuiImageFormat::Jpeg,
        "webp" => GpuiImageFormat::Webp,
        "gif" => GpuiImageFormat::Gif,
        "svg" => GpuiImageFormat::Svg,
        "bmp" => GpuiImageFormat::Bmp,
        "tif" | "tiff" => GpuiImageFormat::Tiff,
        "ico" => GpuiImageFormat::Ico,
        _ => return None,
    };
    let bytes = match loader {
        Some(load) => load(path)?,
        None => std::fs::read(path).ok()?,
    };
    let gpui_img = GpuiImage::from_bytes(format, bytes);
    gpui_img.to_image_data(cx.svg_renderer()).ok()
}

fn fit_image_size(
    raw: Size<gpui_kit::DevicePixels>,
    max_w: Pixels,
    max_h: Pixels,
) -> Size<Pixels> {
    let w = (raw.width.0.max(1)) as f32;
    let h = (raw.height.0.max(1)) as f32;
    let scale = (max_w.as_f32() / w).min(max_h.as_f32() / h).min(1.0);
    size(px((w * scale).max(24.0)), px((h * scale).max(24.0)))
}

fn paint_alert_icon(kind: AlertKind, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let x = bounds.origin.x;
    let y = bounds.origin.y;
    let w = bounds.size.width;
    let h = bounds.size.height;
    let cx = x + w * 0.5;
    let cy = y + h * 0.5;

    match kind {
        AlertKind::Note => {
            window.paint_quad(quad(
                bounds,
                Corners::all(w * 0.5),
                gpui_kit::transparent_black(),
                Edges::all(px(1.3)),
                color,
                BorderStyle::Solid,
            ));
            window.paint_quad(fill(
                Bounds::new(point(cx - px(0.8), y + px(3.5)), size(px(1.6), px(1.6))),
                color,
            ));
            window.paint_quad(fill(
                Bounds::new(point(cx - px(0.8), y + px(6.3)), size(px(1.6), px(4.5))),
                color,
            ));
        }
        AlertKind::Tip => {
            let mut pb = PathBuilder::stroke(px(1.3));
            pb.move_to(point(cx, y + px(1.5)));
            pb.line_to(point(x + w - px(2.0), cy));
            pb.line_to(point(cx, y + h - px(1.5)));
            pb.line_to(point(x + px(2.0), cy));
            pb.close();
            if let Ok(p) = pb.build() {
                window.paint_path(p, color);
            }
        }
        AlertKind::Important => {
            window.paint_quad(quad(
                bounds,
                Corners::all(px(3.0)),
                gpui_kit::transparent_black(),
                Edges::all(px(1.3)),
                color,
                BorderStyle::Solid,
            ));
            window.paint_quad(fill(
                Bounds::new(point(cx - px(0.8), y + px(3.2)), size(px(1.6), px(4.8))),
                color,
            ));
            window.paint_quad(fill(
                Bounds::new(point(cx - px(0.8), y + px(9.2)), size(px(1.6), px(1.6))),
                color,
            ));
        }
        AlertKind::Warning => {
            let mut pb = PathBuilder::stroke(px(1.3));
            pb.move_to(point(cx, y + px(1.5)));
            pb.line_to(point(x + w - px(1.2), y + h - px(1.8)));
            pb.line_to(point(x + px(1.2), y + h - px(1.8)));
            pb.close();
            if let Ok(p) = pb.build() {
                window.paint_path(p, color);
            }
            window.paint_quad(fill(
                Bounds::new(point(cx - px(0.8), y + px(5.4)), size(px(1.6), px(3.6))),
                color,
            ));
            window.paint_quad(fill(
                Bounds::new(point(cx - px(0.8), y + px(10.0)), size(px(1.6), px(1.4))),
                color,
            ));
        }
        AlertKind::Caution => {
            let mut pb = PathBuilder::stroke(px(1.3));
            pb.move_to(point(x + px(4.0), y + px(1.5)));
            pb.line_to(point(x + w - px(4.0), y + px(1.5)));
            pb.line_to(point(x + w - px(1.5), y + px(4.0)));
            pb.line_to(point(x + w - px(1.5), y + h - px(4.0)));
            pb.line_to(point(x + w - px(4.0), y + h - px(1.5)));
            pb.line_to(point(x + px(4.0), y + h - px(1.5)));
            pb.line_to(point(x + px(1.5), y + h - px(4.0)));
            pb.line_to(point(x + px(1.5), y + px(4.0)));
            pb.close();
            if let Ok(p) = pb.build() {
                window.paint_path(p, color);
            }
            let mut x_pb = PathBuilder::stroke(px(1.3));
            x_pb.move_to(point(x + px(4.6), y + px(4.6)));
            x_pb.line_to(point(x + w - px(4.6), y + h - px(4.6)));
            x_pb.move_to(point(x + w - px(4.6), y + px(4.6)));
            x_pb.line_to(point(x + px(4.6), y + h - px(4.6)));
            if let Ok(p) = x_pb.build() {
                window.paint_path(p, color);
            }
        }
    }
}

fn hash_style(style: &EditorStyle) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    style.font_family.hash(&mut h);
    style.font_size_px.to_bits().hash(&mut h);
    style.line_height_ratio.to_bits().hash(&mut h);
    style.is_dark.hash(&mut h);
    hash_hsla(style.text, &mut h);
    hash_hsla(style.text_muted, &mut h);
    hash_hsla(style.accent, &mut h);
    hash_hsla(style.code_bg, &mut h);
    hash_hsla(style.link_color, &mut h);
    hash_hsla(style.border, &mut h);
    h.finish()
}

fn hash_find(find: &FindReplaceState) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    find.query.hash(&mut h);
    find.case_sensitive.hash(&mut h);
    find.active_match.hash(&mut h);
    find.matches.len().hash(&mut h);
    h.finish()
}

fn hash_runs(font_size: Pixels, runs: &[TextRun]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    font_size.as_f32().to_bits().hash(&mut h);
    runs.len().hash(&mut h);
    for r in runs {
        r.len.hash(&mut h);
        r.font.weight.0.to_bits().hash(&mut h);
        (r.font.style as u8).hash(&mut h);
        hash_hsla(r.color, &mut h);
        r.underline.is_some().hash(&mut h);
        r.strikethrough.is_some().hash(&mut h);
    }
    h.finish()
}

fn hash_hsla(c: Hsla, h: &mut impl Hasher) {
    c.h.to_bits().hash(h);
    c.s.to_bits().hash(h);
    c.l.to_bits().hash(h);
    c.a.to_bits().hash(h);
}
