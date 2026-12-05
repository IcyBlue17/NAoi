// Application menu definition.
//
// The menu is rebuilt from a small state snapshot whenever that snapshot
// changes. macOS shows it as the system menu bar; on other platforms GPUI
// only stores it and the title bar draws it with `AppMenuBar`.

use crate::bars::RightSidebarTab;
use crate::workspace::actions;
use gpui_kit::{App, Menu, MenuItem, NoAction, OsAction, SystemMenuType, component::GlobalState};
use naoi_editor::actions as editor_actions;
use naoi_store::RecentLocation;

pub const PROJECT_HOME_URL: &str = "https://github.com/IcyBlue17/NAoi";
pub const ISSUES_URL: &str = "https://github.com/IcyBlue17/NAoi/issues";

/// Everything the menu content depends on.
#[derive(Debug, Clone, PartialEq)]
pub struct MenuState {
    pub focus_mode: bool,
    pub left_sidebar_open: bool,
    pub versions_panel_open: bool,
    pub s3_panel_open: bool,
    pub right_sidebar_open: bool,
    pub source_mode: bool,
    pub paragraph_focus: bool,
    pub typewriter_mode: bool,
    pub outline_visible: bool,
    pub remote_connected: bool,
    pub recent: Vec<RecentLocation>,
}

impl MenuState {
    pub fn right_panel(open: bool, tab: RightSidebarTab) -> (bool, bool) {
        (
            open && tab == RightSidebarTab::Versions,
            open && tab == RightSidebarTab::S3,
        )
    }
}

fn checked(name: &'static str, action: impl gpui_kit::Action, on: bool) -> MenuItem {
    MenuItem::Action {
        name: name.into(),
        action: Box::new(action),
        os_action: None,
        checked: on,
        disabled: false,
    }
}

fn recent_menu(recent: &[RecentLocation]) -> Menu {
    let items: Vec<MenuItem> = if recent.is_empty() {
        vec![MenuItem::Action {
            name: "无".into(),
            action: Box::new(NoAction),
            os_action: None,
            checked: false,
            disabled: true,
        }]
    } else {
        recent
            .iter()
            .enumerate()
            .map(|(index, loc)| MenuItem::action(loc.label(), actions::OpenRecent { index }))
            .collect()
    };
    Menu::new("最近打开").items(items)
}

