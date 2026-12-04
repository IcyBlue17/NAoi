use gpui_kit::{
    App, AppContext, BoxShadow, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    component::input::{Input, InputState},
    div, point, prelude::FluentBuilder, px,
};
use naoi_store::{ArticleEntry, ArticleQuery, DraftFilter, filter_articles};
use naoi_theme::ResolvedPalette;

pub const CMD_TOGGLE_FOCUS_MODE: &str = "切换专注状态";
pub const CMD_TOGGLE_THEME: &str = "切换日间与夜间主题";
pub const CMD_TOGGLE_LEFT_SIDEBAR: &str = "切换左侧栏";
pub const CMD_TOGGLE_RIGHT_SIDEBAR: &str = "切换右侧栏";
pub const CMD_TOGGLE_S3_PANEL: &str = "切换图床面板";
pub const CMD_TOGGLE_SOURCE_MODE: &str = "整篇源码模式";
pub const CMD_SEARCH_ARTICLES: &str = "搜索文章";
pub const CMD_TOGGLE_EMPTY_STATE: &str = "切换未选文章空态";
pub const CMD_NEW_ARTICLE: &str = "新建文章";
pub const CMD_TAG_VERSION: &str = "标记版本";
pub const CMD_FIND_REPLACE: &str = "查找替换";
pub const CMD_OPEN_SETTINGS: &str = "打开设置";
pub const CMD_TOGGLE_PARAGRAPH_FOCUS: &str = "切换段落聚焦模式";
pub const CMD_TOGGLE_TYPEWRITER_MODE: &str = "切换打字机模式";
pub const CMD_TOGGLE_OUTLINE: &str = "切换大纲";
pub const CMD_EXPORT_HTML: &str = "导出 HTML";
pub const CMD_COPY_RICH_TEXT: &str = "复制富文本";
pub const CMD_COMMIT_TO_GIT: &str = "提交到 git";
pub const CMD_CONNECT_REMOTE: &str = "连接远程主机";
pub const CMD_DISCONNECT_REMOTE: &str = "断开远程连接";

