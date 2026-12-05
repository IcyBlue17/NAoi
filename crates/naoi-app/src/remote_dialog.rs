// Dialog for connecting to a remote host. Styled like the command palette overlay.

use gpui_kit::{
    App, AppContext, BoxShadow, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    component::input::{Input, InputState},
    div, point, prelude::FluentBuilder, px,
};
use naoi_store::RecentLocation;
use naoi_theme::ResolvedPalette;

pub const LABEL_HOST: &str = "主机";
pub const LABEL_FOLDER: &str = "远程文件夹";
pub const LABEL_PASSWORD: &str = "密码";
pub const PLACEHOLDER_HOST: &str = "user@host";
pub const PLACEHOLDER_FOLDER: &str = "~/blog";
pub const LABEL_CONNECT: &str = "连接";
pub const LABEL_REMEMBER: &str = "记住密码";
pub const LABEL_FORGET: &str = "忘记已保存的密码";
pub const STATUS_CONNECTING: &str = "连接中";
pub const DROPPED_LABEL: &str = "远程连接已断开";
pub const DROPPED_RECONNECT: &str = "重新连接";
pub const DROPPED_CLOSE: &str = "关闭";

pub fn failure_text(reason: &str) -> String {
    format!("连接失败：{reason}")
}

pub fn forgot_text(key: &str) -> String {
    format!("已从钥匙串删除 {key} 的密码")
}

pub struct ConnectDialogState {
    pub open: bool,
    pub host_input: Entity<InputState>,
    pub folder_input: Entity<InputState>,
    pub password_input: Entity<InputState>,
    /// Set after authentication failed; shows the password field.
    pub password_needed: bool,
    /// Save a typed password in the OS keychain once it works.
    pub remember_password: bool,
    pub error: Option<String>,
    /// A neutral message, such as a password having been forgotten.
    pub notice: Option<String>,
}

