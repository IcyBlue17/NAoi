use gpui_kit::{
    App, AppContext, BoxShadow, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    component::input::{Input, InputState},
    div, point, prelude::FluentBuilder, px,
};
use jiff::ZonedDateTime;
use naoi_md::{ArticleMeta, FrontMatterEdits};
use naoi_theme::ResolvedPalette;

pub type OnEditsFn<V> = Box<dyn Fn(&mut V, FrontMatterEdits, &mut Window, &mut Context<V>)>;
pub type OnToggleSourceFn<V> = Box<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;

pub struct FrontMatterCardCallbacks<V> {
    pub on_edits: OnEditsFn<V>,
    pub on_toggle_source: OnToggleSourceFn<V>,
}

pub struct FrontMatterCardState {
    pub title_input: Entity<InputState>,
    pub date_input: Entity<InputState>,
    pub tag_input: Entity<InputState>,
    pub category_input: Entity<InputState>,
    pub extra_inputs: Vec<(String, Entity<InputState>)>,
    pub details_expanded: bool,
    pub extra_expanded: bool,
    pub date_picker_open: bool,
    pub picker_year: i16,
    pub picker_month: i8,
    pub syncing: bool,
}

impl FrontMatterCardState {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let now = ZonedDateTime::now();
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("文章标题"));
        let date_input = cx.new(|cx| InputState::new(window, cx).placeholder("YYYY-MM-DD"));
        let tag_input = cx.new(|cx| InputState::new(window, cx).placeholder("添加标签"));
        let category_input = cx.new(|cx| InputState::new(window, cx).placeholder("添加分类"));

        Self {
            title_input,
            date_input,
            tag_input,
            category_input,
            extra_inputs: Vec::new(),
            details_expanded: true,
            extra_expanded: false,
            date_picker_open: false,
            picker_year: now.year(),
            picker_month: now.month(),
            syncing: false,
        }
    }

    pub fn sync_from_meta(
        &mut self,
        meta: &ArticleMeta,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<(String, Entity<InputState>)> {
        self.syncing = true;
        let title_val = meta.title.clone().unwrap_or_default();
        if self.title_input.read(cx).value().as_ref() != title_val {
            self.title_input.update(cx, |s, cx| s.set_value(title_val, window, cx));
        }

        let date_val = meta.date.clone().unwrap_or_default();
        if self.date_input.read(cx).value().as_ref() != date_val {
            self.date_input.update(cx, |s, cx| s.set_value(date_val.clone(), window, cx));
        }
        if let Some((y, m)) = parse_year_month_prefix(&date_val) {
            self.picker_year = y;
            self.picker_month = m;
        }

        self.tag_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.category_input.update(cx, |s, cx| s.set_value("", window, cx));

        self.extra_inputs.clear();
        for (key, val) in &meta.extra_fields {
            let input = cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(key.clone());
                state.set_value(val.clone(), window, cx);
                state
            });
            self.extra_inputs.push((key.clone(), input));
        }
        self.date_picker_open = false;
        self.syncing = false;
        self.extra_inputs.clone()
    }

    pub fn sync_title_and_date_if_changed(
        &mut self,
        meta: &ArticleMeta,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.syncing = true;
        let title_val = meta.title.clone().unwrap_or_default();
        if self.title_input.read(cx).value().as_ref() != title_val {
            self.title_input.update(cx, |s, cx| s.set_value(title_val, window, cx));
        }
        let date_val = meta.date.clone().unwrap_or_default();
        if self.date_input.read(cx).value().as_ref() != date_val {
            self.date_input.update(cx, |s, cx| s.set_value(date_val, window, cx));
        }
        self.syncing = false;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render<V: gpui_kit::Render>(
        &self,
        meta: &ArticleMeta,
        workspace_tags: &[String],
        workspace_categories: &[String],
        focus_mode: bool,
        palette: &ResolvedPalette,
        callbacks: FrontMatterCardCallbacks<V>,
        on_toggle_details: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_toggle_extra: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_toggle_date_picker: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_shift_picker_month: impl Fn(&mut V, i32, &mut Window, &mut Context<V>) + 'static,
        on_add_tag: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
        on_add_category: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> gpui_kit::AnyElement {
        let on_edits = std::rc::Rc::new(callbacks.on_edits);
        let on_toggle_source = std::rc::Rc::new(callbacks.on_toggle_source);
        let on_add_tag = std::rc::Rc::new(on_add_tag);
        let on_add_category = std::rc::Rc::new(on_add_category);
        let on_shift_picker_month = std::rc::Rc::new(on_shift_picker_month);

        let tag_query = self.tag_input.read(cx).value().trim().to_lowercase();
        let tag_suggestions: Vec<String> = workspace_tags
            .iter()
            .filter(|t| !meta.tags.iter().any(|existing| existing.eq_ignore_ascii_case(t)))
            .filter(|t| tag_query.is_empty() || t.to_lowercase().contains(&tag_query))
            .take(6)
            .cloned()
            .collect();

        let cat_query = self.category_input.read(cx).value().trim().to_lowercase();
        let cat_suggestions: Vec<String> = workspace_categories
            .iter()
            .filter(|c| !meta.categories.iter().any(|existing| existing.eq_ignore_ascii_case(c)))
            .filter(|c| cat_query.is_empty() || c.to_lowercase().contains(&cat_query))
            .take(6)
            .cloned()
            .collect();

        let current_tags = meta.tags.clone();
        let current_cats = meta.categories.clone();
        let is_draft = meta.draft;

        let inner = div()
            .w_full()
            .when(focus_mode, |el| el.max_w(px(680.0)).mx_auto())
            .px(px(32.0))
            .pt(px(18.0))
            .pb(px(12.0))
            .border_b_1()
            .border_color(palette.border.alpha(0.6))
            .flex()
            .flex_col()
            .gap(px(10.0))
            // Title row + actions
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(22.0))
                            .text_color(palette.text)
                            .child(
                                Input::new(&self.title_input)
                                    .id("fm-title-input")
                                    .aria_label("文章标题")
                                    .appearance(false),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id("fm-expand-toggle")
                                    .role(Role::Button)
                                    .test_support()
                                    .aria_label(if self.details_expanded {
                                        "收起详情"
                                    } else {
                                        "展开详情"
                                    })
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .text_size(px(12.0))
                                    .text_color(palette.text_muted)
                                    .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        on_toggle_details(this, window, cx);
                                    }))
                                    .child(if self.details_expanded { "收起" } else { "展开" }),
                            )
                            .child({
                                let on_toggle_source = on_toggle_source.clone();
                                div()
                                    .id("fm-toggle-source")
                                    .role(Role::Button)
                                    .test_support()
                                    .aria_label("源码")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .border_1()
                                    .border_color(palette.border)
                                    .text_size(px(12.0))
                                    .text_color(palette.text_muted)
                                    .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        on_toggle_source(this, window, cx);
                                    }))
                                    .child("源码")
                            }),
                    ),
            )
            // Expanded metadata rows
            .when(self.details_expanded, |col| {
                let on_edits_draft = on_edits.clone();
                let on_edits_today = on_edits.clone();
                let existing_date = meta.date.clone().unwrap_or_default();

                col.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        // Date & Draft row
                        .child(
                            div()
                                .w_full()
                                .relative()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .w(px(36.0))
                                                .text_color(palette.text_muted)
                                                .child("时间"),
                                        )
                                        .child(
                                            div()
                                                .w(px(180.0))
                                                .px(px(6.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(palette.bg_surface.alpha(0.6))
                                                .child(
                                                    Input::new(&self.date_input)
                                                        .id("fm-date-input")
                                                        .aria_label("发布日期")
                                                        .appearance(false),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("fm-date-picker-btn")
                                                .role(Role::Button)
                                                .test_support()
                                                .aria_label("选择日期")
                                                .cursor_pointer()
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .border_1()
                                                .border_color(palette.border)
                                                .text_color(palette.text_muted)
                                                .hover(|s| {
                                                    s.bg(palette.bg_hover).text_color(palette.text)
                                                })
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    on_toggle_date_picker(this, window, cx);
                                                }))
                                                .child("日历"),
                                        )
                                        .child(
                                            div()
                                                .id("fm-date-today-btn")
                                                .role(Role::Button)
                                                .test_support()
                                                .aria_label("今天")
                                                .cursor_pointer()
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .text_color(palette.accent)
                                                .hover(|s| s.bg(palette.bg_hover))
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    let today = today_formatted_like(&existing_date);
                                                    let edits = FrontMatterEdits {
                                                        date: Some(today),
                                                        ..Default::default()
                                                    };
                                                    on_edits_today(this, edits, window, cx);
                                                }))
                                                .child("今天"),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("fm-draft-switch")
                                        .role(Role::Switch)
                                        .test_support()
                                        .aria_label(if is_draft { "草稿" } else { "已发布" })
                                        .aria_selected(!is_draft)
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(if is_draft {
                                            palette.border
                                        } else {
                                            palette.accent
                                        })
                                        .bg(if is_draft {
                                            palette.bg_surface.alpha(0.6)
                                        } else {
                                            palette.selection
                                        })
                                        .text_color(if is_draft {
                                            palette.text_muted
                                        } else {
                                            palette.accent
                                        })
                                        .hover(|s| s.bg(palette.bg_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            let edits = FrontMatterEdits {
                                                draft: Some(!is_draft),
                                                ..Default::default()
                                            };
                                            on_edits_draft(this, edits, window, cx);
                                        }))
                                        .child(if is_draft { "草稿" } else { "已发布" }),
                                ),
                        )
                        // Inline calendar date picker popover
                        .when(self.date_picker_open, |d| {
                            let on_edits_cal = on_edits.clone();
                            let on_shift_prev = on_shift_picker_month.clone();
                            let on_shift_next = on_shift_picker_month.clone();
                            let days = days_in_month(self.picker_year, self.picker_month);
                            let year = self.picker_year;
                            let month = self.picker_month;
                            let time_suffix = extract_time_suffix(meta.date.as_deref());

                            d.child(
                                div()
                                    .id("fm-date-picker-popover")
                                    .test_support()
                                    .w(px(260.0))
                                    .p(px(10.0))
                                    .rounded(px(6.0))
                                    .bg(palette.bg_overlay)
                                    .border_1()
                                    .border_color(palette.border)
                                    .shadow(vec![BoxShadow {
                                        color: palette.shadow_overlay,
                                        offset: point(px(0.0), px(4.0)),
                                        blur_radius: px(12.0),
                                        spread_radius: px(0.0),
                                        inset: false,
                                    }])
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation();
                                    })
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .id("fm-cal-prev")
                                                    .test_support()
                                                    .cursor_pointer()
                                                    .px(px(6.0))
                                                    .py(px(2.0))
                                                    .rounded(px(3.0))
                                                    .hover(|s| s.bg(palette.bg_hover))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        on_shift_prev(this, -1, window, cx);
                                                    }))
                                                    .child("上月"),
                                            )
                                            .child(
                                                div()
                                                    .text_color(palette.text)
                                                    .child(format!("{year:04} 年 {month:02} 月")),
                                            )
                                            .child(
                                                div()
                                                    .id("fm-cal-next")
                                                    .test_support()
                                                    .cursor_pointer()
                                                    .px(px(6.0))
                                                    .py(px(2.0))
                                                    .rounded(px(3.0))
                                                    .hover(|s| s.bg(palette.bg_hover))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        on_shift_next(this, 1, window, cx);
                                                    }))
                                                    .child("下月"),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .flex_wrap()
                                            .gap(px(4.0))
                                            .children((1..=days).map(|day| {
                                                let on_edits_day = on_edits_cal.clone();
                                                let suffix = time_suffix.clone();
                                                div()
                                                    .id(("fm-cal-day", day as usize))
                                                    .test_support()
                                                    .w(px(28.0))
                                                    .py(px(3.0))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .rounded(px(3.0))
                                                    .cursor_pointer()
                                                    .text_color(palette.text)
                                                    .hover(|s| s.bg(palette.bg_hover))
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        let formatted = if suffix.is_empty() {
                                                            format!("{year:04}-{month:02}-{day:02}")
                                                        } else {
                                                            format!("{year:04}-{month:02}-{day:02}{suffix}")
                                                        };
                                                        on_edits_day(
                                                            this,
                                                            FrontMatterEdits {
                                                                date: Some(formatted),
                                                                ..Default::default()
                                                            },
                                                            window,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(format!("{day}"))
                                            })),
                                    ),
                            )
                        })
                        // Tags row
                        .child({
                            let on_add_tag_btn = on_add_tag.clone();
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .text_color(palette.text_muted)
                                        .child("标签"),
                                )
                                .children(current_tags.iter().enumerate().map(|(idx, tag)| {
                                    let on_edits_rm = on_edits.clone();
                                    let tags_after: Vec<String> = current_tags
                                        .iter()
                                        .enumerate()
                                        .filter(|(i, _)| *i != idx)
                                        .map(|(_, t)| t.clone())
                                        .collect();
                                    div()
                                        .id(("fm-tag-pill", idx))
                                        .test_support()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(palette.bg_surface)
                                        .border_1()
                                        .border_color(palette.border)
                                        .text_color(palette.text)
                                        .child(tag.clone())
                                        .child(
                                            div()
                                                .id(("fm-tag-remove", idx))
                                                .role(Role::Button)
                                                .test_support()
                                                .aria_label(format!("移除标签 {tag}"))
                                                .cursor_pointer()
                                                .text_color(palette.text_muted)
                                                .hover(|s| s.text_color(palette.accent))
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    on_edits_rm(
                                                        this,
                                                        FrontMatterEdits {
                                                            tags: Some(tags_after.clone()),
                                                            ..Default::default()
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child("x"),
                                        )
                                }))
                                .child(
                                    div()
                                        .w(px(110.0))
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(palette.bg_surface.alpha(0.5))
                                        .child(
                                            Input::new(&self.tag_input)
                                                .id("fm-tag-input")
                                                .aria_label("添加标签")
                                                .appearance(false),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("fm-tag-add-btn")
                                        .role(Role::Button)
                                        .test_support()
                                        .aria_label("添加标签按钮")
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(palette.border)
                                        .text_color(palette.text_muted)
                                        .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_add_tag_btn(this, String::new(), window, cx);
                                        }))
                                        .child("添加"),
                                )
                                .children(tag_suggestions.into_iter().enumerate().map(|(idx, sug)| {
                                    let on_add_sug = on_add_tag.clone();
                                    let label = sug.clone();
                                    div()
                                        .id(("fm-tag-suggest", idx))
                                        .role(Role::Button)
                                        .test_support()
                                        .aria_label(format!("建议标签 {label}"))
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(palette.border.alpha(0.6))
                                        .text_color(palette.text_muted)
                                        .hover(|s| {
                                            s.bg(palette.bg_hover).text_color(palette.accent)
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_add_sug(this, sug.clone(), window, cx);
                                        }))
                                        .child(format!("+ {label}"))
                                }))
                        })
                        // Categories row
                        .child({
                            let on_add_cat_btn = on_add_category.clone();
                            div()
                                .w_full()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .w(px(36.0))
                                        .text_color(palette.text_muted)
                                        .child("分类"),
                                )
                                .children(current_cats.iter().enumerate().map(|(idx, cat)| {
                                    let on_edits_rm = on_edits.clone();
                                    let cats_after: Vec<String> = current_cats
                                        .iter()
                                        .enumerate()
                                        .filter(|(i, _)| *i != idx)
                                        .map(|(_, c)| c.clone())
                                        .collect();
                                    div()
                                        .id(("fm-cat-pill", idx))
                                        .test_support()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(4.0))
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(palette.bg_surface)
                                        .border_1()
                                        .border_color(palette.border)
                                        .text_color(palette.text)
                                        .child(cat.clone())
                                        .child(
                                            div()
                                                .id(("fm-cat-remove", idx))
                                                .role(Role::Button)
                                                .test_support()
                                                .aria_label(format!("移除分类 {cat}"))
                                                .cursor_pointer()
                                                .text_color(palette.text_muted)
                                                .hover(|s| s.text_color(palette.accent))
                                                .on_click(cx.listener(move |this, _, window, cx| {
                                                    on_edits_rm(
                                                        this,
                                                        FrontMatterEdits {
                                                            categories: Some(cats_after.clone()),
                                                            ..Default::default()
                                                        },
                                                        window,
                                                        cx,
                                                    );
                                                }))
                                                .child("x"),
                                        )
                                }))
                                .child(
                                    div()
                                        .w(px(110.0))
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(palette.bg_surface.alpha(0.5))
                                        .child(
                                            Input::new(&self.category_input)
                                                .id("fm-cat-input")
                                                .aria_label("添加分类")
                                                .appearance(false),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("fm-cat-add-btn")
                                        .role(Role::Button)
                                        .test_support()
                                        .aria_label("添加分类按钮")
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(palette.border)
                                        .text_color(palette.text_muted)
                                        .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_add_cat_btn(this, String::new(), window, cx);
                                        }))
                                        .child("添加"),
                                )
                                .children(cat_suggestions.into_iter().enumerate().map(|(idx, sug)| {
                                    let on_add_sug = on_add_category.clone();
                                    let label = sug.clone();
                                    div()
                                        .id(("fm-cat-suggest", idx))
                                        .role(Role::Button)
                                        .test_support()
                                        .aria_label(format!("建议分类 {label}"))
                                        .cursor_pointer()
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(palette.border.alpha(0.6))
                                        .text_color(palette.text_muted)
                                        .hover(|s| {
                                            s.bg(palette.bg_hover).text_color(palette.accent)
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_add_sug(this, sug.clone(), window, cx);
                                        }))
                                        .child(format!("+ {label}"))
                                }))
                        })
                        // Collapsible extra fields
                        .when(!self.extra_inputs.is_empty(), |d| {
                            let label = if self.extra_expanded {
                                format!("收起更多字段 ({})", self.extra_inputs.len())
                            } else {
                                format!("更多字段 ({})", self.extra_inputs.len())
                            };
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("fm-more-fields-toggle")
                                            .role(Role::Button)
                                            .test_support()
                                            .aria_label("更多字段")
                                            .cursor_pointer()
                                            .self_start()
                                            .px(px(6.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .text_color(palette.text_muted)
                                            .hover(|s| {
                                                s.bg(palette.bg_hover).text_color(palette.text)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                on_toggle_extra(this, window, cx);
                                            }))
                                            .child(label),
                                    )
                                    .when(self.extra_expanded, |list| {
                                        list.children(self.extra_inputs.iter().enumerate().map(
                                            |(idx, (key, state))| {
                                                div()
                                                    .id(("fm-extra-row", idx))
                                                    .test_support()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(
                                                        div()
                                                            .w(px(90.0))
                                                            .text_color(palette.text_muted)
                                                            .child(key.clone()),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .px(px(6.0))
                                                            .py(px(2.0))
                                                            .rounded(px(4.0))
                                                            .bg(palette.bg_surface.alpha(0.5))
                                                            .child(
                                                                Input::new(state)
                                                                    .id(("fm-extra-input", idx))
                                                                    .aria_label(SharedString::from(
                                                                        key.clone(),
                                                                    ))
                                                                    .appearance(false),
                                                            ),
                                                    )
                                            },
                                        ))
                                    }),
                            )
                        }),
                )
            });

        div()
            .id("front-matter-card")
            .test_support()
            .w_full()
            .bg(palette.bg_editor)
            .child(inner)
            .into_any_element()
    }
}

