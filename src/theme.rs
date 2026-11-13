use gpui_kit::{App, IntoElement, SharedString, Window, div, prelude::*, px, rgb};

pub const TITLEBAR: u32 = 0x121316;
pub const BG: u32 = 0x17181c;
pub const PANEL: u32 = 0x1c1e23;
pub const PANEL_HI: u32 = 0x262930;
pub const BORDER: u32 = 0x2a2d35;
pub const TEXT: u32 = 0xd4d7de;
pub const TEXT_DIM: u32 = 0x7f8594;
pub const ACCENT: u32 = 0x3b82f6;

// Cue table row states.
pub const ROW_SELECTED: u32 = 0x213c2c;
pub const ROW_ACTIVE: u32 = 0x3a3620;

pub const UI_FONT: &str = "Inter";
pub const TAG_FONT: &str = "Consolas";

// Layout (px). The render() height math uses these.
pub const TITLEBAR_H: f32 = 32.;
pub const SIDE_W: f32 = 342.;
pub const TABLE_H: f32 = 260.;
pub const TRANSPORT_H: f32 = 41.;
pub const STATUS_H: f32 = 25.;
pub const GLOBAL_H: f32 = 10.;
pub const TOOLBAR_H: f32 = 30.;
pub const TOOLBAR_W: f32 = 40.;
pub const TIMELINE_PANEL_H: f32 = 180.;
pub const CUE_EDITOR_H: f32 = 120.;
pub const CUE_EDITOR_HEADER_H: f32 = 24.;

pub fn cell(width: f32, text: impl Into<SharedString>) -> gpui_kit::Div {
    div().w(px(width)).flex_none().child(text.into())
}

pub fn button(
    id: &'static str,
    label: &'static str,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .rounded_sm()
        .bg(rgb(PANEL_HI))
        .border_1()
        .border_color(rgb(BORDER))
        .text_xs()
        .text_color(rgb(TEXT))
        .cursor_pointer()
        .hover(|s| s.border_color(rgb(ACCENT)).bg(rgb(0x2f333c)))
        .on_click(on_click)
        .child(label)
}
