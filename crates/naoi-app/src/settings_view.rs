// Settings sheet: theme, copy format and the list of buckets with their keys.

use crate::app::NaoiApp;
use crate::links::LinkFormat;
use crate::settings::{AppSettings, Profile};
use crate::ui::{self, ButtonKind};
use gpui_kit::{
    App, AppContext, BoxShadow, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription, TestSupportExt,
    Window,
    component::input::{InputEvent, InputState},
    div, point,
    prelude::FluentBuilder,
    px,
};
use naoi_s3::{
    CredentialVault, KEY_TEMPLATE_VARS, KeyVars, MemoryCredentialStore, S3Credentials, S3Uploader,
    format_object_key,
};
use naoi_theme::{ResolvedPalette, ThemeMode};
use std::collections::HashMap;
use std::sync::Arc;

const CONTROL_H: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Storage,
}

impl SettingsTab {
    pub const ALL: [SettingsTab; 2] = [Self::Storage, Self::General];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Storage => "存储",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::General => "settings-tab-general",
            Self::Storage => "settings-tab-storage",
        }
    }
}

struct Inputs {
    name: Entity<InputState>,
    endpoint: Entity<InputState>,
    region: Entity<InputState>,
    bucket: Entity<InputState>,
    cdn: Entity<InputState>,
    template: Entity<InputState>,
    max_edge: Entity<InputState>,
    access_key: Entity<InputState>,
    secret_key: Entity<InputState>,
}

pub struct SettingsView {
    pub open: bool,
    pub tab: SettingsTab,
    pub theme_mode: ThemeMode,
    pub copy_format: LinkFormat,
    pub profiles: Vec<Profile>,
    pub selected: Option<usize>,
    /// Keys as typed, by profile id. Profiles never shown keep their stored keys.
    creds: HashMap<String, (String, String)>,
    removed: Vec<String>,
    vault: Option<Arc<dyn CredentialVault>>,
    pub error: Option<String>,
    pub test_result: Option<(bool, String)>,
    testing: bool,
    inputs: Inputs,
}

fn text_input(window: &mut Window, cx: &mut App, placeholder: &'static str) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
}

