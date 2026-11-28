//! Video pane sizing, zoom levels and vertical layout.

use gpui_kit::{Pixels, Size};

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
/// Minimum width reserved for the cue editor column beside the video pane.
pub(in crate::editor) const MIN_CUE_EDITOR_W: f32 = 280.;
/// Minimum height reserved for the cue table and dictionary below the video.
pub(in crate::editor) const MIN_TABLE_H: f32 = 150.;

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
    /// Clamped display size of the video, or the available room before one loads.
    pub(in crate::editor) video: (f32, f32),
    /// Width of the video column, which also holds the transport bar.
    pub(in crate::editor) pane_w: f32,
    /// Height of the subtitle table: all the space left after the video and
    /// the controls have taken theirs, clamped to at least `MIN_TABLE_H`.
    pub(in crate::editor) table_h: f32,
}

impl VideoPaneLayout {
    pub(in crate::editor) fn new(view: Size<Pixels>, fixed: Option<(f32, f32)>) -> Self {
        let viewport_w = f32::from(view.width);
        let viewport_h = f32::from(view.height);
        let bar_h = GLOBAL_H + TRANSPORT_H;
        let fixed_h = TITLEBAR_H + TOOLBAR_H + STATUS_H;

        // Clamp the video column and height so zooming in cannot crush the cue
        // editor on the right or the cue table below.
        let max_pane_w = (viewport_w - MIN_CUE_EDITOR_W)
            .max(MIN_VIDEO_PANE_W)
            .min(viewport_w);
        let max_video_w = (max_pane_w - TOOLBAR_W).max(1.0);
        let max_video_h = (viewport_h - fixed_h - bar_h - MIN_TABLE_H).max(180.0);

        let raw_video = fixed.unwrap_or_else(|| available(view));
        let video = clamp_aspect(raw_video, (max_video_w, max_video_h));

        let pane_w = (TOOLBAR_W + video.0).max(MIN_VIDEO_PANE_W).min(max_pane_w);
        let min_table_h = MIN_TABLE_H.min((viewport_h - fixed_h - bar_h).max(0.0));
        let table_h = (viewport_h - fixed_h - video.1 - bar_h).max(min_table_h);

        Self {
            video,
            pane_w,
            table_h,
        }
    }
}

/// Scales `(width, height)` down to fit within `(max_w, max_h)` while keeping
/// its aspect ratio intact so the overlay and the video swap chain agree.
fn clamp_aspect((width, height): (f32, f32), (max_w, max_h): (f32, f32)) -> (f32, f32) {
    if width <= 0.0 || height <= 0.0 {
        return (width.max(0.0), height.max(0.0));
    }
    let scale = (max_w / width).min(max_h / height).min(1.0);
    if scale < 1.0 {
        (
            (width * scale).round().max(1.0),
            (height * scale).round().max(1.0),
        )
    } else {
        (width, height)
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