fn parse_year_month_prefix(date_str: &str) -> Option<(i16, i8)> {
    let trimmed = date_str.trim();
    if trimmed.len() < 7 {
        return None;
    }
    let y: i16 = trimmed.get(0..4)?.parse().ok()?;
    let m: i8 = trimmed.get(5..7)?.parse().ok()?;
    if (1..=12).contains(&m) {
        Some((y, m))
    } else {
        None
    }
}

fn days_in_month(year: i16, month: i8) -> i8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 30,
    }
}

fn extract_time_suffix(date_opt: Option<&str>) -> String {
    let Some(raw) = date_opt.map(str::trim) else {
        return String::new();
    };
    // `get` instead of indexing: a date such as "2024年5月17日" has no character boundary at
    // byte 10.
    raw.get(10..).map(str::to_string).unwrap_or_default()
}

fn today_formatted_like(existing: &str) -> String {
    let now = ZonedDateTime::now();
    let trimmed = existing.trim();
    if trimmed.len() >= 19 && trimmed.as_bytes().get(10) == Some(&b'T') {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
            now.year(),
            now.month(),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        )
    } else if trimmed.len() >= 19 && trimmed.as_bytes().get(10) == Some(&b' ') {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            now.year(),
            now.month(),
            now.day(),
            now.hour(),
            now.minute(),
            now.second()
        )
    } else {
        format!("{:04}-{:02}-{:02}", now.year(), now.month(), now.day())
    }
}
