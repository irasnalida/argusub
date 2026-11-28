//! Video pane sizing, zoom levels and vertical layout.

use gpui_kit::{Div, Pixels, Size, div, prelude::*, px};

use crate::theme::*;
/// Aegisub's default video zoom (100%).
const DEFAULT_VIDEO_ZOOM: f32 = 1.0;
/// Aegisub's minimum video zoom (12.5%).
const MIN_VIDEO_ZOOM: f32 = 0.125;
/// Aegisub's zoom dropdown steps by 12.5%, from 12.5% to 300%.
pub(in crate::editor) const VIDEO_ZOOM_STEP: f32 = 0.125;
/// The dropdown's number of zoom levels: 12.5%, 25%, ... 300%.
pub(in crate::editor) const VIDEO_ZOOM_LEVELS: usize = 24;
/// The narrowest the video column gets. Its transport bar also has to fit the
/// time, frame, offsets, volume and zoom controls.
pub(in crate::editor) const MIN_VIDEO_PANE_W: f32 = 620.;

/// Display size matching Aegisub's docked video canvas: the source resolution
/// at the default zoom, lowered once when the video is large relative to the
/// window. Later window resizes never change it.
pub(in crate::editor) fn initial_display_size(
    view: Size<Pixels>,
    source: (u32, u32),
) -> Option<(f32, f32)> {
    let (source_w, source_h) = source;
    if source_w == 0 || source_h == 0 {
        return None;
    }
    let zoom = initial_zoom(view, source);
    Some((
        (source_w as f32 * zoom).round(),
        (source_h as f32 * zoom).round(),
    ))
}

/// Aegisub's `FrameMain::OnVideoOpen` zoom reduction: quarter the zoom when the
/// video would be much wider or taller than the window, otherwise halve it when
/// it exceeds two thirds of the width or three quarters of the height.
fn initial_zoom(view: Size<Pixels>, (source_w, source_h): (u32, u32)) -> f32 {
    let (window_w, window_h) = (f32::from(view.width), f32::from(view.height));
    let (video_w, video_h) = (source_w as f32, source_h as f32);
    let mut zoom = DEFAULT_VIDEO_ZOOM;

    if video_w * 3.0 * zoom > window_w * 4.0 || video_h * 4.0 * zoom > window_h * 6.0 {
        zoom = (zoom * 0.25).max(MIN_VIDEO_ZOOM);
    } else if video_w * 3.0 * zoom > window_w * 2.0 || video_h * 4.0 * zoom > window_h * 3.0 {
        zoom = (zoom * 0.5).max(MIN_VIDEO_ZOOM);
    }

    zoom
}

/// The zoom the dropdown picks for `index` (0 is 12.5%, 23 is 300%).
pub(in crate::editor) fn zoom_at(index: usize) -> f32 {
    ((index.min(VIDEO_ZOOM_LEVELS - 1) + 1) as f32 * VIDEO_ZOOM_STEP)
        .clamp(MIN_VIDEO_ZOOM, VIDEO_ZOOM_LEVELS as f32 * VIDEO_ZOOM_STEP)
}

/// The dropdown entry nearest to `zoom`.
pub(in crate::editor) fn zoom_index(zoom: f32) -> usize {
    (((zoom / VIDEO_ZOOM_STEP).round() as isize) - 1).clamp(0, VIDEO_ZOOM_LEVELS as isize - 1)
        as usize
}

/// The video's display size at `zoom`, for the pane and the swap chain.
pub(in crate::editor) fn zoomed_size(source: (u32, u32), zoom: f32) -> Option<(f32, f32)> {
    if source.0 == 0 || source.1 == 0 {
        return None;
    }
    let zoom = zoom.clamp(MIN_VIDEO_ZOOM, VIDEO_ZOOM_LEVELS as f32 * VIDEO_ZOOM_STEP);
    Some((
        (source.0 as f32 * zoom).round(),
        (source.1 as f32 * zoom).round(),
    ))
}

/// The dropdown's labels, matching Aegisub's 12.5% steps.
pub(in crate::editor) fn zoom_labels() -> Vec<String> {
    (0..VIDEO_ZOOM_LEVELS)
        .map(|index| format!("{}%", zoom_at(index) * 100.0))
        .collect()
}

/// Vertical layout for one frame.
pub(in crate::editor) struct VideoPaneLayout {
    /// Fixed display size of the video, or the available room before one loads.
    pub(in crate::editor) video: (f32, f32),
    /// Width of the video column, which also holds the transport bar.
    pub(in crate::editor) pane_w: f32,
    /// Height of the subtitle table: all the space left after the video and
    /// the controls have taken theirs.
    pub(in crate::editor) table_h: f32,
    /// The controls no longer fit under the video and must overlay it.
    pub(in crate::editor) pin_bar: bool,
}

impl VideoPaneLayout {
    pub(in crate::editor) fn new(view: Size<Pixels>, fixed: Option<(f32, f32)>) -> Self {
        let (avail_w, avail_h) = available(view);
        let video = fixed.unwrap_or((avail_w, avail_h));

        // The transport bar is as wide as the column and must keep its zoom
        // control reachable, so the column has a minimum width even when the
        // video is zoomed out. It never grows past the window: the native video
        // surface is only clipped by the window's content mask, not by the
        // column's `overflow_hidden`.
        let pane_w = (TOOLBAR_W + video.0)
            .max(MIN_VIDEO_PANE_W)
            .min(f32::from(view.width));

        // The transport bar must stay visible. Prefer shrinking the table
        // (down to nothing) to keep the fixed-size video and the bar in the
        // central area; if even that is not enough, pin the bar to the bottom
        // so it draws over the video instead of disappearing.
        let bar_h = GLOBAL_H + TRANSPORT_H;
        let fixed_h = TITLEBAR_H + TOOLBAR_H + STATUS_H;
        let viewport_h = f32::from(view.height);
        let table_h = (viewport_h - fixed_h - video.1 - bar_h).max(0.0);
        let central_h = (viewport_h - fixed_h - table_h).max(0.0);
        let pin_bar = central_h < video.1 + bar_h;

        Self {
            video,
            pane_w,
            table_h,
            pin_bar,
        }
    }
}

/// Room the video row can occupy inside the central area before a video loads,
/// in logical pixels.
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

/// Fills the space under the video when the controls are pinned, so they stay
/// at the bottom of the pane.
pub(in crate::editor) fn bar_spacer(pin_bar: bool) -> Div {
    if pin_bar {
        div().flex_1().min_h(px(0.))
    } else {
        div().flex_none().h(px(0.))
    }
}
