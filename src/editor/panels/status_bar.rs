//! The status bar. Reads the clock for the playhead state and the editor for
//! decoder statistics that the clock does not carry.

use gpui_kit::{
    Context, Entity, IntoElement, Render, WeakEntity, Window, div, prelude::*, px, rgb,
};
use gpui_video::CacheStats;

use crate::editor::Editor;
use crate::editor::playhead::Playhead;
use crate::theme::*;
/// The status bar. Reads the clock for the playhead state and the editor for
/// decoder statistics that the clock does not carry.
pub(crate) struct StatusView {
    editor: WeakEntity<Editor>,
    playhead: Entity<Playhead>,
}

impl StatusView {
    pub(in crate::editor) fn new(editor: WeakEntity<Editor>, playhead: Entity<Playhead>) -> Self {
        Self { editor, playhead }
    }
}

impl Render for StatusView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::bench::timer(crate::bench::Stat::StatusRenderTime);
        crate::bench::count(crate::bench::Stat::StatusRender);

        let head = self.playhead.read(cx).state();
        let Some(editor) = self.editor.upgrade() else {
            return div();
        };
        let editor = editor.read(cx);
        let has_video = editor.player.is_some();
        let (is_hw, stats, fps) = match &editor.player {
            Some(player) => (
                player.hardware_decoding(),
                player.cache_stats(),
                player.fps(),
            ),
            None => (false, CacheStats::default(), 0.0),
        };
        let is_playing = has_video && !head.paused;
        let (src_size, scaled_size) = (head.video_size, head.scaled_size);

        let (mode_label, mode_bg, mode_fg) = if is_playing {
            if is_hw {
                ("HW-D3D11", rgb(0x1e3a8a), rgb(0x93c5fd))
            } else {
                ("SW-PLAY", rgb(0x854d0e), rgb(0xfef08a))
            }
        } else {
            ("SW-CACHE", rgb(0x064e3b), rgb(0x6ee7b7))
        };

        let status = match &editor.player {
            Some(player) => player.error().unwrap_or_else(|| editor.status.to_string()),
            None => editor.status.to_string(),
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
                        "{}x{} -> {}x{}",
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
