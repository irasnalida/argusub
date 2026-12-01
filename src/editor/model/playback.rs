//! The playback listener and helpers that keep the clock and views in step
//! with the decoder thread.

use gpui_kit::Context;
use gpui_video::VideoSurface;

use crate::editor::Editor;
use crate::trace::trace;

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
            let active_changed = self.last_active_cue.replace(active) != active;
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
            } else if should_refresh_overlay_on_frame(
                active_changed,
                self.overlay_follows_playhead(),
            ) {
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

fn should_refresh_overlay_on_frame(active_changed: bool, overlay_follows_playhead: bool) -> bool {
    active_changed || overlay_follows_playhead
}

#[cfg(test)]
mod tests {
    use super::should_refresh_overlay_on_frame;

    #[test]
    fn overlay_refreshes_on_cue_boundary_or_paused_playhead_following_step() {
        assert!(!should_refresh_overlay_on_frame(false, false));
        assert!(should_refresh_overlay_on_frame(true, false));
        // Stepping or scrubbing while paused inside a `\move` cue still needs
        // an overlay sync even when the active cue index did not change.
        assert!(should_refresh_overlay_on_frame(false, true));
    }
}
