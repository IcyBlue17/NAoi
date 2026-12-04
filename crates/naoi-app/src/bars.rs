use gpui_kit::{
    BoxShadow, Context, Entity, ExternalPaths, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    component::input::{Input, InputState},
    div, point, prelude::FluentBuilder, px, relative,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use naoi_editor::FindReplaceState;
use naoi_md::HeadingOutline;
use naoi_store::{
    ArticleEntry, DraftFilter, StorageMode, TimelineSection, VersionEntry, VersionKind,
};
use naoi_theme::ResolvedPalette;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RightSidebarTab {
    #[default]
    Versions,
    S3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum S3ItemStatus {
    Uploading {
        percent: u8,
    },
    Uploaded {
        url: String,
        object_key: String,
        deduplicated: bool,
    },
    Failed {
        queue_id: Option<String>,
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct S3PanelItem {
    pub id: String,
    pub token: String,
    pub file_name: String,
    pub article_rel: Option<String>,
    pub source_path: Option<PathBuf>,
    pub seq: u64,
    pub created_epoch_secs: i64,
    pub status: S3ItemStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArticleRemoteImage {
    pub alt_or_name: String,
    pub src: String,
    pub byte_offset: usize,
}

pub struct RightSidebarS3Data<'a> {
    pub s3_configured: bool,
    pub items: &'a [S3PanelItem],
    pub article_images: &'a [ArticleRemoteImage],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ArticleSortMode {
    #[default]
    PublishTime,
    ModifiedTime,
}

impl ArticleSortMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::PublishTime => "发布时间",
            Self::ModifiedTime => "最近修改",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalConflict {
    pub rel_path: String,
    pub new_disk_content: String,
}

#[derive(Debug, Clone)]
pub struct DisplayMonthSection {
    pub label: String,
    pub articles: Vec<ArticleEntry>,
}

pub fn render_conflict_bar<V: gpui_kit::Render>(
    palette: &ResolvedPalette,
    on_reload: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_keep_local: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> gpui_kit::AnyElement {
    div()
        .id("conflict-bar")
        .test_support()
        .w_full()
        .px(px(14.0))
        .py(px(7.0))
        .bg(palette.bg_overlay)
        .border_b_1()
        .border_color(palette.alert_warning)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .text_size(px(12.0))
        .child(
            div()
                .id("conflict-bar-label")
                .test_support()
                .aria_label("外部已修改")
                .text_color(palette.text)
                .child("外部已修改"),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("conflict-reload-btn")
                        .role(Role::Button)
                        .test_support()
                        .aria_label("重新加载")
                        .cursor_pointer()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(palette.accent)
                        .text_color(palette.bg_editor)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_reload(this, window, cx);
                        }))
                        .child("重新加载"),
                )
                .child(
                    div()
                        .id("conflict-keep-btn")
                        .role(Role::Button)
                        .test_support()
                        .aria_label("保留本地")
                        .cursor_pointer()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.bg_surface)
                        .text_color(palette.text)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_keep_local(this, window, cx);
                        }))
                        .child("保留本地"),
                ),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub fn render_find_replace_bar<V: gpui_kit::Render>(
    find_query_input: &Entity<InputState>,
    find_replace_input: &Entity<InputState>,
    find_state: &FindReplaceState,
    palette: &ResolvedPalette,
    on_prev: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_next: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_replace: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_replace_all: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_toggle_case: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> gpui_kit::AnyElement {
    let match_label = if find_state.matches.is_empty() {
        "0 处匹配".to_string()
    } else {
        let cur = find_state.active_match.map_or(1, |i| i + 1);
        format!("{cur}/{}", find_state.matches.len())
    };

    div()
        .id("find-replace-bar")
        .test_support()
        .key_context("NaoiFindBar")
        .w_full()
        .px(px(14.0))
        .py(px(8.0))
        .bg(palette.bg_surface)
        .border_b_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .text_size(px(12.0))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(190.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(palette.bg_editor)
                        .border_1()
                        .border_color(palette.border)
                        .child(
                            Input::new(find_query_input)
                                .id("find-query-input")
                                .aria_label("查找")
                                .appearance(false),
                        ),
                )
                .child(
                    div()
                        .id("find-match-count")
                        .test_support()
                        .aria_label(match_label.clone())
                        .px(px(4.0))
                        .text_color(palette.text_muted)
                        .child(match_label),
                )
                .child(small_btn("find-prev-btn", "上一个", palette, on_prev, cx))
                .child(small_btn("find-next-btn", "下一个", palette, on_next, cx))
                .child(
                    div()
                        .id("find-case-btn")
                        .role(Role::Button)
                        .test_support()
                        .aria_label("区分大小写")
                        .aria_selected(find_state.case_sensitive)
                        .cursor_pointer()
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(if find_state.case_sensitive {
                            palette.accent
                        } else {
                            palette.border
                        })
                        .bg(if find_state.case_sensitive {
                            palette.selection
                        } else {
                            palette.bg_editor
                        })
                        .text_color(if find_state.case_sensitive {
                            palette.accent
                        } else {
                            palette.text_muted
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_toggle_case(this, window, cx);
                        }))
                        .child("区分大小写"),
                )
                .child(small_btn("find-close-btn", "关闭", palette, on_close, cx)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(190.0))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .bg(palette.bg_editor)
                        .border_1()
                        .border_color(palette.border)
                        .child(
                            Input::new(find_replace_input)
                                .id("find-replace-input")
                                .aria_label("替换")
                                .appearance(false),
                        ),
                )
                .child(small_btn("find-replace-btn", "替换", palette, on_replace, cx))
                .child(small_btn(
                    "find-replace-all-btn",
                    "全部替换",
                    palette,
                    on_replace_all,
                    cx,
                )),
        )
        .into_any_element()
}

