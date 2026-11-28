use gpui_kit::base::input::InputEditorStyle;
use gpui_kit::{
    App, ClickEvent, Div, ElementId, IntoElement, MouseButton, MouseDownEvent, SharedString,
    Window, div, prelude::*, px, rgb, rgba,
};

use crate::theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TEXT, TEXT_DIM};

/// Line height for single-line inputs. With 2 px vertical padding this fills the
/// 24 px inner height of a 26 px bordered field exactly, so glyphs stay centred.
pub const INPUT_LINE_H: f32 = 20.;

/// The colours single-line inputs paint with.
///
/// Base never projects a style on its own, so its fallback would paint the text,
/// caret and selection in the light theme's colours.
pub fn input_style() -> InputEditorStyle {
    InputEditorStyle {
        foreground: rgb(TEXT).into(),
        muted_foreground: rgb(TEXT_DIM).into(),
        background: rgb(BG).into(),
        border: rgb(BORDER).into(),
        selection: rgba(0x3b82f659).into(),
        caret: rgb(TEXT).into(),
        ..Default::default()
    }
}

/// A flat form section: small caps label, no card chrome or separators.
/// Spacing between sections comes from the parent container's gap.
pub fn form_section(label: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT_DIM))
                .child(label),
        )
        .child(content)
}

/// A flat, borderless form group used inside compact dialogs.
pub fn form_group(content: impl IntoElement) -> Div {
    div().flex().flex_col().gap_1().child(content)
}

/// One row in a deferred context menu.
pub fn context_item(
    id: (&'static str, usize),
    label: impl Into<SharedString>,
    trailing: impl Into<SharedString>,
    enabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .mx(px(3.))
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded_sm()
        .text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(rgb(PANEL_HI)))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .when(!enabled, |this| this.opacity(0.5))
        .child(label.into())
        .child(div().text_color(rgb(TEXT_DIM)).child(trailing.into()))
}

/// A divider between groups of context-menu rows.
pub fn context_separator() -> impl IntoElement {
    div().h(px(1.)).mx(px(6.)).my(px(3.)).bg(rgb(BORDER))
}

/// A small dim heading inside a context menu.
pub fn context_heading(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px_2()
        .pt_1()
        .pb(px(2.))
        .text_xs()
        .text_color(rgb(TEXT_DIM))
        .child(label.into())
}

pub fn radio_option(
    id: impl Into<ElementId>,
    label: &'static str,
    selected: bool,
    disabled: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(2.))
        .rounded_sm()
        .when(disabled, |this| {
            this.text_color(rgb(TEXT_DIM)).opacity(0.55)
        })
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(rgb(PANEL_HI)))
                .on_mouse_down(MouseButton::Left, on_click)
        })
        .child(
            div()
                .size(px(14.))
                .flex_none()
                .rounded_full()
                .border_1()
                .border_color(rgb(if selected { ACCENT } else { BORDER }))
                .bg(rgb(if selected { ACCENT } else { PANEL }))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |this| {
                    this.child(div().size(px(5.)).rounded_full().bg(rgb(0xffffff)))
                }),
        )
        .child(div().text_sm().text_color(rgb(TEXT)).child(label))
}

pub fn checkbox(
    id: impl Into<ElementId>,
    label: &'static str,
    checked: bool,
    disabled: bool,
    on_click: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_1()
        .py(px(2.))
        .rounded_sm()
        .when(disabled, |this| {
            this.text_color(rgb(TEXT_DIM)).opacity(0.55)
        })
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(rgb(PANEL_HI)))
                .on_mouse_down(MouseButton::Left, on_click)
        })
        .child(
            div()
                .size(px(14.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_1()
                .border_color(rgb(if checked { ACCENT } else { BORDER }))
                .bg(rgb(if checked { ACCENT } else { PANEL }))
                .text_size(px(10.))
                .text_color(rgb(0xffffff))
                .when(checked, |this| this.child("✓")),
        )
        .child(div().text_sm().text_color(rgb(TEXT)).child(label))
}

pub fn dialog_button(
    id: impl Into<ElementId>,
    label: SharedString,
    primary: bool,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(26.))
        .min_w(px(74.))
        .px_3()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(if primary { ACCENT } else { BORDER }))
        .bg(rgb(if primary { ACCENT } else { PANEL_HI }))
        .text_sm()
        .text_color(rgb(if primary { 0xffffff } else { TEXT }))
        .when(disabled, |this| this.opacity(0.45))
        .when(!disabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.border_color(rgb(ACCENT)).bg(rgb(0x2f333c)))
                .on_click(on_click)
        })
        .child(label)
}
