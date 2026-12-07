// Application menu definition.
//
// macOS shows it as the system menu bar; on other platforms GPUI only stores it and the
// title bar draws it with `AppMenuBar`.

use crate::app::actions;
use gpui_kit::{
    App, Menu, MenuItem, NoAction, OsAction, SystemMenuType,
    component::{GlobalState, input as kit_input},
};

pub const PROJECT_HOME_URL: &str = "https://github.com/IcyBlue17/NAoi";
pub const ISSUES_URL: &str = "https://github.com/IcyBlue17/NAoi/issues";

/// Everything the menu content depends on.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MenuState {
    pub profiles: Vec<String>,
    pub active: Option<usize>,
}

fn storage_menu(state: &MenuState) -> Menu {
    let items: Vec<MenuItem> = if state.profiles.is_empty() {
        vec![MenuItem::Action {
            name: "无".into(),
            action: Box::new(NoAction),
            os_action: None,
            checked: false,
            disabled: true,
        }]
    } else {
        state
            .profiles
            .iter()
            .enumerate()
            .map(|(index, label)| MenuItem::Action {
                name: label.clone().into(),
                action: Box::new(actions::SwitchProfile { index }),
                os_action: None,
                checked: state.active == Some(index),
                disabled: false,
            })
            .collect()
    };
    Menu::new("存储").items(items)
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
        MenuItem::action("选择图片上传…", actions::PickFiles),
        MenuItem::action("上传剪贴板里的图片", actions::PasteImage),
        MenuItem::separator(),
        MenuItem::action("刷新列表", actions::RefreshList),
        MenuItem::separator(),
        MenuItem::action("关闭窗口", actions::CloseWindow),
    ];
    if !cfg!(target_os = "macos") {
        file.push(MenuItem::separator());
        file.push(MenuItem::action("设置…", actions::OpenSettings));
        file.push(MenuItem::action("退出", actions::Quit));
    }
    menus.push(Menu::new("文件").items(file));

    menus.push(Menu::new("编辑").items([
        MenuItem::os_action("撤销", kit_input::Undo, OsAction::Undo),
        MenuItem::os_action("重做", kit_input::Redo, OsAction::Redo),
        MenuItem::separator(),
        MenuItem::os_action("剪切", kit_input::Cut, OsAction::Cut),
        MenuItem::os_action("复制", kit_input::Copy, OsAction::Copy),
        MenuItem::os_action("粘贴", kit_input::Paste, OsAction::Paste),
        MenuItem::os_action("全选", kit_input::SelectAll, OsAction::SelectAll),
        MenuItem::separator(),
        MenuItem::action("搜索", actions::FocusSearch),
    ]));

    menus.push(Menu::new("视图").items([
        MenuItem::submenu(storage_menu(state)),
        MenuItem::separator(),
        MenuItem::action("切换日间与夜间主题", actions::ToggleTheme),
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