pub fn render_outline_popover<V: gpui_kit::Render>(
    headings: &[HeadingOutline],
    palette: &ResolvedPalette,
    on_jump: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
    on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> gpui_kit::AnyElement {
    let on_jump = Rc::new(on_jump);

    div()
        .id("outline-popover")
        .test_support()
        .absolute()
        .top(px(12.0))
        .left(px(14.0))
        .w(px(230.0))
        .max_h(px(360.0))
        .bg(palette.bg_overlay)
        .border_1()
        .border_color(palette.border)
        .rounded(px(6.0))
        .shadow(vec![BoxShadow {
            color: palette.shadow_overlay,
            offset: point(px(0.0), px(6.0)),
            blur_radius: px(16.0),
            spread_radius: px(0.0),
            inset: false,
        }])
        .overflow_hidden()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(
            div()
                .px(px(10.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .text_size(px(12.0))
                .child(div().text_color(palette.text).child("大纲"))
                .child(
                    div()
                        .id("outline-close-btn")
                        .role(Role::Button)
                        .test_support()
                        .aria_label("关闭大纲")
                        .cursor_pointer()
                        .text_color(palette.text_muted)
                        .hover(|s| s.text_color(palette.text))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_close(this, window, cx);
                        }))
                        .child("x"),
                ),
        )
        .child(
            div()
                .id("outline-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .py(px(4.0))
                .when(headings.is_empty(), |el| {
                    el.child(
                        div()
                            .id("outline-empty")
                            .test_support()
                            .px(px(10.0))
                            .py(px(10.0))
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child("暂无标题"),
                    )
                })
                .children(headings.iter().enumerate().map(|(idx, h)| {
                    let offset = h.byte_offset;
                    let indent = (h.level.saturating_sub(1) as f32) * 12.0;
                    let on_jump = on_jump.clone();
                    div()
                        .id(("outline-item", idx))
                        .role(Role::Button)
                        .test_support()
                        .aria_label(h.title.clone())
                        .cursor_pointer()
                        .pl(px(10.0 + indent))
                        .pr(px(10.0))
                        .py(px(4.0))
                        .text_size(px(12.0))
                        .text_color(palette.text)
                        .hover(|s| s.bg(palette.bg_hover).text_color(palette.accent))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_jump(this, offset, window, cx);
                        }))
                        .child(h.title.clone())
                })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub fn render_left_sidebar_opened<V: gpui_kit::Render>(
    draft_filter: DraftFilter,
    selected_tag: Option<&str>,
    all_tags: &[String],
    sort_mode: ArticleSortMode,
    groups: &[DisplayMonthSection],
    active_rel_path: Option<&str>,
    palette: &ResolvedPalette,
    on_new_article: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_open_folder: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_set_filter: impl Fn(&mut V, DraftFilter, &mut Window, &mut Context<V>) + 'static,
    on_toggle_sort: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    on_set_tag: impl Fn(&mut V, Option<String>, &mut Window, &mut Context<V>) + 'static,
    on_select_article: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let on_set_filter = Rc::new(on_set_filter);
    let on_set_tag = Rc::new(on_set_tag);
    let on_select_article = Rc::new(on_select_article);

    let mut flat_idx = 0usize;
    let mut list_children = Vec::new();
    for (g_idx, group) in groups.iter().enumerate() {
        list_children.push(
            div()
                .id(("month-group", g_idx))
                .test_support()
                .aria_label(group.label.clone())
                .px(px(12.0))
                .pt(px(10.0))
                .pb(px(4.0))
                .text_size(px(11.0))
                .text_color(palette.text_muted)
                .child(group.label.clone())
                .into_any_element(),
        );

        for entry in &group.articles {
            let idx = flat_idx;
            flat_idx += 1;
            let is_active = active_rel_path == Some(entry.rel_path.as_str());
            let rel = entry.rel_path.clone();
            let on_sel = on_select_article.clone();
            let date_text = format_entry_date(entry, sort_mode);
            let date_color = if entry.has_inferred_date() || sort_mode == ArticleSortMode::ModifiedTime
            {
                palette.text_muted
            } else {
                palette.text.alpha(0.75)
            };

            list_children.push(
                div()
                    .id(("article-item", idx))
                    .role(Role::ListBoxOption)
                    .test_support()
                    .aria_label(entry.title.clone())
                    .aria_selected(is_active)
                    .cursor_pointer()
                    .px(px(12.0))
                    .py(px(6.0))
                    .when(is_active, |el| el.bg(palette.selection))
                    .hover(|s| s.bg(palette.bg_hover))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        on_sel(this, rel.clone(), window, cx);
                    }))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.0))
                                    .text_color(if is_active {
                                        palette.accent
                                    } else {
                                        palette.text
                                    })
                                    .child(entry.title.clone()),
                            )
                            .when(entry.draft, |el| {
                                el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(palette.text_muted)
                                        .flex_shrink_0()
                                        .child("草稿"),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id(("article-date", idx))
                            .test_support()
                            .aria_label(date_text.clone())
                            .text_size(px(11.0))
                            .text_color(date_color)
                            .child(date_text),
                    )
                    .into_any_element(),
            );
        }
    }

    div()
        .w(px(220.0))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(palette.bg_surface)
        .border_r_1()
        .border_color(palette.border)
        // Header row
        .child(
            div()
                .px(px(12.0))
                .py(px(8.0))
                .border_b_1()
                .border_color(palette.border)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .id("left-sidebar-header")
                        .test_support()
                        .aria_label("文章")
                        .text_color(palette.text)
                        .child("文章"),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id("new-article-button")
                                .role(Role::Button)
                                .test_support()
                                .aria_label("新建文章")
                                .cursor_pointer()
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .border_1()
                                .border_color(palette.border)
                                .bg(palette.bg_editor)
                                .text_size(px(11.0))
                                .text_color(palette.text)
                                .hover(|s| s.bg(palette.bg_hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    on_new_article(this, window, cx);
                                }))
                                .child("新建文章"),
                        )
                        .child(
                            div()
                                .id("open-folder-button")
                                .role(Role::Button)
                                .test_support()
                                .aria_label("打开文件夹")
                                .cursor_pointer()
                                .px(px(5.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    on_open_folder(this, window, cx);
                                }))
                                .child("目录"),
                        ),
                ),
        )
        // Filter tabs + sort toggle
        .child(
            div()
                .px(px(10.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(palette.border.alpha(0.7))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .text_size(px(11.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child({
                            let f = on_set_filter.clone();
                            filter_tab(
                                "filter-tab-all",
                                "全部",
                                draft_filter == DraftFilter::All,
                                palette,
                                move |this, window, cx| {
                                    f(this, DraftFilter::All, window, cx);
                                },
                                cx,
                            )
                        })
                        .child({
                            let f = on_set_filter.clone();
                            filter_tab(
                                "filter-tab-published",
                                "已发布",
                                draft_filter == DraftFilter::Published,
                                palette,
                                move |this, window, cx| {
                                    f(this, DraftFilter::Published, window, cx);
                                },
                                cx,
                            )
                        })
                        .child({
                            let f = on_set_filter.clone();
                            filter_tab(
                                "filter-tab-draft",
                                "草稿",
                                draft_filter == DraftFilter::Draft,
                                palette,
                                move |this, window, cx| {
                                    f(this, DraftFilter::Draft, window, cx);
                                },
                                cx,
                            )
                        }),
                )
                .child(
                    div()
                        .id("sort-mode-toggle")
                        .role(Role::Button)
                        .test_support()
                        .aria_label(sort_mode.label())
                        .cursor_pointer()
                        .px(px(5.0))
                        .py(px(2.0))
                        .rounded(px(3.0))
                        .text_color(palette.text_muted)
                        .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_toggle_sort(this, window, cx);
                        }))
                        .child(sort_mode.label()),
                ),
        )
        // Tag filter chips
        .when(!all_tags.is_empty(), |col| {
            let f_all = on_set_tag.clone();
            col.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .border_b_1()
                    .border_color(palette.border.alpha(0.6))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(4.0))
                    .text_size(px(11.0))
                    .child(
                        div()
                            .id("tag-chip-all")
                            .role(Role::Button)
                            .test_support()
                            .aria_label("全部标签")
                            .aria_selected(selected_tag.is_none())
                            .cursor_pointer()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(3.0))
                            .bg(if selected_tag.is_none() {
                                palette.selection
                            } else {
                                palette.bg_editor.alpha(0.6)
                            })
                            .text_color(if selected_tag.is_none() {
                                palette.accent
                            } else {
                                palette.text_muted
                            })
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                f_all(this, None, window, cx);
                            }))
                            .child("全部标签"),
                    )
                    .children(all_tags.iter().enumerate().map(|(idx, tag)| {
                        let f_tag = on_set_tag.clone();
                        let active = selected_tag == Some(tag.as_str());
                        let tag_owned = tag.clone();
                        div()
                            .id(("tag-chip", idx))
                            .role(Role::Button)
                            .test_support()
                            .aria_label(tag.clone())
                            .aria_selected(active)
                            .cursor_pointer()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(3.0))
                            .bg(if active {
                                palette.selection
                            } else {
                                palette.bg_editor.alpha(0.6)
                            })
                            .text_color(if active {
                                palette.accent
                            } else {
                                palette.text_muted
                            })
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let next = if active { None } else { Some(tag_owned.clone()) };
                                f_tag(this, next, window, cx);
                            }))
                            .child(tag.clone())
                    })),
            )
        })
        // Scrollable article list
        .child(
            div()
                .id("article-list-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .when(list_children.is_empty(), |el| {
                    el.child(
                        div()
                            .id("article-list-empty")
                            .test_support()
                            .aria_label("暂无文章")
                            .px(px(12.0))
                            .py(px(16.0))
                            .text_color(palette.text_muted)
                            .child("暂无文章"),
                    )
                })
                .children(list_children),
        )
}

