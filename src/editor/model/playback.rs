//! The playback ticker and the futures that keep the clock in step with the
//! decoder thread.

use std::time::Duration;

use gpui_kit::Context;

use crate::editor::Editor;
use crate::trace::trace;

use super::playhead::PlayheadState;

impl Editor {
    pub(in crate::editor) fn start_ui_ticker(&mut self, cx: &mut Context<Self>) {
        self.play_ticker_gen = self.play_ticker_gen.wrapping_add(1);
        let generation = self.play_ticker_gen;
        cx.spawn(async move |this, cx| {
            // Presented frame and playback state of the last redraw.
            let mut last: Option<PlayheadState> = None;
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(4))
                    .await;
                let keep_going = this.update(cx, |this, cx| {
                    if this.play_ticker_gen != generation {
                        return false;
                    }
                    // "Play current line" stops itself at the end of the line.
                    if let Some(until) = this.play_until_ms {
                        let now = this.current_ms();
                        if now <= until {
                            // The seek has (or had) the clock at or before the
                            // line end; from here on passing it means the line
                            // has played out.
                            this.play_line_armed = true;
                        } else if this.play_line_armed {
                            if let Some(player) = &this.player
                                && !player.paused()
                            {
                                player.pause();
                                trace!("play line: paused at {now}ms");
                            }
                            this.play_until_ms = None;
                            this.play_line_armed = false;
                        }
                    }

                    let Some(player) = &this.player else {
                        last = None;
                        return true;
                    };
                    let base = PlayheadState::of_player(player);
                    if last.is_none_or(|prev| !prev.same_video_frame(&base)) {
                        last = Some(base);
                        let active = this.active_cue_at(base.position_ms);
                        this.last_active_cue.set(active);
                        let state = this.build_playhead_state(base, active);
                        this.last_playhead_state.set(state);
                        crate::bench::count(crate::bench::Stat::PlaybackNotify);
                        this.playhead
                            .update(cx, |playhead, cx| playhead.set(state, cx));
                        let active_changed = this
                            .active_cue
                            .update(cx, |active_cue, cx| active_cue.set(active, cx));
                        this.sync_status_view(cx);

                        // The window layout needs the parsed stream size once.
                        // After that, playhead changes stay inside the clock's
                        // views and do not rebuild the editor.
                        if this.video_display_size.is_none()
                            && state.video_size.0 > 0
                            && state.video_size.1 > 0
                        {
                            cx.notify();
                        } else if active_changed
                            || (!state.paused && this.overlay_follows_playhead())
                        {
                            this.sync_vector_shape();
                            this.sync_visual_overlay_now(cx);
                        }
                    }

                    {
                        let _bench = crate::bench::timer(crate::bench::Stat::SyncAssTime);
                        this.sync_ass();
                    }
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }
}
