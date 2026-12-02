//! The playback listener and helpers that keep the clock and views in step
//! with the decoder thread.

use gpui_kit::Context;
use gpui_video::VideoSurface;

use crate::editor::Editor;
use crate::trace::trace;

use super::cue_index::DisplayWindow;
use super::playhead::PlayheadState;

impl Editor {
    pub(in crate::editor) fn start_video_listener(&mut self, cx: &mut Context<Self>) {
        self.video_listener_gen = self.video_listener_gen.wrapping_add(1);
        let generation = self.video_listener_gen;
        let Some(mut events) = self.player.as_ref().map(VideoSurface::events) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            // Presented frame and playback state of the last redraw.
            let mut last: Option<PlayheadState> = None;
            while events.changed().await {
                let keep_going = this.update(cx, |this, cx| {
                    if this.video_listener_gen != generation {
                        return false;
                    }
                    this.handle_video_event(&mut last, cx);
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_video_event(&mut self, last: &mut Option<PlayheadState>, cx: &mut Context<Self>) {
        // "Play current line" stops itself at the end of the line.
        if let Some(until) = self.play_until_ms {
            let now = self.current_ms();
            if now <= until {
                // The seek has (or had) the clock at or before the
                // line end; from here on passing it means the line
                // has played out.
                self.play_line_armed = true;
            } else if self.play_line_armed {
                if let Some(player) = &self.player
                    && !player.paused()
                {
                    player.pause();
                    trace!("play line: paused at {now}ms");
                }
                self.play_until_ms = None;
                self.play_line_armed = false;
            }
        }

        let Some(player) = &self.player else {
            *last = None;
            self.sync_status_view(cx);
            return;
        };
        let base = PlayheadState::of_player(player);
        if last.is_none_or(|prev| !prev.same_video_frame(&base)) {
            *last = Some(base);
            let active = self.active_cue_at(base.position_ms);
            self.last_active_cue.set(active);
            let state = self.build_playhead_state(base, active);
            self.last_playhead_state.set(state);
            crate::bench::count(crate::bench::Stat::PlaybackNotify);
            self.playhead
                .update(cx, |playhead, cx| playhead.set(state, cx));
            self.cue_table_view
                .update(cx, |table, cx| table.set_playhead_ms(base.position_ms, cx));

            // The window layout needs the parsed stream size once.
            // After that, playhead changes stay inside the clock's
            // views and do not rebuild the editor.
            if self.video_display_size.is_none() && state.video_size.0 > 0 && state.video_size.1 > 0
            {
                cx.notify();
            } else if self.overlay_needs_frame_refresh(base.position_ms) {
                self.sync_vector_shape();
                self.sync_visual_overlay_now(cx);
            }

            self.sync_ass();
        }

        // Cache stats, error text and decode mode can change while paused
        // without advancing `PlayheadState`.
        self.sync_status_view(cx);
    }
}

pub(in crate::editor) fn should_refresh_overlay_on_frame(
    cached_window: Option<(u64, u64, usize, DisplayWindow)>,
    edit_gen: u64,
    timing_gen: u64,
    cue_len: usize,
    ms: u64,
    overlay_follows_playhead: bool,
) -> bool {
    overlay_follows_playhead
        || !cached_window.is_some_and(|(cached_edit_gen, cached_timing_gen, len, window)| {
            cached_edit_gen == edit_gen
                && cached_timing_gen == timing_gen
                && len == cue_len
                && window.contains(ms)
        })
}

#[cfg(test)]
mod tests {
    use super::should_refresh_overlay_on_frame;
    use crate::editor::model::cue_index::{CueTimeIndex, DisplayWindow};
    use crate::subtitles::Cue;

    #[test]
    fn overlay_refreshes_on_display_window_exits_overlaps_and_timing_changes() {
        let cues = vec![
            Cue::new(1, 0, 10_000, "sign"),
            Cue::new(2, 2_000, 4_000, "overlap"),
        ];
        let index = CueTimeIndex::build(&cues);
        let w_initial = index.display_window_at(500).0;
        let cached = Some((1, 1, cues.len(), w_initial));

        // Inside [0, 2000) the overlay stays valid with O(1) skip.
        assert!(!should_refresh_overlay_on_frame(
            cached, 1, 1, 2, 1_999, false
        ));
        // Entering an overlapping cue refreshes even though the first cue stays active.
        assert!(should_refresh_overlay_on_frame(
            cached, 1, 1, 2, 2_000, false
        ));

        // Stepping or scrubbing while paused inside a `\move` cue still needs
        // an overlay sync even when inside the same display window.
        assert!(should_refresh_overlay_on_frame(
            cached, 1, 1, 2, 1_999, true
        ));

        // Content/builder, timing, or row-count edits invalidate the cached window.
        assert!(should_refresh_overlay_on_frame(cached, 2, 1, 2, 500, false));
        assert!(should_refresh_overlay_on_frame(cached, 1, 2, 2, 500, false));
        assert!(should_refresh_overlay_on_frame(cached, 1, 1, 3, 500, false));

        // Uncached initial frame always refreshes.
        assert!(should_refresh_overlay_on_frame(None, 1, 1, 2, 500, false));

        // End-inclusive boundary keeps `[2000, 4001)` valid at `end_ms` and exits at `end_ms + 1`.
        let w_overlap = index.display_window_at(2_000).0;
        assert_eq!(
            w_overlap,
            DisplayWindow {
                lo: 2_000,
                hi: Some(4_001)
            }
        );
        let cached_overlap = Some((1, 1, cues.len(), w_overlap));
        assert!(!should_refresh_overlay_on_frame(
            cached_overlap,
            1,
            1,
            2,
            4_000,
            false
        ));
        assert!(should_refresh_overlay_on_frame(
            cached_overlap,
            1,
            1,
            2,
            4_001,
            false
        ));
    }
}