pub type ActionCb<V> = Box<dyn Fn(&mut V, &mut Window, &mut Context<V>)>;
pub type ArgCb<V, A> = Box<dyn Fn(&mut V, A, &mut Window, &mut Context<V>)>;

pub struct RightSidebarCallbacks<V> {
    pub on_select_tab: ArgCb<V, RightSidebarTab>,
    pub on_open_tag_prompt: ActionCb<V>,
    pub on_confirm_tag: ActionCb<V>,
    pub on_cancel_prompts: ActionCb<V>,
    pub on_open_git_prompt: ActionCb<V>,
    pub on_confirm_git: ActionCb<V>,
    pub on_preview_version: ArgCb<V, VersionEntry>,
    pub on_restore_version: ActionCb<V>,
    pub on_exit_diff: ActionCb<V>,
    pub on_open_s3_settings: ActionCb<V>,
    pub on_pick_s3_upload: ActionCb<V>,
    pub on_drop_s3_paths: ArgCb<V, Vec<PathBuf>>,
    pub on_retry_all_s3: ActionCb<V>,
    pub on_insert_s3_item: ArgCb<V, usize>,
    pub on_copy_url: ArgCb<V, String>,
    pub on_retry_s3_item: ArgCb<V, usize>,
    pub on_remove_s3_item: ArgCb<V, usize>,
    pub on_jump_to_image: ArgCb<V, usize>,
}