fn read(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            open: false,
            tab: SettingsTab::Storage,
            theme_mode: ThemeMode::Day,
            copy_format: LinkFormat::Markdown,
            profiles: Vec::new(),
            selected: None,
            creds: HashMap::new(),
            removed: Vec::new(),
            vault: None,
            error: None,
            test_result: None,
            testing: false,
            inputs: Inputs {
                name: text_input(window, cx, "博客图床"),
                endpoint: text_input(window, cx, "https://<account>.r2.cloudflarestorage.com"),
                region: text_input(window, cx, "auto"),
                bucket: text_input(window, cx, "blog-images"),
                cdn: text_input(window, cx, "img.example.com"),
                template: text_input(window, cx, naoi_s3::DEFAULT_KEY_TEMPLATE),
                max_edge: text_input(window, cx, "1920"),
                access_key: text_input(window, cx, "Access Key ID"),
                secret_key: cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Secret Access Key")
                        .masked(true)
                }),
            },
        }
    }

    /// Redraws the key preview while the template is edited.
    pub fn subscribe(&self, cx: &mut Context<NaoiApp>) -> Vec<Subscription> {
        vec![
            cx.subscribe(&self.inputs.template, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            }),
        ]
    }

    pub fn open(
        &mut self,
        settings: &AppSettings,
        vault: Arc<dyn CredentialVault>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.open = true;
        self.theme_mode = settings.theme_mode;
        self.copy_format = settings.copy_format;
        self.profiles = settings.profiles.clone();
        self.creds.clear();
        self.removed.clear();
        self.vault = Some(vault);
        self.error = None;
        self.test_result = None;
        self.testing = false;
        self.tab = SettingsTab::Storage;
        self.selected = settings
            .profiles
            .iter()
            .position(|p| p.id == settings.active_profile)
            .or(if self.profiles.is_empty() {
                None
            } else {
                Some(0)
            });
        self.load_inputs(window, cx);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.vault = None;
        self.creds.clear();
    }

    fn stored_creds(&mut self, profile_id: &str) -> (String, String) {
        if let Some(c) = self.creds.get(profile_id) {
            return c.clone();
        }
        let loaded = self
            .vault
            .as_ref()
            .and_then(|v| v.store_for(profile_id).load().ok().flatten())
            .map(|c| (c.access_key_id, c.secret_access_key))
            .unwrap_or_default();
        self.creds.insert(profile_id.to_string(), loaded.clone());
        loaded
    }

    fn load_inputs(&mut self, window: &mut Window, cx: &mut App) {
        let Some(profile) = self.selected.and_then(|i| self.profiles.get(i)).cloned() else {
            return;
        };
        let (ak, sk) = self.stored_creds(&profile.id);
        let s3 = &profile.s3;
        let values = [
            (&self.inputs.name, profile.name.clone()),
            (&self.inputs.endpoint, s3.endpoint.clone()),
            (&self.inputs.region, s3.region.clone()),
            (&self.inputs.bucket, s3.bucket.clone()),
            (&self.inputs.cdn, s3.public_url_prefix.clone()),
            (&self.inputs.template, s3.key_template.clone()),
            (&self.inputs.max_edge, s3.max_edge_px.to_string()),
            (&self.inputs.access_key, ak),
            (&self.inputs.secret_key, sk),
        ];
        for (input, value) in values {
            input.update(cx, |s, cx| s.set_value(value, window, cx));
        }
    }

    /// Copies the form into the selected profile. Invalid numbers are kept as typed
    /// and reported by [`Self::validate`].
    fn commit_inputs(&mut self, cx: &App) {
        let Some(i) = self.selected else {
            return;
        };
        let Some(profile) = self.profiles.get_mut(i) else {
            return;
        };
        profile.name = read(&self.inputs.name, cx);
        profile.s3.endpoint = read(&self.inputs.endpoint, cx);
        profile.s3.region = read(&self.inputs.region, cx);
        profile.s3.bucket = read(&self.inputs.bucket, cx);
        profile.s3.public_url_prefix = read(&self.inputs.cdn, cx);
        profile.s3.key_template = read(&self.inputs.template, cx);
        if let Ok(n) = read(&self.inputs.max_edge, cx).parse::<u32>() {
            profile.s3.max_edge_px = n;
        }
        let id = profile.id.clone();
        self.creds.insert(
            id,
            (
                read(&self.inputs.access_key, cx),
                read(&self.inputs.secret_key, cx),
            ),
        );
    }

    pub fn select(&mut self, index: usize, window: &mut Window, cx: &mut App) {
        if self.selected == Some(index) {
            return;
        }
        self.commit_inputs(cx);
        self.selected = Some(index);
        self.test_result = None;
        self.load_inputs(window, cx);
    }

    pub fn add_profile(&mut self, window: &mut Window, cx: &mut App) {
        self.commit_inputs(cx);
        let mut n = self.profiles.len() + 1;
        let id = loop {
            let id = format!("bucket-{n}");
            if !self.profiles.iter().any(|p| p.id == id) && !self.removed.contains(&id) {
                break id;
            }
            n += 1;
        };
        self.creds
            .insert(id.clone(), (String::new(), String::new()));
        self.profiles.push(Profile::new(id, ""));
        self.selected = Some(self.profiles.len() - 1);
        self.tab = SettingsTab::Storage;
        self.test_result = None;
        self.load_inputs(window, cx);
    }

    pub fn remove_selected(&mut self, window: &mut Window, cx: &mut App) {
        let Some(i) = self.selected else {
            return;
        };
        if i >= self.profiles.len() {
            return;
        }
        let removed = self.profiles.remove(i);
        self.creds.remove(&removed.id);
        self.removed.push(removed.id);
        self.selected = if self.profiles.is_empty() {
            None
        } else {
            Some(i.min(self.profiles.len() - 1))
        };
        self.test_result = None;
        self.load_inputs(window, cx);
    }

    fn validate(&self, cx: &App) -> Result<(), String> {
        if self.selected.is_some() && read(&self.inputs.max_edge, cx).parse::<u32>().is_err() {
            return Err("最长边要填数字，0 表示不缩放".to_string());
        }
        for p in &self.profiles {
            let label = p.label();
            if !p.s3.is_configured() {
                return Err(format!("{label}：Endpoint、Region、Bucket 都要填"));
            }
            p.s3.endpoint_url().map_err(|e| format!("{label}：{e}"))?;
            if !p.s3.public_url_prefix.trim().is_empty() {
                p.s3.public_url("a.png")
                    .map_err(|e| format!("{label}：访问域名无效，{e}"))?;
            }
            format_object_key(&p.s3.key_template, &KeyVars::now(b"x", "x", "", "png"))
                .map_err(|e| format!("{label}：文件名规则无效，{e}"))?;
            if let Some((ak, sk)) = self.creds.get(&p.id)
                && ak.is_empty() != sk.is_empty()
            {
                return Err(format!("{label}：Access Key 和 Secret Key 要一起填"));
            }
        }
        Ok(())
    }

    /// Writes keys to the keyring. Called after [`Self::validate`].
    fn store_credentials(&self) -> anyhow::Result<()> {
        let Some(vault) = &self.vault else {
            return Ok(());
        };
        for (id, (ak, sk)) in &self.creds {
            let store = vault.store_for(id);
            if ak.is_empty() && sk.is_empty() {
                store.delete()?;
            } else {
                store.save(&S3Credentials::new(ak.clone(), sk.clone()))?;
            }
        }
        for id in &self.removed {
            store_delete(vault.as_ref(), id);
        }
        Ok(())
    }

    fn key_preview(&self, dir: &str, cx: &App) -> String {
        let template = read(&self.inputs.template, cx);
        match format_object_key(&template, &KeyVars::now(b"naoi", "Screenshot", dir, "webp")) {
            Ok(key) => key,
            Err(err) => format!("{err}"),
        }
    }
}

