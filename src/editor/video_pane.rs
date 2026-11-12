//! The video pane: the fixed display size, the clipping row it lives in, and
//! the layout numbers that keep the transport bar visible.

use std::sync::Arc;

use gpui_kit::{Div, Pixels, RenderImage, Size, div, img, prelude::*, px, rgb};
use gpui_video::VideoSurface;

use crate::theme::*;
use crate::ui::deferred_clipped;

use super::panels;

/// A rendered libass frame, ready to be drawn over the video. Sizes are logical pixels,
/// relative to the top-left of the fitted video rectangle.
pub(super) struct AssOverlay {
    pub(super) image: Arc<RenderImage>,
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) w: f32,
    pub(super) h: f32,
}

/// Aegisub's default video zoom (100%).
const DEFAULT_VIDEO_ZOOM: f32 = 1.0;
/// Aegisub's minimum video zoom (12.5%).
const MIN_VIDEO_ZOOM: f32 = 0.125;

/// Display size matching Aegisub's docked video canvas: the source resolution
/// at the default zoom, lowered once when the video is large relative to the
/// window. Later window resizes never change it.
pub(super) fn initial_display_size(view: Size<Pixels>, source: (u32, u32)) -> Option<(f32, f32)> {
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

/// Vertical layout for one frame.
pub(super) struct VideoPaneLayout {
    /// Fixed display size of the video, or the available room before one loads.
    pub(super) video: (f32, f32),
    /// Height of the subtitle table: all the space left after the video and
    /// the controls have taken theirs.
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
        let table_h = (viewport_h - fixed_h - video.1 - bar_h).max(0.0);
        let central_h = (viewport_h - fixed_h - table_h).max(0.0);
        let pin_bar = central_h < video.1 + bar_h;

        Self {
            video,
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

/// The left toolbar and the video itself. When the controls have to be pinned
/// the row leaves the flex flow, so the pane clips it instead of pushing the
/// controls off the bottom.
pub(super) fn video_row(
    layout: &VideoPaneLayout,
    player: Option<&VideoSurface>,
    overlay: Option<&AssOverlay>,
) -> Div {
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
    // The video is a native composition layer above GPUI's base content, so the subtitle
    // bitmap has to be a deferred draw to appear on top of it. `deferred_clipped` keeps the
    // ambient content mask, so the window edge cuts the subtitles off with the video.
    if let Some(overlay) = overlay {
        video_box = video_box.child(deferred_clipped(
            div()
                .absolute()
                .left(px(overlay.x))
                .top(px(overlay.y))
                .w(px(overlay.w))
                .h(px(overlay.h))
                .child(img(overlay.image.clone()).w(px(overlay.w)).h(px(overlay.h))),
        ));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn view(width: f32, height: f32) -> Size<Pixels> {
        Size {
            width: px(width),
            height: px(height),
        }
    }

    #[test]
    fn hd_video_in_small_window_quarters_the_zoom() {
        assert_eq!(
            initial_display_size(view(1280., 820.), (1920, 1080)),
            Some((480., 270.))
        );
    }

    #[test]
    fn hd_video_in_hd_window_halves_the_zoom() {
        assert_eq!(
            initial_display_size(view(1920., 1080.), (1920, 1080)),
            Some((960., 540.))
        );
    }

    #[test]
    fn small_video_keeps_its_native_size() {
        assert_eq!(
            initial_display_size(view(1280., 820.), (640, 480)),
            Some((640., 480.))
        );
    }

    #[test]
    fn missing_source_size_has_no_display_size() {
        assert_eq!(initial_display_size(view(1280., 820.), (0, 0)), None);
    }

    #[test]
    fn table_takes_the_space_below_the_video_and_controls() {
        let layout = VideoPaneLayout::new(view(1280., 820.), Some((960., 410.)));
        // 820 - (32 + 30 + 25) - 410 - (10 + 41) = 272
        assert_eq!(layout.table_h, 272.);
        assert!(!layout.pin_bar);
    }
}