struct S3BodyCallbacks<V> {
    on_open_s3_settings: Rc<ActionCb<V>>,
    on_pick_s3_upload: ActionCb<V>,
    on_drop_s3_paths: ArgCb<V, Vec<PathBuf>>,
    on_retry_all_s3: ActionCb<V>,
    on_insert_s3_item: ArgCb<V, usize>,
    on_copy_url: ArgCb<V, String>,
    on_retry_s3_item: ArgCb<V, usize>,
    on_remove_s3_item: ArgCb<V, usize>,
    on_jump_to_image: ArgCb<V, usize>,
}

#[allow(clippy::too_many_arguments)]
pub fn render_right_sidebar_content<V: gpui_kit::Render>(
    active_tab: RightSidebarTab,
    has_active_article: bool,
    storage_mode: Option<StorageMode>,
    timeline_sections: &[TimelineSection],
    previewing_version_id: Option<&str>,
    version_diff_active: bool,
    tag_prompt_open: bool,
    tag_name_input: &Entity<InputState>,
    git_prompt_open: bool,
    git_commit_input: &Entity<InputState>,
    prompt_error: Option<&str>,
    s3_data: RightSidebarS3Data<'_>,
    palette: &ResolvedPalette,
    callbacks: RightSidebarCallbacks<V>,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let is_git_repo = storage_mode == Some(StorageMode::GitRepo);
    let on_select_tab_1 = Rc::new(callbacks.on_select_tab);
    let on_select_tab_2 = on_select_tab_1.clone();
    let on_open_tag_prompt = callbacks.on_open_tag_prompt;
    let on_confirm_tag = callbacks.on_confirm_tag;
    let on_cancel_1 = Rc::new(callbacks.on_cancel_prompts);
    let on_cancel_2 = on_cancel_1.clone();
    let on_open_git_prompt = callbacks.on_open_git_prompt;
    let on_confirm_git = callbacks.on_confirm_git;
    let on_preview = Rc::new(callbacks.on_preview_version);
    let on_restore_version = callbacks.on_restore_version;
    let on_exit_diff = callbacks.on_exit_diff;
    let on_open_s3_settings_1 = Rc::new(callbacks.on_open_s3_settings);
    let on_open_s3_settings_2 = on_open_s3_settings_1.clone();

    let mut flat_idx = 0usize;
    let mut section_elements = Vec::new();
    if active_tab == RightSidebarTab::Versions {
        for (sec_idx, section) in timeline_sections.iter().enumerate() {
            section_elements.push(
                div()
                    .id(("timeline-group", sec_idx))
                    .test_support()
                    .aria_label(section.label)
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(4.0))
                    .text_size(px(11.0))
                    .text_color(palette.text_muted)
                    .child(section.label)
                    .into_any_element(),
            );

            for entry in &section.entries {
                let idx = flat_idx;
                flat_idx += 1;
                let is_selected = previewing_version_id == Some(entry.version_id.as_str());
                let badge = entry.kind.label();
                let title_str = entry
                    .tag_name
                    .as_deref()
                    .unwrap_or(entry.message.as_str())
                    .to_string();
                let time_str = format_timeline_time(entry.timestamp_secs);
                let entry_clone = entry.clone();
                let on_prev = on_preview.clone();

                let shape = match entry.kind {
                    VersionKind::Auto => div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(palette.text_muted)
                        .flex_shrink_0(),
                    VersionKind::Tagged => div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(4.0))
                        .bg(palette.accent)
                        .flex_shrink_0(),
                    VersionKind::Commit => div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(1.0))
                        .bg(palette.diff_added)
                        .flex_shrink_0(),
                };

                let (badge_bg, badge_fg) = match entry.kind {
                    VersionKind::Auto => (palette.bg_editor, palette.text_muted),
                    VersionKind::Tagged => (palette.selection, palette.accent),
                    VersionKind::Commit => (palette.diff_added.alpha(0.18), palette.diff_added),
                };

                section_elements.push(
                    div()
                        .id(("version-item", idx))
                        .role(Role::ListBoxOption)
                        .test_support()
                        .aria_label(format!("{badge} {title_str}"))
                        .aria_selected(is_selected)
                        .cursor_pointer()
                        .px(px(12.0))
                        .py(px(6.0))
                        .when(is_selected, |el| el.bg(palette.selection))
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_prev(this, entry_clone.clone(), window, cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(shape)
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_size(px(12.0))
                                                .text_color(if is_selected {
                                                    palette.accent
                                                } else {
                                                    palette.text
                                                })
                                                .child(title_str),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(("version-badge", idx))
                                        .test_support()
                                        .aria_label(badge)
                                        .px(px(5.0))
                                        .py(px(1.0))
                                        .rounded(px(3.0))
                                        .bg(badge_bg)
                                        .text_size(px(10.0))
                                        .text_color(badge_fg)
                                        .flex_shrink_0()
                                        .child(badge),
                                ),
                        )
                        .child(
                            div()
                                .pl(px(13.0))
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .child(time_str),
                        )
                        .into_any_element(),
                );
            }
        }
    }

    let s3_body = if active_tab == RightSidebarTab::S3 {
        Some(render_s3_tab_body(
            s3_data,
            palette,
            S3BodyCallbacks {
                on_open_s3_settings: on_open_s3_settings_2,
                on_pick_s3_upload: callbacks.on_pick_s3_upload,
                on_drop_s3_paths: callbacks.on_drop_s3_paths,
                on_retry_all_s3: callbacks.on_retry_all_s3,
                on_insert_s3_item: callbacks.on_insert_s3_item,
                on_copy_url: callbacks.on_copy_url,
                on_retry_s3_item: callbacks.on_retry_s3_item,
                on_remove_s3_item: callbacks.on_remove_s3_item,
                on_jump_to_image: callbacks.on_jump_to_image,
            },
            cx,
        ))
    } else {
        None
    };

    div()
        .w(px(220.0))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(palette.bg_surface)
        .border_l_1()
        .border_color(palette.border)
        // Header with tabs and contextual action button(s)
        .child(
            div()
                .px(px(10.0))
                .py(px(7.0))
                .border_b_1()
                .border_color(palette.border)
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .flex_shrink_0()
                        .child(right_tab_btn(
                            "right-sidebar-header",
                            "版本",
                            active_tab == RightSidebarTab::Versions,
                            palette,
                            move |this, window, cx| {
                                on_select_tab_1(this, RightSidebarTab::Versions, window, cx);
                            },
                            cx,
                        ))
                        .child(right_tab_btn(
                            "right-tab-s3",
                            "图床",
                            active_tab == RightSidebarTab::S3,
                            palette,
                            move |this, window, cx| {
                                on_select_tab_2(this, RightSidebarTab::S3, window, cx);
                            },
                            cx,
                        )),
                )
                .when(
                    active_tab == RightSidebarTab::Versions && has_active_article,
                    |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .justify_end()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("tag-version-button")
                                        .role(Role::Button)
                                        .test_support()
                                        .aria_label("标记版本")
                                        .cursor_pointer()
                                        .px(px(5.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .border_1()
                                        .border_color(palette.border)
                                        .bg(palette.bg_editor)
                                        .text_size(px(10.5))
                                        .text_color(palette.text)
                                        .hover(|s| s.bg(palette.bg_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_open_tag_prompt(this, window, cx);
                                        }))
                                        .child("标记版本"),
                                )
                                .when(is_git_repo, |actions| {
                                    actions.child(
                                        div()
                                            .id("git-commit-button")
                                            .role(Role::Button)
                                            .test_support()
                                            .aria_label("提交到 git")
                                            .cursor_pointer()
                                            .px(px(5.0))
                                            .py(px(2.0))
                                            .rounded(px(4.0))
                                            .border_1()
                                            .border_color(palette.border)
                                            .bg(palette.bg_editor)
                                            .text_size(px(10.5))
                                            .text_color(palette.text_muted)
                                            .hover(|s| {
                                                s.bg(palette.bg_hover).text_color(palette.text)
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                on_open_git_prompt(this, window, cx);
                                            }))
                                            .child("提交到 git"),
                                    )
                                }),
                        )
                    },
                )
                .when(active_tab == RightSidebarTab::S3, |row| {
                    row.child(
                        div()
                            .id("s3-open-settings-btn")
                            .role(Role::Button)
                            .test_support()
                            .aria_label("配置 S3")
                            .cursor_pointer()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.bg_editor)
                            .text_size(px(11.0))
                            .text_color(palette.text)
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                on_open_s3_settings_1(this, window, cx);
                            }))
                            .child("配置 S3"),
                    )
                }),
        )
        .when(active_tab == RightSidebarTab::Versions, |sidebar| {
            sidebar
                // Tag version inline prompt
                .when(tag_prompt_open, |col| {
                    col.child(
                        div()
                            .id("tag-prompt-box")
                            .test_support()
                            .key_context("NaoiInlinePrompt")
                            .px(px(10.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(palette.border)
                            .bg(palette.bg_overlay)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(palette.bg_editor)
                                    .border_1()
                                    .border_color(palette.border)
                                    .child(
                                        Input::new(tag_name_input)
                                            .id("tag-name-input")
                                            .aria_label("版本名称")
                                            .appearance(false),
                                    ),
                            )
                            .when_some(prompt_error.map(ToOwned::to_owned), |box_el, err| {
                                box_el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(palette.alert_caution)
                                        .child(err),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("tag-confirm-btn")
                                            .role(Role::Button)
                                            .test_support()
                                            .aria_label("确认标记")
                                            .cursor_pointer()
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded(px(4.0))
                                            .bg(palette.accent)
                                            .text_color(palette.bg_editor)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                on_confirm_tag(this, window, cx);
                                            }))
                                            .child("确认"),
                                    )
                                    .child(small_btn(
                                        "tag-cancel-btn",
                                        "取消",
                                        palette,
                                        move |this, window, cx| {
                                            on_cancel_1(this, window, cx);
                                        },
                                        cx,
                                    )),
                            ),
                    )
                })
                // Git commit inline prompt
                .when(git_prompt_open, |col| {
                    col.child(
                        div()
                            .id("git-commit-box")
                            .test_support()
                            .key_context("NaoiInlinePrompt")
                            .px(px(10.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(palette.border)
                            .bg(palette.bg_overlay)
                            .flex()
                            .flex_col()
                            .gap(px(6.0))
                            .text_size(px(12.0))
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(palette.bg_editor)
                                    .border_1()
                                    .border_color(palette.border)
                                    .child(
                                        Input::new(git_commit_input)
                                            .id("git-commit-input")
                                            .aria_label("提交说明")
                                            .appearance(false),
                                    ),
                            )
                            .when_some(prompt_error.map(ToOwned::to_owned), |box_el, err| {
                                box_el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(palette.alert_caution)
                                        .child(err),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("git-commit-confirm-btn")
                                            .role(Role::Button)
                                            .test_support()
                                            .aria_label("确认提交")
                                            .cursor_pointer()
                                            .px(px(8.0))
                                            .py(px(3.0))
                                            .rounded(px(4.0))
                                            .bg(palette.accent)
                                            .text_color(palette.bg_editor)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                on_confirm_git(this, window, cx);
                                            }))
                                            .child("提交"),
                                    )
                                    .child(small_btn(
                                        "git-commit-cancel-btn",
                                        "取消",
                                        palette,
                                        move |this, window, cx| {
                                            on_cancel_2(this, window, cx);
                                        },
                                        cx,
                                    )),
                            ),
                    )
                })
                // Restore bar when previewing a version diff
                .when(version_diff_active && previewing_version_id.is_some(), |col| {
                    col.child(
                        div()
                            .id("version-diff-actions")
                            .test_support()
                            .px(px(10.0))
                            .py(px(7.0))
                            .border_b_1()
                            .border_color(palette.border)
                            .bg(palette.bg_overlay)
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(6.0))
                            .text_size(px(11.0))
                            .child(
                                div()
                                    .id("restore-version-button")
                                    .role(Role::Button)
                                    .test_support()
                                    .aria_label("恢复此版本")
                                    .cursor_pointer()
                                    .px(px(8.0))
                                    .py(px(3.0))
                                    .rounded(px(4.0))
                                    .bg(palette.accent)
                                    .text_color(palette.bg_editor)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        on_restore_version(this, window, cx);
                                    }))
                                    .child("恢复此版本"),
                            )
                            .child(small_btn(
                                "exit-diff-button",
                                "退出对比",
                                palette,
                                move |this, window, cx| {
                                    on_exit_diff(this, window, cx);
                                },
                                cx,
                            )),
                    )
                })
                // Timeline list or empty state
                .child(
                    div()
                        .id("version-timeline-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .pb(px(12.0))
                        .when(section_elements.is_empty(), |el| {
                            el.child(
                                div()
                                    .id("right-sidebar-empty")
                                    .test_support()
                                    .aria_label("暂无版本")
                                    .px(px(12.0))
                                    .py(px(16.0))
                                    .text_color(palette.text_muted)
                                    .child("暂无版本"),
                            )
                        })
                        .children(section_elements),
                )
        })
        .when_some(s3_body, |sidebar, body| sidebar.child(body))
}

