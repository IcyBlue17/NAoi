// Shared sizes and small building blocks for the app chrome, so every panel
// uses the same row heights, control heights and button styles.

use gpui_kit::{
    Div, ElementId, Entity, InteractiveElement, ParentElement, Role, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled, TestSupportExt,
    component::{
        Sizable, Size,
        input::{Input, InputState},
    },
    div,
    prelude::FluentBuilder,
    px,
};
use naoi_theme::ResolvedPalette;

/// A clickable element as built by the helpers below.
pub type El = gpui_kit::base::ObservedElement<Stateful<Div>>;

/// Height of the first row of a side panel (title or tabs).
pub const PANEL_HEADER_H: f32 = 36.0;
/// Height of the second row of a side panel (filters or actions).
pub const PANEL_TOOLBAR_H: f32 = 32.0;
/// Height of buttons, inputs and tabs inside panels and bars.
pub const CONTROL_H: f32 = 24.0;
/// Height of chips (tags, badges with actions).
pub const CHIP_H: f32 = 22.0;
/// Horizontal padding of panel rows and list items.
pub const PANEL_PX: f32 = 12.0;
/// Text size for controls.
pub const CONTROL_TEXT: f32 = 12.0;
/// Corner radius for controls.
pub const RADIUS: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// Bordered button on the editor background.
    Secondary,
    /// No border until hovered; muted text.
    Ghost,
    /// Filled with the accent colour.
    Primary,
    /// Bordered, red text.
    Danger,
}

/// A button with the shared height, padding and text size. Add `on_click`.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    palette: &ResolvedPalette,
) -> El {
    let label = label.into();
    let p = palette.clone();
    div()
        .id(id)
        .role(Role::Button)
        .test_support()
        .aria_label(label.clone())
        .cursor_pointer()
        .flex_shrink_0()
        .h(px(CONTROL_H))
        .px(px(8.0))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(RADIUS))
        .text_size(px(CONTROL_TEXT))
        .border_1()
        .map(|el| match kind {
            ButtonKind::Secondary => el
                .border_color(p.border)
                .bg(p.bg_surface)
                .text_color(p.text)
                .hover(move |s| s.bg(p.bg_hover)),
            ButtonKind::Ghost => el
                .border_color(gpui_kit::transparent_black())
                .text_color(p.text_muted)
                .hover(move |s| s.bg(p.bg_hover).text_color(p.text)),
            ButtonKind::Danger => el
                .border_color(p.danger.alpha(0.5))
                .bg(p.bg_surface)
                .text_color(p.danger)
                .hover(move |s| s.bg(p.danger.alpha(0.08))),
            ButtonKind::Primary => el
                .border_color(p.accent)
                .bg(p.accent)
                .text_color(p.accent_text)
                .hover(move |s| s.opacity(0.9)),
        })
        .child(label)
}

/// A toggle button: accent outline and fill when on.
pub fn toggle_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on: bool,
    palette: &ResolvedPalette,
) -> El {
    let p = palette.clone();
    button(id, label, ButtonKind::Secondary, palette)
        .aria_selected(on)
        .when(on, move |el| {
            el.border_color(p.accent)
                .bg(p.selection)
                .text_color(p.accent)
        })
}

/// A tab in a panel header or filter row.
pub fn tab(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    palette: &ResolvedPalette,
) -> El {
    let label = label.into();
    let p = palette.clone();
    div()
        .id(id)
        .role(Role::Tab)
        .test_support()
        .aria_label(label.clone())
        .aria_selected(active)
        .cursor_pointer()
        .flex_shrink_0()
        .h(px(CHIP_H))
        .px(px(7.0))
        .flex()
        .items_center()
        .rounded(px(RADIUS))
        .text_size(px(CONTROL_TEXT))
        .when(active, |el| el.bg(p.selection))
        .text_color(if active { p.accent } else { p.text_muted })
        .hover(move |s| s.bg(p.bg_hover))
        .child(label)
}

/// The bordered box an [`input`] sits in.
pub fn input_box(palette: &ResolvedPalette) -> Div {
    div()
        .h(px(CONTROL_H))
        .px(px(2.0))
        .flex()
        .items_center()
        .rounded(px(RADIUS))
        .bg(palette.bg_surface)
        .border_1()
        .border_color(palette.border)
        .overflow_hidden()
}

/// A compact single line input that fits in [`input_box`].
pub fn input(state: &Entity<InputState>) -> Input {
    Input::new(state).with_size(Size::XSmall).appearance(false)
}

/// First row of a side panel.
pub fn panel_header(palette: &ResolvedPalette) -> Div {
    div()
        .h(px(PANEL_HEADER_H))
        .flex_shrink_0()
        .px(px(PANEL_PX))
        .border_b_1()
        .border_color(palette.border)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
}

/// Second row of a side panel.
pub fn panel_toolbar(palette: &ResolvedPalette) -> Div {
    div()
        .h(px(PANEL_TOOLBAR_H))
        .flex_shrink_0()
        .px(px(PANEL_PX - 4.0))
        .border_b_1()
        .border_color(palette.border)
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(4.0))
}

/// Muted small caption above a group of list items.
pub fn group_label(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    palette: &ResolvedPalette,
) -> El {
    let label = label.into();
    div()
        .id(id)
        .test_support()
        .aria_label(label.clone())
        .px(px(PANEL_PX))
        .pt(px(12.0))
        .pb(px(4.0))
        .text_size(px(11.0))
        .text_color(palette.text_muted)
        .child(label)
}

/// One pixel vertical rule used between groups of controls.
pub fn vrule(palette: &ResolvedPalette) -> Div {
    div()
        .w(px(1.0))
        .h(px(14.0))
        .flex_shrink_0()
        .bg(palette.border)
}

/// A keyboard shortcut hint such as `Ctrl+F`.
pub fn kbd(text: impl Into<SharedString>, palette: &ResolvedPalette) -> Div {
    div()
        .flex_shrink_0()
        .px(px(5.0))
        .h(px(18.0))
        .flex()
        .items_center()
        .rounded(px(3.0))
        .border_1()
        .border_color(palette.border)
        .bg(palette.bg_surface)
        .text_size(px(10.5))
        .text_color(palette.text_muted)
        .child(text.into())
}
