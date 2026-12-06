//! Small canvas paint helpers shared by the picker layout.

use std::sync::Arc;

use gpui_kit::{
    Bounds, Entity, IntoElement, Pixels, Window, canvas, div, fill, point, prelude::*, px, rgb,
    size,
};
use parking_lot::Mutex;

use crate::{
    theme::{BG, BORDER, TEXT_DIM},
    ui::TextInput,
};

pub(super) fn labeled_row(label: &'static str, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .w(px(38.))
                .flex_none()
                .text_xs()
                .text_color(rgb(TEXT_DIM))
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.)).child(control))
}

pub(super) fn hex_row(
    label: &'static str,
    input: Entity<TextInput>,
    valid: bool,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .w(px(38.))
                .flex_none()
                .text_xs()
                .text_color(rgb(TEXT_DIM))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .h(px(26.))
                .rounded_sm()
                .border_1()
                .border_color(rgb(if valid { BORDER } else { 0xdc2626 }))
                .bg(rgb(BG))
                .child(input),
        )
}

pub(super) fn bar_thumb_overlay(
    bounds_ref: Arc<Mutex<Bounds<Pixels>>>,
    ratio: f32,
) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            *bounds_ref.lock() = bounds;
            bounds
        },
        move |bounds, _, window, _| {
            let top = f32::from(bounds.origin.y);
            let h = f32::from(bounds.size.height);
            let y = (top + ratio * h).clamp(top + 2.0, top + (h - 2.0).max(2.0));
            let left = f32::from(bounds.origin.x);
            let w = f32::from(bounds.size.width);
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(left), px(y - 2.0)),
                    size: size(px(w), px(4.0)),
                },
                rgb(0x000000),
            ));
            window.paint_quad(fill(
                Bounds {
                    origin: point(px(left), px(y - 1.0)),
                    size: size(px(w), px(2.0)),
                },
                rgb(0xffffff),
            ));
        },
    )
    .absolute()
    .top(px(0.))
    .left(px(0.))
    .size_full()
}

pub(super) fn paint_crosshair(window: &mut Window, cx: f32, cy: f32) {
    let arms = [
        (cx - 6.0, cy - 1.5, 4.0, 3.0),
        (cx + 2.0, cy - 1.5, 4.0, 3.0),
        (cx - 1.5, cy - 6.0, 3.0, 4.0),
        (cx - 1.5, cy + 2.0, 3.0, 4.0),
    ];
    for (x, y, w, h) in arms {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            rgb(0x000000),
        ));
    }
    let inner = [
        (cx - 5.0, cy - 0.5, 3.0, 1.0),
        (cx + 2.0, cy - 0.5, 3.0, 1.0),
        (cx - 0.5, cy - 5.0, 1.0, 3.0),
        (cx - 0.5, cy + 2.0, 1.0, 3.0),
    ];
    for (x, y, w, h) in inner {
        window.paint_quad(fill(
            Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            rgb(0xffffff),
        ));
    }
}