fn render_s3_tab_body<V: gpui_kit::Render>(
    s3_data: RightSidebarS3Data<'_>,
    palette: &ResolvedPalette,
    callbacks: S3BodyCallbacks<V>,
    cx: &mut Context<V>,
) -> gpui_kit::AnyElement {
    let has_retryable = s3_data
        .items
        .iter()
        .any(|item| matches!(item.status, S3ItemStatus::Failed { .. }));

    let on_open_s3_settings = callbacks.on_open_s3_settings;
    let on_pick_s3_upload = callbacks.on_pick_s3_upload;
    let on_drop_s3_paths = callbacks.on_drop_s3_paths;
    let on_retry_all_s3 = callbacks.on_retry_all_s3;
    let on_insert = Rc::new(callbacks.on_insert_s3_item);
    let on_copy = Rc::new(callbacks.on_copy_url);
    let on_retry = Rc::new(callbacks.on_retry_s3_item);
    let on_remove = Rc::new(callbacks.on_remove_s3_item);
    let on_jump = Rc::new(callbacks.on_jump_to_image);

    let drag_accent = palette.accent;
    let drag_selection = palette.selection;

    let queue_elements: Vec<gpui_kit::AnyElement> = s3_data
        .items
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let mut card = div()
                .id(("s3-queue-item", idx))
                .test_support()
                .aria_label(item.file_name.clone())
                .px(px(10.0))
                .py(px(6.0))
                .border_b_1()
                .border_color(palette.border.alpha(0.45))
                .flex()
                .flex_col()
                .gap(px(4.0));

            let (badge_text, badge_bg, badge_fg) = match &item.status {
                S3ItemStatus::Uploading { percent } => (
                    format!("上传中 {percent}%"),
                    palette.selection,
                    palette.accent,
                ),
                S3ItemStatus::Uploaded { deduplicated, .. } => {
                    if *deduplicated {
                        ("已复用".to_string(), palette.selection, palette.accent)
                    } else {
                        (
                            "已上传".to_string(),
                            palette.diff_added.alpha(0.16),
                            palette.diff_added,
                        )
                    }
                }
                S3ItemStatus::Failed { .. } => (
                    "失败".to_string(),
                    palette.alert_caution.alpha(0.16),
                    palette.alert_caution,
                ),
            };

            card = card.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(palette.text)
                            .child(item.file_name.clone()),
                    )
                    .child(
                        div()
                            .id(("s3-item-status", idx))
                            .test_support()
                            .aria_label(badge_text.clone())
                            .flex_shrink_0()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(3.0))
                            .bg(badge_bg)
                            .text_size(px(10.0))
                            .text_color(badge_fg)
                            .child(badge_text),
                    ),
            );

            match &item.status {
                S3ItemStatus::Uploading { percent } => {
                    let frac = ((*percent).min(100) as f32) / 100.0;
                    card = card.child(
                        div()
                            .id(("s3-item-progress", idx))
                            .test_support()
                            .w_full()
                            .h(px(2.0))
                            .rounded(px(1.0))
                            .bg(palette.border)
                            .overflow_hidden()
                            .child(div().h_full().w(relative(frac)).bg(palette.accent)),
                    );
                }
                S3ItemStatus::Uploaded { url, .. } => {
                    let insert_cb = on_insert.clone();
                    let copy_cb = on_copy.clone();
                    let url_for_copy = url.clone();
                    let short_url = shorten_url(url);
                    card = card
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette.text_muted)
                                .truncate()
                                .child(short_url),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(indexed_btn(
                                    ("s3-insert-btn", idx),
                                    "插入正文",
                                    palette,
                                    move |this, window, cx| {
                                        insert_cb(this, idx, window, cx);
                                    },
                                    cx,
                                ))
                                .child(indexed_btn(
                                    ("s3-copy-btn", idx),
                                    "复制链接",
                                    palette,
                                    move |this, window, cx| {
                                        copy_cb(this, url_for_copy.clone(), window, cx);
                                    },
                                    cx,
                                )),
                        );
                }
                S3ItemStatus::Failed { error, .. } => {
                    let retry_cb = on_retry.clone();
                    let remove_cb = on_remove.clone();
                    let concise = truncate_concise_error(error, 56);
                    card = card
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette.alert_caution)
                                .child(concise),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(indexed_btn(
                                    ("s3-retry-btn", idx),
                                    "重试",
                                    palette,
                                    move |this, window, cx| {
                                        retry_cb(this, idx, window, cx);
                                    },
                                    cx,
                                ))
                                .child(indexed_btn(
                                    ("s3-remove-btn", idx),
                                    "移除",
                                    palette,
                                    move |this, window, cx| {
                                        remove_cb(this, idx, window, cx);
                                    },
                                    cx,
                                )),
                        );
                }
            }

            card.into_any_element()
        })
        .collect();

    let article_image_elements: Vec<gpui_kit::AnyElement> = s3_data
        .article_images
        .iter()
        .enumerate()
        .map(|(idx, img)| {
            let jump_cb = on_jump.clone();
            let copy_cb = on_copy.clone();
            let byte_offset = img.byte_offset;
            let src_for_copy = img.src.clone();
            let short_url = shorten_url(&img.src);

            div()
                .px(px(10.0))
                .py(px(5.0))
                .border_b_1()
                .border_color(palette.border.alpha(0.45))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .id(("s3-article-image", idx))
                        .role(Role::Button)
                        .test_support()
                        .aria_label(img.alt_or_name.clone())
                        .cursor_pointer()
                        .flex_1()
                        .min_w_0()
                        .rounded(px(3.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            jump_cb(this, byte_offset, window, cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(palette.text)
                                .overflow_hidden()
                                .child(img.alt_or_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(palette.text_muted)
                                .truncate()
                                .child(short_url),
                        ),
                )
                .child(indexed_btn(
                    ("s3-article-copy-btn", idx),
                    "复制链接",
                    palette,
                    move |this, window, cx| {
                        copy_cb(this, src_for_copy.clone(), window, cx);
                    },
                    cx,
                ))
                .into_any_element()
        })
        .collect();

    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        // Unconfigured S3 banner
        .when(!s3_data.s3_configured, |col| {
            col.child(
                div()
                    .id("s3-unconfigured-banner")
                    .test_support()
                    .aria_label("尚未配置 S3 参数")
                    .mx(px(10.0))
                    .mt(px(8.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(palette.alert_warning.alpha(0.6))
                    .bg(palette.alert_warning.alpha(0.08))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text)
                            .child("尚未配置 S3 参数"),
                    )
                    .child(
                        div()
                            .id("s3-banner-config-btn")
                            .role(Role::Button)
                            .test_support()
                            .aria_label("配置 S3")
                            .cursor_pointer()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(3.0))
                            .border_1()
                            .border_color(palette.border)
                            .bg(palette.bg_editor)
                            .text_size(px(10.5))
                            .text_color(palette.accent)
                            .hover(|s| s.bg(palette.bg_hover))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                on_open_s3_settings(this, window, cx);
                            }))
                            .child("配置 S3"),
                    ),
            )
        })
        // Upload dropzone & file picker
        .child(
            div()
                .id("s3-upload-dropzone")
                .test_support()
                .aria_label("拖放图片到此处上传")
                .mx(px(10.0))
                .mt(px(8.0))
                .mb(px(6.0))
                .px(px(10.0))
                .py(px(10.0))
                .rounded(px(4.0))
                .border_1()
                .border_color(palette.border)
                .bg(palette.bg_editor.alpha(0.65))
                .drag_over::<ExternalPaths>(move |style, _, _, _| {
                    style.border_color(drag_accent).bg(drag_selection)
                })
                .on_drop(cx.listener(move |this, paths: &ExternalPaths, window, cx| {
                    on_drop_s3_paths(this, paths.paths().to_vec(), window, cx);
                }))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child("拖放图片到此处上传"),
                )
                .child(
                    div()
                        .id("s3-pick-upload-btn")
                        .role(Role::Button)
                        .test_support()
                        .aria_label("上传图片")
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(3.0))
                        .rounded(px(4.0))
                        .border_1()
                        .border_color(palette.border)
                        .bg(palette.bg_surface)
                        .text_size(px(11.0))
                        .text_color(palette.text)
                        .hover(|s| s.bg(palette.bg_hover))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            on_pick_s3_upload(this, window, cx);
                        }))
                        .child("上传图片"),
                ),
        )
        // Scrollable Upload Queue + Current Article Remote Images
        .child(
            div()
                .id("s3-panel-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pb(px(12.0))
                .child(
                    div()
                        .px(px(10.0))
                        .pt(px(6.0))
                        .pb(px(4.0))
                        .border_t_1()
                        .border_color(palette.border.alpha(0.7))
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.text_muted)
                                .child("上传队列"),
                        )
                        .when(has_retryable, |hdr| {
                            hdr.child(
                                div()
                                    .id("s3-retry-all-btn")
                                    .role(Role::Button)
                                    .test_support()
                                    .aria_label("重试全部")
                                    .cursor_pointer()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(3.0))
                                    .border_1()
                                    .border_color(palette.border)
                                    .bg(palette.bg_editor)
                                    .text_size(px(10.5))
                                    .text_color(palette.accent)
                                    .hover(|s| s.bg(palette.bg_hover))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        on_retry_all_s3(this, window, cx);
                                    }))
                                    .child("重试全部"),
                            )
                        }),
                )
                .when(queue_elements.is_empty(), |col| {
                    col.child(
                        div()
                            .id("s3-queue-empty")
                            .test_support()
                            .aria_label("暂无上传记录")
                            .px(px(10.0))
                            .py(px(8.0))
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child("暂无上传记录"),
                    )
                })
                .children(queue_elements)
                .child(
                    div()
                        .px(px(10.0))
                        .pt(px(10.0))
                        .pb(px(4.0))
                        .border_t_1()
                        .border_color(palette.border.alpha(0.7))
                        .text_size(px(11.0))
                        .text_color(palette.text_muted)
                        .child("本文图片"),
                )
                .when(article_image_elements.is_empty(), |col| {
                    col.child(
                        div()
                            .id("s3-article-images-empty")
                            .test_support()
                            .aria_label("暂无远程图片")
                            .px(px(10.0))
                            .py(px(8.0))
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child("暂无远程图片"),
                    )
                })
                .children(article_image_elements),
        )
        .into_any_element()
}

