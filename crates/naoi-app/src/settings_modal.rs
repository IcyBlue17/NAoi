use gpui_kit::{
    App, AppContext, BoxShadow, Context, Entity, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Role, StatefulInteractiveElement, Styled, TestSupportExt, Window,
    component::input::{Input, InputState},
    div, point, prelude::FluentBuilder, px,
};
use naoi_s3::{CredentialStore, S3Credentials};
use naoi_store::{AppSettings, ImageMode, ThemeSetting};
use naoi_theme::ResolvedPalette;
use std::sync::Arc;

pub struct SettingsDraftOutput {
    pub settings: AppSettings,
    pub credentials: Option<S3Credentials>,
    pub clear_credentials: bool,
}

pub struct SettingsModalState {
    pub open: bool,
    pub theme_mode: ThemeSetting,
    pub focus_paragraph_mode: bool,
    pub typewriter_mode: bool,
    pub image_mode: ImageMode,
    pub path_style: bool,
    pub compress_webp: bool,
    pub error_message: Option<String>,
    pub local_dir_input: Entity<InputState>,
    pub s3_endpoint_input: Entity<InputState>,
    pub s3_region_input: Entity<InputState>,
    pub s3_bucket_input: Entity<InputState>,
    pub s3_cdn_input: Entity<InputState>,
    pub s3_key_template_input: Entity<InputState>,
    pub s3_max_edge_input: Entity<InputState>,
    pub s3_access_key_input: Entity<InputState>,
    pub s3_secret_key_input: Entity<InputState>,
    pub custom_ignore_input: Entity<InputState>,
}

