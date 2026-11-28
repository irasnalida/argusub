//! The status bar. Holds its own display state and only re-renders when one of
//! the displayed values (status text, decode mode, resolution, fps or cache
//! summary) actually changes.

use gpui_kit::{Context, IntoElement, Render, SharedString, Window, div, prelude::*, px, rgb};
use gpui_video::CacheStats;

use crate::editor::Editor;
use crate::theme::*;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) struct StatusState {
    pub status: SharedString,
    pub has_video: bool,
    pub is_playing: bool,
    pub is_hw: bool,
    pub src_size: (u32, u32),
    pub scaled_size: (u32, u32),
    pub fps_hundredths: u32,
    pub cache_frames: usize,
    pub cache_mb: u64,
    pub cache_threads: usize,
}

pub(crate) struct StatusView {
    state: StatusState,
}

impl StatusView {
    pub(in crate::editor) fn new() -> Self {
        Self {
            state: StatusState::default(),
        }
    }

    pub(in crate::editor) fn set(&mut self, state: StatusState, cx: &mut Context<Self>) {
        if self.state != state {
            self.state = state;
            cx.notify();
        }
    }
}

impl Editor {
    pub(in crate::editor) fn sync_status_view(&self, cx: &mut Context<Self>) {
        let has_video = self.player.is_some();
        let (is_playing, is_hw, src_size, scaled_size, fps_hundredths, stats, status) =
            match &self.player {
                Some(player) => {
                    let stats = player.cache_stats();
                    let status = player
                        .error()
                        .map(SharedString::from)
                        .unwrap_or_else(|| self.status.clone());
                    (
                        !player.paused(),
                        player.hardware_decoding(),
                        player.video_size(),
                        player.scaled_size(),
                        (player.fps() * 100.0).round() as u32,
                        stats,
                        status,
                    )
                }
                None => (
                    false,
                    false,
                    (0, 0),
                    (0, 0),
                    0,
                    CacheStats::default(),
                    self.status.clone(),
                ),
            };
        let next = StatusState {
            status,
            has_video,
            is_playing,
            is_hw,
            src_size,
            scaled_size,
            fps_hundredths,
            cache_frames: stats.frames,
            cache_mb: (stats.bytes / (1024 * 1024)) as u64,
            cache_threads: stats.threads,
        };
        if *self.last_status_state.borrow() != next {
            *self.last_status_state.borrow_mut() = next.clone();
            self.status_view.update(cx, |view, cx| view.set(next, cx));
        }
    }
}

impl Render for StatusView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::bench::timer(crate::bench::Stat::StatusRenderTime);
        crate::bench::count(crate::bench::Stat::StatusRender);

        let state = &self.state;
        let is_playing = state.has_video && state.is_playing;
        let (src_size, scaled_size) = (state.src_size, state.scaled_size);
        let fps = state.fps_hundredths as f64 / 100.0;

        let (mode_label, mode_bg, mode_fg) = if is_playing {
            if state.is_hw {
                ("HW-D3D11", rgb(0x1e3a8a), rgb(0x93c5fd))
            } else {
                ("SW-PLAY", rgb(0x854d0e), rgb(0xfef08a))
            }
        } else {
            ("SW-CACHE", rgb(0x064e3b), rgb(0x6ee7b7))
        };

        div()
            .h(px(STATUS_H))
            .w_full()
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
                    .child(state.status.clone()),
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
                        "{}x{} -> {}x{}",
                        src_size.0, src_size.1, scaled_size.0, scaled_size.1
                    )))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{fps:.2} fps")),
                    )
                    .child(div().text_color(rgb(TEXT_DIM)).child(format!(
                        "Cache: {} fr ({} MB)",
                        state.cache_frames, state.cache_mb
                    )))
                    .child(
                        div()
                            .text_color(rgb(TEXT_DIM))
                            .child(format!("{} thr", state.cache_threads)),
                    ),
            )
    }
}