fn right_tab_btn<V: gpui_kit::Render>(
    id: &'static str,
    label: &'static str,
    active: bool,
    palette: &ResolvedPalette,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Tab)
        .test_support()
        .aria_label(label)
        .aria_selected(active)
        .cursor_pointer()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .when(active, |el| el.bg(palette.selection))
        .text_size(px(12.0))
        .text_color(if active {
            palette.accent
        } else {
            palette.text_muted
        })
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }))
        .child(label)
}

fn indexed_btn<V: gpui_kit::Render>(
    id: (&'static str, usize),
    label: &'static str,
    palette: &ResolvedPalette,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Button)
        .test_support()
        .aria_label(label)
        .cursor_pointer()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(palette.border)
        .bg(palette.bg_editor)
        .text_size(px(10.5))
        .text_color(palette.text)
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }))
        .child(label)
}

fn shorten_url(raw: &str) -> String {
    let trimmed = raw
        .trim()
        .strip_prefix("https://")
        .or_else(|| raw.trim().strip_prefix("http://"))
        .unwrap_or_else(|| raw.trim());
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 28 {
        return trimmed.to_string();
    }
    let head: String = chars[..13].iter().collect();
    let tail: String = chars[chars.len() - 12..].iter().collect();
    format!("{head}...{tail}")
}