fn store_delete(vault: &dyn CredentialVault, id: &str) {
    let _ = vault.store_for(id).delete();
}

impl NaoiApp {
    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.settings_view.open {
            return;
        }
        self.settings_view.close();
        window.focus(&gpui_kit::Focusable::focus_handle(self, cx), cx);
        cx.notify();
    }

    pub fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = &mut self.settings_view;
        view.commit_inputs(cx);
        if let Err(msg) = view.validate(cx) {
            view.error = Some(msg);
            cx.notify();
            return;
        }
        if let Err(err) = view.store_credentials() {
            view.error = Some(format!("无法写入钥匙串：{err:#}"));
            cx.notify();
            return;
        }
        let selected_id = view
            .selected
            .and_then(|i| view.profiles.get(i))
            .map(|p| p.id.clone());
        let old_active = self.settings.active().cloned();
        let mut next = self.settings.clone();
        next.profiles = view.profiles.clone();
        next.copy_format = view.copy_format;
        if old_active.is_none()
            && let Some(id) = selected_id
        {
            next.active_profile = id;
        }
        next.fix_active();
        let theme_changed = next.theme_mode != view.theme_mode;
        next.theme_mode = view.theme_mode;
        if let Err(err) = next.save(&self.paths) {
            self.settings_view.error = Some(format!("无法保存设置：{err:#}"));
            cx.notify();
            return;
        }
        self.settings = next;
        if theme_changed {
            let mode = self.settings.theme_mode;
            self.set_theme(mode, cx);
        }
        // The bucket, its keys or its URL may have changed: list it again.
        self.load_profile(cx);
        self.refresh_menus(cx);
        self.close_settings(window, cx);
    }

    fn test_connection(&mut self, cx: &mut Context<Self>) {
        let view = &mut self.settings_view;
        view.commit_inputs(cx);
        let Some(profile) = view.selected.and_then(|i| view.profiles.get(i)).cloned() else {
            return;
        };
        let (ak, sk) = view.creds.get(&profile.id).cloned().unwrap_or_default();
        if ak.is_empty() || sk.is_empty() {
            view.test_result = Some((false, "先填 Access Key 和 Secret Key".to_string()));
            cx.notify();
            return;
        }
        let store = Arc::new(MemoryCredentialStore::with_credentials(S3Credentials::new(
            ak, sk,
        )));
        let uploader = match S3Uploader::new(profile.s3.clone(), store) {
            Ok(u) => u,
            Err(err) => {
                view.test_result = Some((false, format!("{err:#}")));
                cx.notify();
                return;
            }
        };
        view.testing = true;
        view.test_result = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { uploader.test_connection() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.settings_view.testing = false;
                this.settings_view.test_result = Some(match result {
                    Ok(()) => (true, "连接正常，可以列出 bucket".to_string()),
                    Err(err) => (
                        false,
                        format!("{err:#}")
                            .lines()
                            .next()
                            .unwrap_or_default()
                            .to_string(),
                    ),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn render_settings(
        &mut self,
        p: &ResolvedPalette,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui_kit::AnyElement> {
        if !self.settings_view.open {
            return None;
        }
        let view = &self.settings_view;

        let mut nav = div()
            .w(px(108.0))
            .flex_shrink_0()
            .py(px(10.0))
            .px(px(8.0))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .bg(p.bg)
            .border_r_1()
            .border_color(p.border)
            .text_size(px(12.0));
        for tab in SettingsTab::ALL {
            let active = view.tab == tab;
            let hover = p.bg_hover;
            nav = nav.child(
                div()
                    .id(tab.id())
                    .test_support()
                    .aria_label(tab.label())
                    .aria_selected(active)
                    .cursor_pointer()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .when(active, |el| el.bg(p.selection).text_color(p.accent))
                    .when(!active, |el| {
                        el.text_color(p.text_muted).hover(move |s| s.bg(hover))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_view.tab = tab;
                        cx.notify();
                    }))
                    .child(tab.label()),
            );
        }

        let body = match view.tab {
            SettingsTab::General => self.render_general(p, cx).into_any_element(),
            SettingsTab::Storage => self.render_storage(p, cx).into_any_element(),
        };
        let view = &self.settings_view;

        let footer_msg = if let Some(err) = &view.error {
            Some((err.clone(), p.danger))
        } else if view.testing {
            Some(("正在测试…".to_string(), p.text_muted))
        } else {
            view.test_result
                .as_ref()
                .map(|(ok, msg)| (msg.clone(), if *ok { p.success } else { p.danger }))
        };

        let panel = div()
            .id("settings")
            .test_support()
            .key_context("NaoiSettings")
            .w(px(700.0))
            .max_w_full()
            .h_full()
            .max_h(px(860.0))
            .bg(p.bg_surface)
            .border_1()
            .border_color(p.border)
            .rounded(px(10.0))
            .shadow(vec![BoxShadow {
                color: p.shadow_overlay,
                offset: point(px(0.0), px(10.0)),
                blur_radius: px(30.0),
                spread_radius: px(0.0),
                inset: false,
            }])
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(44.0))
                    .px(px(16.0))
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(p.border)
                    .flex()
                    .items_center()
                    .text_size(px(14.0))
                    .child("设置"),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .child(nav)
                    .child(body),
            )
            .child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex_shrink_0()
                    .border_t_1()
                    .border_color(p.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("settings-message")
                            .test_support()
                            .aria_label(
                                footer_msg.as_ref().map(|m| m.0.clone()).unwrap_or_default(),
                            )
                            .flex_1()
                            .min_w_0()
                            .text_size(px(12.0))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .when_some(footer_msg, |el, (msg, color)| {
                                el.text_color(color).child(msg)
                            }),
                    )
                    .child(
                        ui::button("settings-cancel", "取消", ButtonKind::Ghost, p)
                            .h(px(CONTROL_H))
                            .px(px(12.0))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
                            ),
                    )
                    .child(
                        ui::button("settings-save", "保存", ButtonKind::Primary, p)
                            .h(px(CONTROL_H))
                            .px(px(16.0))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save_settings(window, cx)),
                            ),
                    ),
            );

        Some(
            div()
                .id("settings-backdrop")
                .test_support()
                .absolute()
                .inset_0()
                .bg(p.shadow_overlay)
                .flex()
                .justify_center()
                .items_center()
                .p(px(16.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_settings(window, cx)),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_general(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let view = &self.settings_view;
        let mut themes = div().flex().flex_row().gap(px(6.0));
        for (mode, label, id) in [
            (ThemeMode::Day, "日间", "settings-theme-day"),
            (ThemeMode::Night, "夜间", "settings-theme-night"),
        ] {
            themes = themes.child(
                ui::toggle_button(id, label, view.theme_mode == mode, p)
                    .h(px(CONTROL_H))
                    .px(px(12.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_view.theme_mode = mode;
                        cx.notify();
                    })),
            );
        }
        let mut formats = div().flex().flex_row().gap(px(6.0));
        for f in LinkFormat::ALL {
            formats = formats.child(
                ui::toggle_button(
                    SharedString::from(format!("settings-format-{}", f.label())),
                    f.label(),
                    view.copy_format == f,
                    p,
                )
                .h(px(CONTROL_H))
                .px(px(12.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings_view.copy_format = f;
                    cx.notify();
                })),
            );
        }
        body(p)
            .child(row("主题", themes, p))
            .child(row("上传后复制", formats, p))
            .child(row(
                "版本",
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(env!("CARGO_PKG_VERSION"))
                    .child(
                        ui::button(
                            "settings-check-update",
                            "检查更新",
                            ButtonKind::Secondary,
                            p,
                        )
                        .h(px(CONTROL_H))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.check_for_updates(true, window, cx);
                        })),
                    ),
                p,
            ))
    }

    fn render_storage(&self, p: &ResolvedPalette, cx: &mut Context<Self>) -> impl IntoElement {
        let view = &self.settings_view;
        let mut chips = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        for (i, profile) in view.profiles.iter().enumerate() {
            let label = if Some(i) == view.selected {
                // Show the name as it is being typed.
                let typed = read(&view.inputs.name, cx);
                if typed.is_empty() {
                    profile.label()
                } else {
                    typed
                }
            } else {
                profile.label()
            };
            chips = chips.child(
                ui::toggle_button(
                    SharedString::from(format!("settings-profile-{i}")),
                    label,
                    view.selected == Some(i),
                    p,
                )
                .h(px(CONTROL_H))
                .px(px(12.0))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.settings_view.select(i, window, cx);
                    cx.notify();
                })),
            );
        }
        chips = chips.child(
            ui::button("settings-add-profile", "添加存储", ButtonKind::Ghost, p)
                .h(px(CONTROL_H))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.settings_view.add_profile(window, cx);
                    cx.notify();
                })),
        );

        let mut out = body(p).child(chips);
        if view.selected.is_none() {
            return out.child(
                div()
                    .pt(px(12.0))
                    .text_color(p.text_muted)
                    .child("还没有存储，点「添加存储」。"),
            );
        }
        let Some(profile) = view.selected.and_then(|i| view.profiles.get(i)) else {
            return out;
        };
        let path_style = profile.s3.path_style;
        let webp = profile.s3.compress_webp;
        let i = &view.inputs;
        let mut vars = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .gap_x(px(12.0))
            .gap_y(px(2.0))
            .text_size(px(11.0))
            .text_color(p.text_muted);
        for (var, desc) in KEY_TEMPLATE_VARS {
            vars = vars.child(format!("{var} {desc}"));
        }
        let preview = view.key_preview(&self.settings.upload_dir, cx);

        out = out
            .child(section("连接", p))
            .child(row("名称", field("settings-name", &i.name, p), p))
            .child(row("Endpoint", field("settings-endpoint", &i.endpoint, p), p))
            .child(row("Region", field("settings-region", &i.region, p), p))
            .child(row("Bucket", field("settings-bucket", &i.bucket, p), p))
            .child(row(
                "路径风格",
                switch("settings-path-style", path_style, p).on_click(cx.listener(|this, _, _, cx| {
                    let v = &mut this.settings_view;
                    if let Some(p) = v.selected.and_then(|i| v.profiles.get_mut(i)) {
                        p.s3.path_style = !p.s3.path_style;
                    }
                    cx.notify();
                })),
                p,
            ))
            .child(hint("MinIO 和部分自建服务需要打开；AWS、R2、OSS 一般关着。", p))
            .child(row("Access Key", field("settings-access-key", &i.access_key, p), p))
            .child(row("Secret Key", field("settings-secret-key", &i.secret_key, p), p))
            .child(hint("密钥只存在系统钥匙串里，不会写进配置文件。", p))
            .child(section("链接和文件名", p))
            .child(row("访问域名", field("settings-cdn", &i.cdn, p), p))
            .child(hint("自定义域名或 CDN 前缀，比如 img.example.com 或 cdn.example.com/blog。留空就用 bucket 地址。", p))
            .child(row("文件名规则", field("settings-template", &i.template, p), p))
            .child(div().pl(px(112.0)).child(vars))
            .child(
                div()
                    .id("settings-key-preview")
                    .test_support()
                    .aria_label(preview.clone())
                    .pl(px(112.0))
                    .text_size(px(11.0))
                    .text_color(p.text)
                    .child(format!("示例 {preview}")),
            )
            .child(section("图片处理", p))
            .child(row(
                "转成 WebP",
                switch("settings-webp", webp, p).on_click(cx.listener(|this, _, _, cx| {
                    let v = &mut this.settings_view;
                    if let Some(p) = v.selected.and_then(|i| v.profiles.get_mut(i)) {
                        p.s3.compress_webp = !p.s3.compress_webp;
                    }
                    cx.notify();
                })),
                p,
            ))
            .child(row("最长边像素", field("settings-max-edge", &i.max_edge, p), p))
            .child(hint("超过这个尺寸的图片会等比缩小，填 0 不缩放。GIF 保持原样。", p))
            .child(
                div()
                    .pt(px(8.0))
                    .flex()
                    .flex_row()
                    .gap(px(8.0))
                    .child(
                        ui::button("settings-test", "测试连接", ButtonKind::Secondary, p)
                            .h(px(CONTROL_H))
                            .px(px(12.0))
                            .on_click(cx.listener(|this, _, _, cx| this.test_connection(cx))),
                    )
                    .child(
                        ui::button("settings-remove-profile", "删除这个存储", ButtonKind::Danger, p)
                            .h(px(CONTROL_H))
                            .px(px(12.0))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.settings_view.remove_selected(window, cx);
                                cx.notify();
                            })),
                    ),
            );
        out
    }
}