pub const PLACEHOLDER_COMMAND_PALETTE: &str = "输入命令";
pub const PLACEHOLDER_ARTICLE_SEARCH: &str = "搜索文章";
pub const EMPTY_FOLDER_TEXT: &str = "尚未打开文件夹";
pub const EMPTY_SEARCH_MATCH_TEXT: &str = "未找到匹配文章";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayMode {
    CommandPalette,
    ArticleSearch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandId {
    ToggleFocusMode,
    ToggleTheme,
    ToggleLeftSidebar,
    ToggleRightSidebar,
    ToggleS3Panel,
    ToggleSourceMode,
    SearchArticles,
    ToggleEmptyArticleState,
    NewArticle,
    TagVersion,
    FindReplace,
    OpenSettings,
    ToggleParagraphFocus,
    ToggleTypewriterMode,
    ToggleOutline,
    ExportHtml,
    CopyRichText,
    CommitToGit,
    ConnectRemote,
    DisconnectRemote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandDescriptor {
    pub id: CommandId,
    pub label: &'static str,
    pub keywords: &'static str,
    pub shortcut_mac: &'static str,
    pub shortcut_other: &'static str,
}

pub const COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor {
        id: CommandId::ToggleFocusMode,
        label: CMD_TOGGLE_FOCUS_MODE,
        keywords: "focus mode tool 专注 状态 切换",
        shortcut_mac: "Cmd+\\",
        shortcut_other: "Ctrl+\\",
    },
    CommandDescriptor {
        id: CommandId::ToggleTheme,
        label: CMD_TOGGLE_THEME,
        keywords: "theme day night 日间 夜间 主题 纸 灯下",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ToggleLeftSidebar,
        label: CMD_TOGGLE_LEFT_SIDEBAR,
        keywords: "sidebar left 文章 左侧栏 边栏",
        shortcut_mac: "Cmd+B",
        shortcut_other: "Ctrl+B",
    },
    CommandDescriptor {
        id: CommandId::ToggleRightSidebar,
        label: CMD_TOGGLE_RIGHT_SIDEBAR,
        keywords: "sidebar right 版本 右侧栏 边栏",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ToggleS3Panel,
        label: CMD_TOGGLE_S3_PANEL,
        keywords: "s3 image upload panel 图床 上传 图片 面板 切换",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ToggleSourceMode,
        label: CMD_TOGGLE_SOURCE_MODE,
        keywords: "source markdown 源码 模式",
        shortcut_mac: "Cmd+/",
        shortcut_other: "Ctrl+/",
    },
    CommandDescriptor {
        id: CommandId::SearchArticles,
        label: CMD_SEARCH_ARTICLES,
        keywords: "search articles 搜索 文章",
        shortcut_mac: "Cmd+P",
        shortcut_other: "Ctrl+P",
    },
    CommandDescriptor {
        id: CommandId::NewArticle,
        label: CMD_NEW_ARTICLE,
        keywords: "new article create 新建 文章",
        shortcut_mac: "Cmd+N",
        shortcut_other: "Ctrl+N",
    },
    CommandDescriptor {
        id: CommandId::TagVersion,
        label: CMD_TAG_VERSION,
        keywords: "tag version save snapshot 标记 版本 快照",
        shortcut_mac: "Cmd+S",
        shortcut_other: "Ctrl+S",
    },
    CommandDescriptor {
        id: CommandId::FindReplace,
        label: CMD_FIND_REPLACE,
        keywords: "find replace search 查找 替换",
        shortcut_mac: "Cmd+F",
        shortcut_other: "Ctrl+F",
    },
    CommandDescriptor {
        id: CommandId::OpenSettings,
        label: CMD_OPEN_SETTINGS,
        keywords: "settings preferences s3 image 设置 配置 图片",
        shortcut_mac: "Cmd+,",
        shortcut_other: "Ctrl+,",
    },
    CommandDescriptor {
        id: CommandId::ToggleParagraphFocus,
        label: CMD_TOGGLE_PARAGRAPH_FOCUS,
        keywords: "paragraph focus dim 段落 聚焦 专注",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ToggleTypewriterMode,
        label: CMD_TOGGLE_TYPEWRITER_MODE,
        keywords: "typewriter center 打字机 居中",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ToggleOutline,
        label: CMD_TOGGLE_OUTLINE,
        keywords: "outline heading toc 大纲 标题 目录",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ExportHtml,
        label: CMD_EXPORT_HTML,
        keywords: "export html 导出 网页",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::CopyRichText,
        label: CMD_COPY_RICH_TEXT,
        keywords: "copy rich html wechat zhihu 复制 富文本",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::CommitToGit,
        label: CMD_COMMIT_TO_GIT,
        keywords: "git commit 提交 版本",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ConnectRemote,
        label: CMD_CONNECT_REMOTE,
        keywords: "remote ssh connect 远程 连接 主机",
        shortcut_mac: "Cmd+Shift+O",
        shortcut_other: "Ctrl+Shift+O",
    },
    CommandDescriptor {
        id: CommandId::DisconnectRemote,
        label: CMD_DISCONNECT_REMOTE,
        keywords: "remote ssh disconnect 远程 断开 连接",
        shortcut_mac: "",
        shortcut_other: "",
    },
    CommandDescriptor {
        id: CommandId::ToggleEmptyArticleState,
        label: CMD_TOGGLE_EMPTY_STATE,
        keywords: "empty unselected 未选 文章 空态",
        shortcut_mac: "",
        shortcut_other: "",
    },
];

pub struct OverlayState {
    pub mode: Option<OverlayMode>,
    pub input: Entity<InputState>,
    pub selected_index: usize,
    pub filtered_commands: Vec<CommandDescriptor>,
    pub filtered_articles: Vec<ArticleEntry>,
    last_query: SharedString,
}

impl OverlayState {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(PLACEHOLDER_COMMAND_PALETTE));
        Self {
            mode: None,
            input,
            selected_index: 0,
            filtered_commands: COMMANDS.to_vec(),
            filtered_articles: Vec::new(),
            last_query: SharedString::default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    pub fn open(
        &mut self,
        mode: OverlayMode,
        articles: &[ArticleEntry],
        window: &mut Window,
        cx: &mut App,
    ) {
        self.mode = Some(mode);
        let placeholder = match mode {
            OverlayMode::CommandPalette => PLACEHOLDER_COMMAND_PALETTE,
            OverlayMode::ArticleSearch => PLACEHOLDER_ARTICLE_SEARCH,
        };
        self.input.update(cx, |state, cx| {
            state.set_placeholder(placeholder, window, cx);
            state.set_value("", window, cx);
            state.focus(window, cx);
        });
        self.selected_index = 0;
        self.last_query = SharedString::default();
        self.refresh_filter(articles, cx);
    }

    pub fn close(&mut self) {
        self.mode = None;
        self.selected_index = 0;
        self.last_query = SharedString::default();
        self.filtered_articles.clear();
    }

    pub fn sync_filter_if_needed(&mut self, articles: &[ArticleEntry], cx: &App) {
        if self.mode.is_none() {
            return;
        }
        let query = self.input.read(cx).value();
        if query != self.last_query {
            self.refresh_filter(articles, cx);
        }
    }

    pub fn refresh_filter(&mut self, articles: &[ArticleEntry], cx: &App) {
        let query = self.input.read(cx).value();
        self.last_query = query.clone();
        match self.mode {
            Some(OverlayMode::CommandPalette) | None => {
                self.filtered_commands = filter_commands(query.as_ref());
                if self.filtered_commands.is_empty()
                    || self.selected_index >= self.filtered_commands.len()
                {
                    self.selected_index = 0;
                }
            }
            Some(OverlayMode::ArticleSearch) => {
                let q = ArticleQuery {
                    status: DraftFilter::All,
                    tag: None,
                    category: None,
                    search: query.to_string(),
                };
                self.filtered_articles = filter_articles(articles, &q)
                    .into_iter()
                    .cloned()
                    .collect();
                if self.filtered_articles.is_empty()
                    || self.selected_index >= self.filtered_articles.len()
                {
                    self.selected_index = 0;
                }
            }
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        let len = match self.mode {
            Some(OverlayMode::CommandPalette) => self.filtered_commands.len(),
            Some(OverlayMode::ArticleSearch) => self.filtered_articles.len(),
            None => 0,
        };
        if len == 0 {
            self.selected_index = 0;
            return;
        }
        let next = (self.selected_index as isize + delta).rem_euclid(len as isize);
        self.selected_index = next as usize;
    }

    pub fn selected_command(&self) -> Option<CommandId> {
        if self.mode != Some(OverlayMode::CommandPalette) {
            return None;
        }
        self.filtered_commands
            .get(self.selected_index)
            .map(|cmd| cmd.id)
    }

    pub fn selected_article_rel_path(&self) -> Option<String> {
        if self.mode != Some(OverlayMode::ArticleSearch) {
            return None;
        }
        self.filtered_articles
            .get(self.selected_index)
            .map(|entry| entry.rel_path.clone())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render<V: gpui_kit::Render>(
        &self,
        palette: &ResolvedPalette,
        is_mac: bool,
        has_folder: bool,
        on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_execute: impl Fn(&mut V, CommandId, &mut Window, &mut Context<V>) + 'static,
        on_open_article: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Option<gpui_kit::AnyElement> {
        let mode = self.mode?;
        let placeholder: SharedString = match mode {
            OverlayMode::CommandPalette => PLACEHOLDER_COMMAND_PALETTE.into(),
            OverlayMode::ArticleSearch => PLACEHOLDER_ARTICLE_SEARCH.into(),
        };

        let on_close_backdrop = cx.listener(move |this, _, window, cx| {
            on_close(this, window, cx);
        });

        let panel = div()
            .id("overlay-panel")
            .test_support()
            .key_context("NaoiOverlay")
            .w(px(500.0))
            .max_w(px(500.0))
            .bg(palette.bg_overlay)
            .border_1()
            .border_color(palette.border)
            .rounded(px(6.0))
            .shadow(vec![BoxShadow {
                color: palette.shadow_overlay,
                offset: point(px(0.0), px(8.0)),
                blur_radius: px(24.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            .child(
                div()
                    .id("overlay-input-row")
                    .px(px(12.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(palette.border)
                    .child(
                        Input::new(&self.input)
                            .id("overlay-input")
                            .aria_label(placeholder)
                            .appearance(false),
                    ),
            )
            .map(|this| match mode {
                OverlayMode::CommandPalette => {
                    let on_execute = std::rc::Rc::new(on_execute);
                    this.child(
                        div()
                            .id("command-palette-list")
                            .role(Role::ListBox)
                            .test_support()
                            .py(px(4.0))
                            .max_h(px(340.0))
                            .overflow_y_scroll()
                            .children(self.filtered_commands.iter().enumerate().map(
                                |(ix, cmd)| {
                                    let selected = ix == self.selected_index;
                                    let cmd_id = cmd.id;
                                    let shortcut = if is_mac {
                                        cmd.shortcut_mac
                                    } else {
                                        cmd.shortcut_other
                                    };
                                    let on_execute = on_execute.clone();
                                    div()
                                        .id(("command-item", ix))
                                        .role(Role::ListBoxOption)
                                        .test_support()
                                        .aria_label(cmd.label)
                                        .aria_selected(selected)
                                        .cursor_pointer()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .justify_between()
                                        .px(px(12.0))
                                        .py(px(7.0))
                                        .text_color(palette.text)
                                        .when(selected, |row| row.bg(palette.selection))
                                        .hover(|row| row.bg(palette.bg_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_execute(this, cmd_id, window, cx);
                                        }))
                                        .child(cmd.label)
                                        .when(!shortcut.is_empty(), |row| {
                                            row.child(
                                                div()
                                                    .text_color(palette.text_muted)
                                                    .text_size(px(12.0))
                                                    .child(shortcut),
                                            )
                                        })
                                },
                            )),
                    )
                }
                OverlayMode::ArticleSearch => {
                    if !has_folder {
                        return this.child(
                            div()
                                .id("article-search-empty")
                                .test_support()
                                .aria_label(EMPTY_FOLDER_TEXT)
                                .px(px(12.0))
                                .py(px(18.0))
                                .text_color(palette.text_muted)
                                .child(EMPTY_FOLDER_TEXT),
                        );
                    }
                    if self.filtered_articles.is_empty() {
                        return this.child(
                            div()
                                .id("article-search-no-match")
                                .test_support()
                                .aria_label(EMPTY_SEARCH_MATCH_TEXT)
                                .px(px(12.0))
                                .py(px(18.0))
                                .text_color(palette.text_muted)
                                .child(EMPTY_SEARCH_MATCH_TEXT),
                        );
                    }
                    let on_open = std::rc::Rc::new(on_open_article);
                    this.child(
                        div()
                            .id("article-search-list")
                            .role(Role::ListBox)
                            .test_support()
                            .py(px(4.0))
                            .max_h(px(340.0))
                            .overflow_y_scroll()
                            .children(self.filtered_articles.iter().enumerate().map(
                                |(ix, entry)| {
                                    let selected = ix == self.selected_index;
                                    let rel = entry.rel_path.clone();
                                    let on_open = on_open.clone();
                                    let tags_text = entry.tags.join(" ");
                                    div()
                                        .id(("search-article-item", ix))
                                        .role(Role::ListBoxOption)
                                        .test_support()
                                        .aria_label(entry.title.clone())
                                        .aria_selected(selected)
                                        .cursor_pointer()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .px(px(12.0))
                                        .py(px(7.0))
                                        .when(selected, |row| row.bg(palette.selection))
                                        .hover(|row| row.bg(palette.bg_hover))
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            on_open(this, rel.clone(), window, cx);
                                        }))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_color(palette.text)
                                                        .child(entry.title.clone()),
                                                )
                                                .when(entry.draft, |row| {
                                                    row.child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(palette.text_muted)
                                                            .child("草稿"),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .text_size(px(11.0))
                                                .text_color(palette.text_muted)
                                                .child(entry.rel_path.clone())
                                                .when(!tags_text.is_empty(), |row| {
                                                    row.child(tags_text)
                                                }),
                                        )
                                },
                            )),
                    )
                }
            });

        Some(
            div()
                .id("overlay-backdrop")
                .test_support()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_start()
                .pt(px(80.0))
                .on_mouse_down(MouseButton::Left, on_close_backdrop)
                .child(panel)
                .into_any_element(),
        )
    }
}

pub fn filter_commands(query: &str) -> Vec<CommandDescriptor> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return COMMANDS.to_vec();
    }
    let terms: Vec<String> = trimmed
        .split_whitespace()
        .map(|part| part.to_lowercase())
        .collect();
    COMMANDS
        .iter()
        .copied()
        .filter(|cmd| {
            let label = cmd.label.to_lowercase();
            let keywords = cmd.keywords.to_lowercase();
            terms
                .iter()
                .all(|term| label.contains(term) || keywords.contains(term))
        })
        .collect()
}
