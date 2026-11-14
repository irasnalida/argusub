//! The transport controls and the status bar under the video.

use gpui_kit::{
    Bounds, Context, MouseButton, MouseDownEvent, Point, Size, canvas, div, fill, prelude::*, px,
    rgb,
};
use gpui_video::CacheStats;

use crate::{actions::*, theme::*, trace::trace};

use super::Editor;

impl Editor {
    pub(super) fn current_ms(&self) -> u64 {
        self.player
            .as_ref()
            .map_or(0, |player| (player.position_us().max(0) / 1000) as u64)
    }

    fn timecode(&self) -> impl IntoElement {
        let (ms, current_frame, total_frames) = match &self.player {
            Some(player) => (
                self.current_ms(),
                player.current_frame(),
                player.frame_count(),
            ),
            None => (0, 0, 0),
        };
        div()
            .ml_3()
            .font_family("Consolas")
            .text_color(rgb(TEXT))
            .child(format!(
                "{}   frame {} / {}",
                format_ts(ms),
                if total_frames > 0 { current_frame } else { 0 },
                total_frames
            ))
    }

    /// Global overview bar (0 to 100% video progress).
    pub(super) fn global_timeline(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (current_frame, total_frames) = match &self.player {
            Some(player) => (player.current_frame(), player.frame_count()),
            None => (0, 0),
        };
        let click_bounds = self.global_bounds.clone();
        let canvas_bounds = self.global_bounds.clone();

        div()
            .id("global-timeline")
            .h(px(GLOBAL_H))
            .w_full()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                    let bounds = *click_bounds.lock();
                    if bounds.size.width > px(0.) {
                        let offset = f32::from(event.position.x - bounds.origin.x);
                        let ratio = (offset / f32::from(bounds.size.width)).clamp(0.0, 1.0);
                        if let Some(player) = &this.player {
                            let total = player.frame_count();
                            if total > 0 {
                                let target = (ratio * (total - 1) as f32).round() as usize;
                                trace!("seek: timeline frame {target}");
                                player.seek_to_frame(target);
                            }
                        }
                        cx.notify();
                    }
                }),
            )
            .child(
                canvas(
                    move |bounds, _window, _cx| {
                        *canvas_bounds.lock() = bounds;
                        bounds
                    },
                    move |bounds, _prepaint, window, _cx| {
                        window.paint_quad(fill(bounds, rgb(0x14161b)));
                        if total_frames == 0 {
                            return;
                        }
                        let ratio = (current_frame as f32 / total_frames as f32).clamp(0.0, 1.0);
                        let played_width = bounds.size.width * ratio;
                        window.paint_quad(fill(
                            Bounds {
                                origin: bounds.origin,
                                size: Size {
                                    width: played_width,
                                    height: bounds.size.height,
                                },
                            },
                            rgb(0x2563eb),
                        ));

                        let thumb_x =
                            (bounds.origin.x + played_width - px(1.5)).max(bounds.origin.x);
                        window.paint_quad(fill(
                            Bounds {
                                origin: Point {
                                    x: thumb_x,
                                    y: bounds.origin.y,
                                },
                                size: Size {
                                    width: px(3.),
                                    height: bounds.size.height,
                                },
                            },
                            rgb(0xffffff),
                        ));
                    },
                )
                .size_full(),
            )
    }

    pub(super) fn transport(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_playing = self.player.as_ref().is_some_and(|player| !player.paused());

        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(button(
                "open",
                "Open",
                cx.listener(|this, _, window, cx| this.on_open_file(&OpenFile, window, cx)),
            ))
            .child(button(
                "-10",
                "-10",
                cx.listener(|this, _, window, cx| this.on_step_back10(&StepBack10, window, cx)),
            ))
            .child(button(
                "<",
                "<",
                cx.listener(|this, _, window, cx| this.on_step_back(&StepBack, window, cx)),
            ))
            .child(button(
                "play",
                if is_playing { "Pause" } else { "Play" },
                cx.listener(|this, _, window, cx| this.on_toggle_play(&TogglePlay, window, cx)),
            ))
            .child(button(
                ">",
                ">",
                cx.listener(|this, _, window, cx| this.on_step_forward(&StepForward, window, cx)),
            ))
            .child(button(
                "+10",
                "+10",
                cx.listener(|this, _, window, cx| {
                    this.on_step_forward10(&StepForward10, window, cx)
                }),
            ))
            .child(self.timecode())
    }

    pub(super) fn status_bar(&self) -> impl IntoElement {
        let (is_playing, is_hw, src_size, scaled_size, stats, fps) = match &self.player {
            Some(player) => (
                !player.paused(),
                player.hardware_decoding(),
                player.video_size(),
                player.scaled_size(),
                player.cache_stats(),
                player.fps(),
            ),
            None => (false, false, (0, 0), (0, 0), CacheStats::default(), 0.0),
        };

        let (mode_label, mode_bg, mode_fg) = if is_playing {
            if is_hw {
                ("HW-D3D11", rgb(0x1e3a8a), rgb(0x93c5fd))
            } else {
                ("SW-PLAY", rgb(0x854d0e), rgb(0xfef08a))
            }
        } else {
            ("SW-CACHE", rgb(0x064e3b), rgb(0x6ee7b7))
        };

        let status = match &self.player {
            Some(player) => player.error().unwrap_or_else(|| self.status.to_string()),
            None => self.status.to_string(),
        };

        div()
            .h(px(STATUS_H))
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .bg(rgb(0x14161b))
            .border_t_1()
            .border_color(rgb(BORDER))
            .text_xs()
            .font_family("Consolas")
            .child(
                div()
                    .text_color(rgb(TEXT_DIM))
                    .overflow_hidden()
                    .child(status),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded_md()
                            .bg(mode_bg)
                            .text_color(mode_fg)
                            .child(mode_label),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child(format!(
                        "{}x{} → {}x{}",
                        src_size.0, src_size.1, scaled_size.0, scaled_size.1
                    )))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{fps:.2} fps")),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child(format!(
                        "Cache: {} fr ({:.0} MB)",
                        stats.frames,
                        stats.bytes as f64 / (1024.0 * 1024.0)
                    )))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{} thr", stats.threads)),
                    ),
            )
    }
}

fn format_ts(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let millis = ms % 1000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3600;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}