fn body(p: &ResolvedPalette) -> gpui_kit::Stateful<gpui_kit::Div> {
    div()
        .id("settings-body")
        .flex_1()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(18.0))
        .py(px(14.0))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .text_size(px(12.0))
        .text_color(p.text)
}

fn section(title: &'static str, p: &ResolvedPalette) -> impl IntoElement {
    div()
        .pt(px(10.0))
        .text_size(px(11.0))
        .text_color(p.text_muted)
        .child(title)
}

fn row(label: &'static str, control: impl IntoElement, p: &ResolvedPalette) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .w(px(100.0))
                .flex_shrink_0()
                .text_color(p.text_muted)
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .child(control),
        )
}

fn hint(text: &'static str, p: &ResolvedPalette) -> impl IntoElement {
    div()
        .pl(px(112.0))
        .text_size(px(11.0))
        .text_color(p.text_muted)
        .child(text)
}

fn field(id: &'static str, state: &Entity<InputState>, p: &ResolvedPalette) -> impl IntoElement {
    ui::input_box(p)
        .w_full()
        .h(px(CONTROL_H))
        .px(px(4.0))
        .child(ui::input(state).id(id))
}

fn switch(id: &'static str, on: bool, p: &ResolvedPalette) -> ui::El {
    ui::toggle_button(id, if on { "开" } else { "关" }, on, p)
        .role(gpui_kit::Role::Switch)
        .h(px(CONTROL_H))
        .px(px(14.0))
}