impl SettingsModalState {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            open: false,
            theme_mode: ThemeSetting::Day,
            focus_paragraph_mode: false,
            typewriter_mode: false,
            image_mode: ImageMode::Local,
            path_style: false,
            compress_webp: true,
            error_message: None,
            local_dir_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("./{article_stem}")),
            s3_endpoint_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("https://s3.example.com")),
            s3_region_input: cx.new(|cx| InputState::new(window, cx).placeholder("us-east-1")),
            s3_bucket_input: cx.new(|cx| InputState::new(window, cx).placeholder("my-bucket")),
            s3_cdn_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("https://cdn.example.com")),
            s3_key_template_input: cx.new(|cx| {
                InputState::new(window, cx).placeholder("{year}/{month}/{hash}.{ext}")
            }),
            s3_max_edge_input: cx.new(|cx| InputState::new(window, cx).placeholder("1920")),
            s3_access_key_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("Access Key ID")),
            s3_secret_key_input: cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder("Secret Access Key")
                    .masked(true)
            }),
            custom_ignore_input: cx
                .new(|cx| InputState::new(window, cx).placeholder("private/**, *.bak.md")),
        }
    }

    pub fn open_with(
        &mut self,
        settings: &AppSettings,
        cred_store: &Arc<dyn CredentialStore>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.open = true;
        self.theme_mode = settings.theme_mode;
        self.focus_paragraph_mode = settings.focus_paragraph_mode;
        self.typewriter_mode = settings.typewriter_mode;
        self.image_mode = settings.image_mode;
        self.path_style = settings.s3.path_style;
        self.compress_webp = settings.s3.compress_webp;
        self.error_message = None;

        let local_dir = settings.local_image_dir_template.clone();
        self.local_dir_input
            .update(cx, |s, cx| s.set_value(local_dir, window, cx));

        let endpoint = settings.s3.endpoint.clone();
        self.s3_endpoint_input
            .update(cx, |s, cx| s.set_value(endpoint, window, cx));

        let region = settings.s3.region.clone();
        self.s3_region_input
            .update(cx, |s, cx| s.set_value(region, window, cx));

        let bucket = settings.s3.bucket.clone();
        self.s3_bucket_input
            .update(cx, |s, cx| s.set_value(bucket, window, cx));

        let cdn = settings.s3.public_url_prefix.clone();
        self.s3_cdn_input
            .update(cx, |s, cx| s.set_value(cdn, window, cx));

        let key_tpl = settings.s3.key_template.clone();
        self.s3_key_template_input
            .update(cx, |s, cx| s.set_value(key_tpl, window, cx));

        let max_edge = settings.s3.max_edge_px.to_string();
        self.s3_max_edge_input
            .update(cx, |s, cx| s.set_value(max_edge, window, cx));

        let ignores = settings.custom_ignore_patterns.join(", ");
        self.custom_ignore_input
            .update(cx, |s, cx| s.set_value(ignores, window, cx));

        let creds = cred_store.load().ok().flatten();
        let ak = creds
            .as_ref()
            .map(|c| c.access_key_id.clone())
            .unwrap_or_default();
        let sk = creds
            .as_ref()
            .map(|c| c.secret_access_key.clone())
            .unwrap_or_default();
        self.s3_access_key_input
            .update(cx, |s, cx| s.set_value(ak, window, cx));
        self.s3_secret_key_input
            .update(cx, |s, cx| s.set_value(sk, window, cx));
    }

    pub fn close(&mut self) {
        self.open = false;
        self.error_message = None;
    }

    pub fn collect_output(&mut self, base: &AppSettings, cx: &App) -> Result<SettingsDraftOutput, String> {
        let max_edge_str = self.s3_max_edge_input.read(cx).value().trim().to_string();
        let max_edge_px = if max_edge_str.is_empty() {
            1920
        } else {
            max_edge_str
                .parse::<u32>()
                .map_err(|_| "最长边像素必须为非负整数".to_string())?
        };

        let local_tpl_raw = self.local_dir_input.read(cx).value().trim().to_string();
        let local_image_dir_template = if local_tpl_raw.is_empty() {
            "./{article_stem}".to_string()
        } else {
            local_tpl_raw
        };

        let key_tpl_raw = self.s3_key_template_input.read(cx).value().trim().to_string();
        let key_template = if key_tpl_raw.is_empty() {
            "{year}/{month}/{hash}.{ext}".to_string()
        } else {
            key_tpl_raw
        };

        let ignore_raw = self.custom_ignore_input.read(cx).value().to_string();
        let custom_ignore_patterns: Vec<String> = ignore_raw
            .split([',', '\n'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect();

        let ak = self.s3_access_key_input.read(cx).value().trim().to_string();
        let sk = self.s3_secret_key_input.read(cx).value().trim().to_string();
        let (credentials, clear_credentials) = if ak.is_empty() && sk.is_empty() {
            (None, true)
        } else if ak.is_empty() || sk.is_empty() {
            return Err("请同时填写 Access Key ID 与 Secret Access Key".to_string());
        } else {
            (Some(S3Credentials::new(ak, sk)), false)
        };

        let mut next = base.clone();
        next.theme_mode = self.theme_mode;
        next.focus_paragraph_mode = self.focus_paragraph_mode;
        next.typewriter_mode = self.typewriter_mode;
        next.custom_ignore_patterns = custom_ignore_patterns;
        next.image_mode = self.image_mode;
        next.local_image_dir_template = local_image_dir_template;
        next.s3.endpoint = self.s3_endpoint_input.read(cx).value().trim().to_string();
        next.s3.region = self.s3_region_input.read(cx).value().trim().to_string();
        next.s3.bucket = self.s3_bucket_input.read(cx).value().trim().to_string();
        next.s3.public_url_prefix = self.s3_cdn_input.read(cx).value().trim().to_string();
        next.s3.path_style = self.path_style;
        next.s3.compress_webp = self.compress_webp;
        next.s3.max_edge_px = max_edge_px;
        next.s3.key_template = key_template;

        Ok(SettingsDraftOutput {
            settings: next,
            credentials,
            clear_credentials,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render<V: gpui_kit::Render>(
        &self,
        palette: &ResolvedPalette,
        on_close: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_save: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
        on_mutate: impl Fn(&mut V, Box<dyn FnOnce(&mut SettingsModalState)>, &mut Context<V>) + 'static,
        cx: &mut Context<V>,
    ) -> Option<gpui_kit::AnyElement> {
        if !self.open {
            return None;
        }

        let on_close = std::rc::Rc::new(on_close);
        let on_close_backdrop = {
            let on_close = on_close.clone();
            cx.listener(move |this, _, window, cx| {
                on_close(this, window, cx);
            })
        };
        let on_close_btn = cx.listener(move |this, _, window, cx| {
            on_close(this, window, cx);
        });
        let on_save_btn = cx.listener(move |this, _, window, cx| {
            on_save(this, window, cx);
        });
        let on_mutate = std::rc::Rc::new(on_mutate);

        let panel = div()
            .id("settings-modal")
            .test_support()
            .key_context("NaoiSettingsModal")
            .w(px(600.0))
            .max_w(px(600.0))
            .max_h(px(710.0))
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
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            // Header
            .child(
                div()
                    .px(px(16.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(palette.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(14.0)).text_color(palette.text).child("设置"))
                    .child(
                        div()
                            .id("settings-close-btn")
                            .role(Role::Button)
                            .test_support()
                            .aria_label("关闭")
                            .cursor_pointer()
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .hover(|s| s.bg(palette.bg_hover).text_color(palette.text))
                            .on_click(on_close_btn)
                            .child("关闭"),
                    ),
            )
            // Scrollable form body
            .child(
                div()
                    .id("settings-scroll-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(16.0))
                    .py(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(7.0))
                    .text_size(px(12.0))
                    // Writing & Appearance section
                    .child(section_title("界面与写作", palette))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(14.0))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().text_color(palette.text_muted).child("主题配色"))
                                    .child({
                                        let on_m = on_mutate.clone();
                                        toggle_chip(
                                            "settings-theme-day",
                                            "日间",
                                            self.theme_mode == ThemeSetting::Day,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(|m| m.theme_mode = ThemeSetting::Day),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    })
                                    .child({
                                        let on_m = on_mutate.clone();
                                        toggle_chip(
                                            "settings-theme-night",
                                            "夜间",
                                            self.theme_mode == ThemeSetting::Night,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(|m| m.theme_mode = ThemeSetting::Night),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().text_color(palette.text_muted).child("段落聚焦"))
                                    .child({
                                        let on_m = on_mutate.clone();
                                        let cur = self.focus_paragraph_mode;
                                        toggle_switch(
                                            "settings-paragraph-focus",
                                            "段落聚焦",
                                            cur,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(move |m| m.focus_paragraph_mode = !cur),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().text_color(palette.text_muted).child("打字机居中"))
                                    .child({
                                        let on_m = on_mutate.clone();
                                        let cur = self.typewriter_mode;
                                        toggle_switch(
                                            "settings-typewriter-mode",
                                            "打字机居中",
                                            cur,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(move |m| m.typewriter_mode = !cur),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    }),
                            ),
                    )
                    .child(
                        setting_row(
                            "忽略规则",
                            input_box(
                                "settings-ignore-input",
                                "忽略规则",
                                &self.custom_ignore_input,
                                palette,
                            ),
                            palette,
                        ),
                    )
                    // Images section
                    .child(section_title("图片存储", palette))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(120.0)).text_color(palette.text_muted).child("图片模式"))
                                    .child({
                                        let on_m = on_mutate.clone();
                                        toggle_chip(
                                            "settings-image-mode-local",
                                            "本地",
                                            self.image_mode == ImageMode::Local,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(|m| m.image_mode = ImageMode::Local),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    })
                                    .child({
                                        let on_m = on_mutate.clone();
                                        toggle_chip(
                                            "settings-image-mode-s3",
                                            "S3",
                                            self.image_mode == ImageMode::S3,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(|m| m.image_mode = ImageMode::S3),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(input_box(
                                        "settings-local-dir-input",
                                        "本地目录模板",
                                        &self.local_dir_input,
                                        palette,
                                    )),
                            ),
                    )
                    // S3 section
                    .child(section_title("S3 配置", palette))
                    .child(setting_row(
                        "Endpoint",
                        input_box(
                            "settings-s3-endpoint",
                            "Endpoint",
                            &self.s3_endpoint_input,
                            palette,
                        ),
                        palette,
                    ))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(56.0)).text_color(palette.text_muted).child("Region"))
                                    .child(div().flex_1().min_w_0().child(input_box(
                                        "settings-s3-region",
                                        "Region",
                                        &self.s3_region_input,
                                        palette,
                                    ))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(div().w(px(56.0)).text_color(palette.text_muted).child("Bucket"))
                                    .child(div().flex_1().min_w_0().child(input_box(
                                        "settings-s3-bucket",
                                        "Bucket",
                                        &self.s3_bucket_input,
                                        palette,
                                    ))),
                            ),
                    )
                    .child(setting_row(
                        "CDN 前缀",
                        input_box("settings-s3-cdn", "CDN 前缀", &self.s3_cdn_input, palette),
                        palette,
                    ))
                    .child(setting_row(
                        "对象路径模板",
                        input_box(
                            "settings-s3-key-template",
                            "对象路径模板",
                            &self.s3_key_template_input,
                            palette,
                        ),
                        palette,
                    ))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().text_color(palette.text_muted).child("Path Style"))
                                    .child({
                                        let on_m = on_mutate.clone();
                                        let cur = self.path_style;
                                        toggle_switch(
                                            "settings-s3-path-style",
                                            "Path Style",
                                            cur,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(this, Box::new(move |m| m.path_style = !cur), cx);
                                            },
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().text_color(palette.text_muted).child("WebP 压缩"))
                                    .child({
                                        let on_m = on_mutate.clone();
                                        let cur = self.compress_webp;
                                        toggle_switch(
                                            "settings-s3-webp",
                                            "WebP 压缩",
                                            cur,
                                            palette,
                                            move |this, _, cx| {
                                                on_m(
                                                    this,
                                                    Box::new(move |m| m.compress_webp = !cur),
                                                    cx,
                                                );
                                            },
                                            cx,
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(div().text_color(palette.text_muted).child("最长边"))
                                    .child(div().flex_1().min_w_0().child(input_box(
                                        "settings-s3-max-edge",
                                        "最长边像素",
                                        &self.s3_max_edge_input,
                                        palette,
                                    ))),
                            ),
                    )
                    .child(setting_row(
                        "Access Key ID",
                        input_box(
                            "settings-s3-access-key",
                            "Access Key ID",
                            &self.s3_access_key_input,
                            palette,
                        ),
                        palette,
                    ))
                    .child(setting_row(
                        "Secret Access Key",
                        input_box(
                            "settings-s3-secret-key",
                            "Secret Access Key",
                            &self.s3_secret_key_input,
                            palette,
                        ),
                        palette,
                    ))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(palette.text_muted)
                            .child("密钥仅保存在系统钥匙串，不会写入配置文件"),
                    ),
            )
            // Footer
            .child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .border_t_1()
                    .border_color(palette.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.0))
                            .text_color(palette.alert_caution)
                            .when_some(self.error_message.clone(), |el, msg| el.child(msg)),
                    )
                    .child(
                        div()
                            .id("settings-save-btn")
                            .role(Role::Button)
                            .test_support()
                            .aria_label("保存设置")
                            .cursor_pointer()
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(4.0))
                            .bg(palette.accent)
                            .text_color(palette.bg_editor)
                            .text_size(px(12.0))
                            .on_click(on_save_btn)
                            .child("保存设置"),
                    ),
            );

        Some(
            div()
                .id("settings-backdrop")
                .test_support()
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .items_center()
                .on_mouse_down(MouseButton::Left, on_close_backdrop)
                .child(panel)
                .into_any_element(),
        )
    }
}

fn section_title(label: &'static str, palette: &ResolvedPalette) -> impl IntoElement {
    div()
        .pt(px(4.0))
        .pb(px(2.0))
        .border_b_1()
        .border_color(palette.border.alpha(0.6))
        .text_size(px(12.0))
        .text_color(palette.text)
        .child(label)
}

fn setting_row(
    label: &'static str,
    control: impl IntoElement,
    palette: &ResolvedPalette,
) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .w(px(120.0))
                .flex_shrink_0()
                .text_color(palette.text_muted)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(control))
}

