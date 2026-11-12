//! Placeholder toolbars and panels: the strips stand in for widgets that are
//! not implemented yet.

use gpui_kit::{IntoElement, div, prelude::*, px, rgb};

use crate::theme::*;

use super::Editor;

/// An empty horizontal toolbar strip: placeholder boxes stand in for buttons.
pub(super) fn placeholder_toolbar(id: &'static str, widths: &[f32]) -> impl IntoElement {
    div()
        .id(id)
        .h(px(TOOLBAR_H))
        .w_full()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(6.))
        .px_2()
        .bg(rgb(PANEL))
        .border_b_1()
        .border_color(rgb(BORDER))
        .children(widths.iter().map(|&width| {
            div()
                .w(px(width))
                .h(px(18.))
                .flex_none()
                .rounded_sm()
                .bg(rgb(PANEL_HI))
                .border_1()
                .border_color(rgb(BORDER))
        }))
}

/// An empty vertical toolbar strip along the left side of the video.
pub(super) fn placeholder_toolbar_vertical(id: &'static str, heights: &[f32]) -> impl IntoElement {
    div()
        .id(id)
        .w(px(TOOLBAR_W))
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .py_2()
        .bg(rgb(PANEL))
        .border_r_1()
        .border_color(rgb(BORDER))
        .children(heights.iter().map(|&height| {
            div()
                .w(px(24.))
                .h(px(height))
                .flex_none()
                .rounded_sm()
                .bg(rgb(PANEL_HI))
                .border_1()
                .border_color(rgb(BORDER))
        }))
}

impl Editor {
    pub(super) fn timeline_placeholder(&self) -> impl IntoElement {
        div()
            .w_full()
            .h(px(TIMELINE_PANEL_H))
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .h(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_3()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .border_b_1()
                    .border_color(rgb(BORDER))
                    .child("Timeline"),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Waveform and subtitle blocks (placeholder)"),
            )
    }
}
