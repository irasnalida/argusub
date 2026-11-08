//! The video pane: the fixed display size, the clipping row it lives in, and
//! the layout numbers that keep the transport bar visible.

use gpui::{Div, Pixels, Size, div, prelude::*, px, rgb};
use gpui_video::VideoSurface;

use crate::theme::*;

use super::panels;

/// Display size fitted to the pane the video opened in. Later window resizes
/// never change it.
pub(super) fn fitted_size(view: Size<Pixels>, source: (u32, u32)) -> Option<(f32, f32)> {
    let (source_w, source_h) = source;
    if source_w == 0 || source_h == 0 {
        return None;
    }
    let (avail_w, avail_h) = available(view);
    let fit = (avail_w / source_w as f32)
        .min(avail_h / source_h as f32)
        .min(1.0);
    Some((source_w as f32 * fit, source_h as f32 * fit))
}

/// Vertical layout for one frame.
pub(super) struct VideoPaneLayout {
    /// Fixed display size of the video, or the available room before one loads.
    pub(super) video: (f32, f32),
    /// How much of the subtitle table survives after the video and the
    /// controls have taken their space.
    pub(super) table_h: f32,
    /// The controls no longer fit under the video and must overlay it.
    pub(super) pin_bar: bool,
}

impl VideoPaneLayout {
    pub(super) fn new(view: Size<Pixels>, fixed: Option<(f32, f32)>) -> Self {
        let (avail_w, avail_h) = available(view);
        let video = fixed.unwrap_or((avail_w, avail_h));

        // The transport bar must stay visible. Prefer shrinking the table
        // (down to nothing) to keep the fixed-size video and the bar in the
        // central area; if even that is not enough, pin the bar to the bottom
        // so it draws over the video instead of disappearing.
        let bar_h = GLOBAL_H + TRANSPORT_H;
        let fixed_h = TITLEBAR_H + TOOLBAR_H + STATUS_H;
        let viewport_h = f32::from(view.height);
        let table_h = TABLE_H.min((viewport_h - fixed_h - video.1 - bar_h).max(0.0));
        let central_h = (viewport_h - fixed_h - table_h).max(0.0);
        let pin_bar = central_h < video.1 + bar_h;

        Self {
            video,
            table_h,
            pin_bar,
        }
    }
}

/// Room the video row can occupy inside the central area, in logical pixels.
fn available(view: Size<Pixels>) -> (f32, f32) {
    let avail_w = (f32::from(view.width) - SIDE_W - TOOLBAR_W).max(320.0);
    let avail_h = (f32::from(view.height)
        - TITLEBAR_H
        - TOOLBAR_H
        - TABLE_H
        - TRANSPORT_H
        - STATUS_H
        - GLOBAL_H)
        .max(180.0);
    (avail_w, avail_h)
}

/// The left toolbar and the video itself. When the controls have to be pinned
/// the row leaves the flex flow, so the pane clips it instead of pushing the
/// controls off the bottom.
pub(super) fn video_row(layout: &VideoPaneLayout, player: Option<&VideoSurface>) -> Div {
    let mut video_box = div()
        .relative()
        .w(px(layout.video.0))
        .h(px(layout.video.1))
        .flex_none()
        .overflow_hidden()
        .bg(rgb(0x000000));
    if let Some(surface) = player {
        video_box = video_box.child(gpui_video::video(surface));
    } else {
        video_box = video_box.child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(TEXT_DIM))
                .child("Open a video with Ctrl+O"),
        );
    }

    let mut row = div()
        .w_full()
        .h(px(layout.video.1))
        .flex_none()
        .flex()
        .overflow_hidden()
        .child(panels::placeholder_toolbar_vertical(
            "left-toolbar",
            &[24., 24., 24., 24., 24., 24., 24., 24.],
        ))
        .child(video_box);
    if layout.pin_bar {
        row = row.absolute().top_0().left_0();
    }
    row
}

/// Fills the space under the video when the controls are pinned, so they stay
/// at the bottom of the pane.
pub(super) fn bar_spacer(pin_bar: bool) -> Div {
    if pin_bar {
        div().flex_1().min_h(px(0.))
    } else {
        div().flex_none().h(px(0.))
    }
}