fn input_box(
    id: &'static str,
    aria: &'static str,
    state: &Entity<InputState>,
    palette: &ResolvedPalette,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .bg(palette.bg_editor)
        .border_1()
        .border_color(palette.border)
        .child(
            Input::new(state)
                .id(id)
                .aria_label(aria)
                .appearance(false),
        )
}

fn toggle_chip<V: gpui_kit::Render>(
    id: &'static str,
    label: &'static str,
    active: bool,
    palette: &ResolvedPalette,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Button)
        .test_support()
        .aria_label(label)
        .aria_selected(active)
        .cursor_pointer()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(if active { palette.accent } else { palette.border })
        .bg(if active {
            palette.selection
        } else {
            palette.bg_editor
        })
        .text_color(if active { palette.accent } else { palette.text })
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }))
        .child(label)
}

fn toggle_switch<V: gpui_kit::Render>(
    id: &'static str,
    aria: &'static str,
    checked: bool,
    palette: &ResolvedPalette,
    on_click: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Switch)
        .test_support()
        .aria_label(aria)
        .aria_selected(checked)
        .cursor_pointer()
        .self_start()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(if checked { palette.accent } else { palette.border })
        .bg(if checked {
            palette.selection
        } else {
            palette.bg_editor
        })
        .text_color(if checked {
            palette.accent
        } else {
            palette.text_muted
        })
        .hover(|s| s.bg(palette.bg_hover))
        .on_click(cx.listener(move |this, _, window, cx| {
            on_click(this, window, cx);
        }))
        .child(if checked { "已开启" } else { "已关闭" })
}