fn truncate_concise_error(raw: &str, max_chars: usize) -> String {
    let single_line = raw.lines().next().unwrap_or(raw).trim();
    let chars: Vec<char> = single_line.chars().collect();
    if chars.len() <= max_chars {
        return single_line.to_string();
    }
    let prefix: String = chars[..max_chars.saturating_sub(3)].iter().collect();
    format!("{prefix}...")
}

fn small_btn<V: gpui_kit::Render>(
    id: &'static str,
    label: &'static str,
    palette: &ResolvedPalette,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Button)
        .test_support()
        .aria_label(label)
        .cursor_pointer()
        .px(px(7.0))
        .py(px(3.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(palette.border)
        .bg(palette.bg_editor)
        .text_color(palette.text)
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }))
        .child(label)
}

fn filter_tab<V: gpui_kit::Render>(
    id: &'static str,
    label: &'static str,
    active: bool,
    palette: &ResolvedPalette,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Tab)
        .test_support()
        .aria_label(label)
        .aria_selected(active)
        .cursor_pointer()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(3.0))
        .when(active, |el| el.bg(palette.selection))
        .text_color(if active {
            palette.accent
        } else {
            palette.text_muted
        })
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }))
        .child(label)
}

fn format_entry_date(entry: &ArticleEntry, sort_mode: ArticleSortMode) -> String {
    if sort_mode == ArticleSortMode::ModifiedTime {
        return format_epoch_short(entry.modified_epoch_secs);
    }
    if let Some(ref raw) = entry.publish_date_display {
        let trimmed = raw.trim();
        if trimmed.len() >= 10 {
            return trimmed[..10].to_string();
        }
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format_epoch_short(entry.publish_time.unwrap_or(entry.modified_epoch_secs))
}

fn format_epoch_short(epoch_secs: i64) -> String {
    match Timestamp::from_second(epoch_secs) {
        Ok(ts) => {
            let zdt = ts.to_zoned_datetime(TimeZone::system());
            format!("{:04}-{:02}-{:02}", zdt.year(), zdt.month(), zdt.day())
        }
        Err(_) => "1970-01-01".to_string(),
    }
}

fn format_timeline_time(epoch_secs: i64) -> String {
    match Timestamp::from_second(epoch_secs) {
        Ok(ts) => {
            let zdt = ts.to_zoned_datetime(TimeZone::system());
            let now = Timestamp::now().to_zoned_datetime(TimeZone::system());
            if zdt.date() == now.date() {
                format!("{:02}:{:02}", zdt.hour(), zdt.minute())
            } else {
                format!(
                    "{:02}-{:02} {:02}:{:02}",
                    zdt.month(),
                    zdt.day(),
                    zdt.hour(),
                    zdt.minute()
                )
            }
        }
        Err(_) => "00:00".to_string(),
    }
}