pub fn build_menus(state: &MenuState) -> Vec<Menu> {
    let mut menus = Vec::new();

    if cfg!(target_os = "macos") {
        menus.push(Menu::new("NAoi").items([
            MenuItem::action("关于 NAoi", actions::About),
            MenuItem::action("检查更新…", actions::CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("设置…", actions::OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("服务", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("隐藏 NAoi", actions::HideApp),
            MenuItem::action("隐藏其他", actions::HideOtherApps),
            MenuItem::action("显示全部", actions::ShowAllApps),
            MenuItem::separator(),
            MenuItem::action("退出 NAoi", actions::Quit),
        ]));
    }

    let mut file = vec![
        MenuItem::action("新建文章", actions::NewArticle),
        MenuItem::action("打开文件夹…", actions::OpenFolder),
        MenuItem::action("连接远程主机…", actions::ConnectRemote),
        MenuItem::Action {
            name: "断开远程连接".into(),
            action: Box::new(actions::DisconnectRemote),
            os_action: None,
            checked: false,
            disabled: !state.remote_connected,
        },
        MenuItem::submenu(recent_menu(&state.recent)),
        MenuItem::separator(),
        MenuItem::action("导出 HTML…", actions::ExportHtml),
        MenuItem::action("复制富文本", actions::CopyRichText),
        MenuItem::separator(),
        MenuItem::action("关闭窗口", actions::CloseWindow),
    ];
    if !cfg!(target_os = "macos") {
        file.push(MenuItem::separator());
        file.push(MenuItem::action("退出", actions::Quit));
    }
    menus.push(Menu::new("文件").items(file));

    menus.push(Menu::new("编辑").items([
        MenuItem::os_action("撤销", editor_actions::Undo, OsAction::Undo),
        MenuItem::os_action("重做", editor_actions::Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action("剪切", editor_actions::Cut, OsAction::Cut),
        MenuItem::os_action("复制", editor_actions::Copy, OsAction::Copy),
        MenuItem::os_action("粘贴", editor_actions::Paste, OsAction::Paste),
        MenuItem::os_action("全选", editor_actions::SelectAll, OsAction::SelectAll),
        MenuItem::separator(),
        MenuItem::action("选中当前行", editor_actions::SelectLine),
        MenuItem::action("上移一行", editor_actions::MoveLineUp),
        MenuItem::action("下移一行", editor_actions::MoveLineDown),
        MenuItem::action("向下复制一行", editor_actions::DuplicateLine),
        MenuItem::separator(),
        MenuItem::action("查找替换", actions::OpenFindReplace),
    ]));

    menus.push(Menu::new("格式").items([
        MenuItem::action("粗体", editor_actions::ToggleBold),
        MenuItem::action("斜体", editor_actions::ToggleItalic),
        MenuItem::action("删除线", editor_actions::ToggleStrikethrough),
        MenuItem::action("行内代码", editor_actions::ToggleInlineCode),
        MenuItem::action("链接", editor_actions::InsertLink),
        MenuItem::separator(),
        MenuItem::submenu(Menu::new("标题").items([
            MenuItem::action("正文", editor_actions::SetParagraph),
            MenuItem::action("一级标题", editor_actions::SetHeading1),
            MenuItem::action("二级标题", editor_actions::SetHeading2),
            MenuItem::action("三级标题", editor_actions::SetHeading3),
            MenuItem::action("四级标题", editor_actions::SetHeading4),
            MenuItem::action("五级标题", editor_actions::SetHeading5),
            MenuItem::action("六级标题", editor_actions::SetHeading6),
        ])),
        MenuItem::action("引用", editor_actions::ToggleQuote),
        MenuItem::action("无序列表", editor_actions::ToggleBulletList),
        MenuItem::action("有序列表", editor_actions::ToggleOrderedList),
        MenuItem::action("任务列表", editor_actions::ToggleTaskList),
        MenuItem::action("增加缩进", editor_actions::Indent),
        MenuItem::action("减少缩进", editor_actions::Outdent),
        MenuItem::separator(),
        MenuItem::action("代码块", editor_actions::InsertCodeBlock),
        MenuItem::action("表格", editor_actions::InsertTable),
        MenuItem::action("公式块", actions::InsertMathBlock),
        MenuItem::action("脚注", actions::InsertFootnote),
        MenuItem::action("分割线", actions::InsertHorizontalRule),
    ]));

    menus.push(Menu::new("搜索").items([
        MenuItem::action("搜索文章", actions::OpenArticleSearch),
        MenuItem::action("查找替换", actions::OpenFindReplace),
        MenuItem::separator(),
        MenuItem::action("命令面板", actions::OpenCommandPalette),
    ]));

    menus.push(Menu::new("视图").items([
        checked("专注状态", actions::ToggleFocusMode, state.focus_mode),
        checked("左侧栏", actions::ToggleLeftSidebar, state.left_sidebar_open),
        checked("右侧栏", actions::ToggleRightSidebar, state.right_sidebar_open),
        checked("版本面板", actions::ToggleVersionPanel, state.versions_panel_open),
        checked("图床面板", actions::ToggleS3Panel, state.s3_panel_open),
        MenuItem::separator(),
        checked("整篇源码模式", actions::ToggleSourceMode, state.source_mode),
        checked("段落聚焦", actions::ToggleParagraphFocus, state.paragraph_focus),
        checked("打字机模式", actions::ToggleTypewriterMode, state.typewriter_mode),
        checked("大纲", actions::ToggleOutline, state.outline_visible),
        MenuItem::separator(),
        MenuItem::action("放大字号", actions::ZoomInEditor),
        MenuItem::action("缩小字号", actions::ZoomOutEditor),
        MenuItem::action("恢复默认字号", actions::ResetEditorZoom),
        MenuItem::separator(),
        MenuItem::action("切换日间与夜间主题", actions::ToggleTheme),
    ]));

    menus.push(Menu::new("版本").items([
        MenuItem::action("标记版本", actions::TagVersion),
        MenuItem::action("提交到 git…", actions::CommitToGit),
    ]));

    if cfg!(target_os = "macos") {
        menus.push(Menu::new("窗口").items([
            MenuItem::action("最小化", actions::MinimizeWindow),
            MenuItem::action("缩放", actions::ZoomWindow),
        ]));
    }

    let mut help = vec![
        MenuItem::action("项目主页", actions::OpenProjectHome),
        MenuItem::action("报告问题", actions::ReportIssue),
    ];
    if !cfg!(target_os = "macos") {
        help.push(MenuItem::separator());
        help.push(MenuItem::action("检查更新…", actions::CheckForUpdates));
        help.push(MenuItem::action("关于 NAoi", actions::About));
    }
    menus.push(Menu::new("帮助").items(help));

    menus
}

/// Installs the menus on the platform and mirrors them for `AppMenuBar`.
pub fn apply_menus(state: &MenuState, cx: &mut App) {
    cx.set_menus(build_menus(state));
    let owned = cx.get_menus().unwrap_or_default();
    GlobalState::global_mut(cx).set_app_menus(owned);
}