impl ConnectDialogState {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            open: false,
            host_input: cx.new(|cx| InputState::new(window, cx).placeholder(PLACEHOLDER_HOST)),
            folder_input: cx
                .new(|cx| InputState::new(window, cx).placeholder(PLACEHOLDER_FOLDER)),
            password_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(LABEL_PASSWORD)
                    .masked(true)
            }),
            password_needed: false,
            remember_password: true,
            error: None,
            notice: None,
        }
    }

    pub fn open_with(&mut self, host: &str, folder: &str, window: &mut Window, cx: &mut App) {
        self.open = true;
        self.password_needed = false;
        self.error = None;
        self.notice = None;
        self.host_input.update(cx, |s, cx| s.set_value(host, window, cx));
        self.folder_input
            .update(cx, |s, cx| s.set_value(folder, window, cx));
        self.password_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.host_input.update(cx, |s, cx| s.focus(window, cx));
    }

    pub fn close(&mut self) {
        self.open = false;
        self.password_needed = false;
        self.error = None;
        self.notice = None;
    }

    pub fn host(&self, cx: &App) -> String {
        self.host_input.read(cx).value().trim().to_string()
    }

    pub fn folder(&self, cx: &App) -> String {
        self.folder_input.read(cx).value().trim().to_string()
    }

    pub fn password(&self, cx: &App) -> Option<String> {
        let value = self.password_input.read(cx).value().to_string();
        if self.password_needed && !value.is_empty() {
            Some(value)
        } else {
            None
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render<V: gpui_kit::Render>(
        &self,
        palette: &ResolvedPalette,
        recent: &[RecentLocation],
        on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_submit: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_pick_recent: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + 'static,
        on_toggle_remember: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_forget: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Option<gpui_kit::AnyElement> {
        if !self.open {
            return None;
        }
        let on_close_backdrop = cx.listener(move |this, _, window, cx| {
            on_close(this, window, cx);
        });
        let on_submit = std::rc::Rc::new(on_submit);
        let on_pick_recent = std::rc::Rc::new(on_pick_recent);

        let field = |id: &'static str, label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(palette.text_muted)
                        .child(label),
                )
                .child(
                    div()
                        .px(px(8.0))
                        .py(px(4.0))
                        .border_1()
                        .border_color(palette.border)
                        .rounded(px(4.0))
                        .child(
                            Input::new(input)
                                .id(id)
                                .aria_label(SharedString::from(label))
                                .appearance(false),
                        ),
                )
        };

        let remotes: Vec<(usize, String)> = recent
            .iter()
            .enumerate()
            .filter(|(_, loc)| matches!(loc, RecentLocation::Remote { .. }))
            .map(|(ix, loc)| (ix, loc.label()))
            .collect();

        let submit_for_button = on_submit.clone();
        let panel = div()
            .id("connect-dialog-panel")
            .test_support()
            .key_context("NaoiConnectDialog")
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
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .px(px(12.0))
                    .py(px(12.0))
                    .child(field("connect-host-input", LABEL_HOST, &self.host_input))
                    .child(field(
                        "connect-folder-input",
                        LABEL_FOLDER,
                        &self.folder_input,
                    ))
                    .when(self.password_needed, |col| {
                        col.child(field(
                            "connect-password-input",
                            LABEL_PASSWORD,
                            &self.password_input,
                        ))
                        .child({
                            let checked = self.remember_password;
                            div()
                                .id("connect-remember-password")
                                .role(Role::CheckBox)
                                .test_support()
                                .aria_label(LABEL_REMEMBER)
                                .aria_selected(checked)
                                .cursor_pointer()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .text_color(palette.text)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    on_toggle_remember(this, window, cx);
                                }))
                                .child(
                                    div()
                                        .size(px(12.0))
                                        .rounded(px(2.0))
                                        .border_1()
                                        .border_color(if checked {
                                            palette.accent
                                        } else {
                                            palette.border
                                        })
                                        .when(checked, |b| b.bg(palette.accent)),
                                )
                                .child("记住密码（保存在系统钥匙串）")
                        })
                    })
                    .when_some(self.error.clone(), |col, err| {
                        col.child(
                            div()
                                .id("connect-error")
                                .test_support()
                                .aria_label(SharedString::from(err.clone()))
                                .text_size(px(12.0))
                                .text_color(palette.alert_caution)
                                .child(err),
                        )
                    })
                    .when_some(self.notice.clone(), |col, note| {
                        col.child(
                            div()
                                .id("connect-notice")
                                .test_support()
                                .aria_label(SharedString::from(note.clone()))
                                .text_size(px(12.0))
                                .text_color(palette.text_muted)
                                .child(note),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("connect-forget-password")
                                    .role(Role::Button)
                                    .test_support()
                                    .aria_label(LABEL_FORGET)
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .text_color(palette.text_muted)
                                    .hover(|s| s.text_color(palette.text))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        on_forget(this, window, cx);
                                    }))
                                    .child(LABEL_FORGET),
                            )
                            .child(
                            div()
                                .id("connect-submit-btn")
                                .role(Role::Button)
                                .test_support()
                                .aria_label(LABEL_CONNECT)
                                .cursor_pointer()
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(4.0))
                                .bg(palette.accent)
                                .text_color(palette.bg_editor)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    submit_for_button(this, window, cx);
                                }))
                                .child(LABEL_CONNECT),
                        ),
                    ),
            )
            .when(!remotes.is_empty(), |panel| {
                panel.child(
                    div()
                        .id("connect-recent-list")
                        .role(Role::ListBox)
                        .test_support()
                        .py(px(4.0))
                        .max_h(px(240.0))
                        .overflow_y_scroll()
                        .border_t_1()
                        .border_color(palette.border)
                        .children(remotes.into_iter().map(|(ix, label)| {
                            let on_pick = on_pick_recent.clone();
                            div()
                                .id(("connect-recent-item", ix))
                                .role(Role::ListBoxOption)
                                .test_support()
                                .aria_label(SharedString::from(label.clone()))
                                .cursor_pointer()
                                .px(px(12.0))
                                .py(px(7.0))
                                .text_color(palette.text)
                                .hover(|row| row.bg(palette.bg_hover))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    on_pick(this, ix, window, cx);
                                }))
                                .child(label)
                        })),
                )
            });

        Some(
            div()
                .id("connect-dialog-backdrop")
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
