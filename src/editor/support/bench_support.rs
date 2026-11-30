//! Window- and video-side accessors for the benchmark harness.
//!
//! These are compiled only with the `bench` feature. The harness itself lives
//! in `crate::bench`; this module gives it the few pieces of `Editor` state that
//! are private to the editor module.

use gpui_kit::{Bounds, Context, Pixels, Window, px};
use serde_json::{Value, json};

use crate::{
    editor::{CueTableDirty, Editor, playhead::PlayheadState},
    subtitles::CueField,
};

impl Editor {
    /// Whether a video player is loaded.
    pub(crate) fn bench_has_video(&self) -> bool {
        self.player.is_some()
    }

    /// Whether background startup tasks (dictionary loading and, when expected,
    /// video stream probing) have finished.
    pub(crate) fn bench_ready(&self, expect_video: bool) -> bool {
        if self.dictionary_loading {
            return false;
        }
        if !expect_video {
            return true;
        }
        self.player.as_ref().is_some_and(|player| {
            let (width, height) = player.video_size();
            width > 0 && height > 0
        })
    }

    /// Freezes the background UI ticker and prepares the editor for a synthetic
    /// frame loop (`idle`, `notify`, `playhead`, `hover`, or `edit`).
    pub(crate) fn bench_prepare_synthetic(&mut self, cx: &mut Context<Self>) {
        self.play_ticker_gen = self.play_ticker_gen.wrapping_add(1);
        if let Some(player) = &self.player
            && !player.paused()
        {
            player.pause();
        }
        self.sync_ass();
        if self.video_display_size.is_none() && self.player.is_some() {
            cx.notify();
        }
    }

    /// Advances the playback clock by one synthetic frame using the same
    /// invalidation path as the real UI ticker.
    pub(crate) fn bench_step_playhead(&mut self, step: usize, cx: &mut Context<Self>) {
        let fps = self
            .player
            .as_ref()
            .map(|player| player.fps())
            .filter(|&fps| fps > 0.0)
            .unwrap_or(24.0);
        let video_size = self
            .player
            .as_ref()
            .map(|player| player.video_size())
            .filter(|&(w, h)| w > 0 && h > 0)
            .unwrap_or_else(|| {
                let (w, h) = self.ass_play_res;
                if w > 0 && h > 0 { (w, h) } else { (1920, 1080) }
            });
        let scaled_size = self
            .player
            .as_ref()
            .map(|player| player.scaled_size())
            .filter(|&(w, h)| w > 0 && h > 0)
            .unwrap_or(video_size);
        let frame_count = self
            .player
            .as_ref()
            .map(|player| player.frame_count())
            .filter(|&count| count > 0)
            .unwrap_or_else(|| {
                self.cues
                    .last()
                    .map(|cue| ((cue.end_ms as f64 * fps) / 1000.0).ceil() as usize)
                    .unwrap_or(1440)
                    .max(1440)
            });
        let frame = step % frame_count.max(1);
        let position_ms = ((frame as f64 * 1000.0) / fps).round() as u64;
        let active = self.active_cue_at(position_ms);
        self.last_active_cue.set(active);
        let base = PlayheadState {
            frame,
            frame_count,
            position_ms,
            paused: false,
            ended: false,
            video_size,
            scaled_size,
            ..PlayheadState::default()
        };
        let state = self.build_playhead_state(base, active);
        self.last_playhead_state.set(state);

        crate::bench::count(crate::bench::Stat::PlaybackNotify);
        self.playhead
            .update(cx, |playhead, cx| playhead.set(state, cx));
        let active_changed = self
            .active_cue
            .update(cx, |active_cue, cx| active_cue.set(active, cx));
        self.sync_status_view(cx);
        if active_changed || self.overlay_follows_playhead() {
            self.sync_vector_shape();
            self.sync_visual_overlay_now(cx);
        }
        {
            let _bench = crate::bench::timer(crate::bench::Stat::SyncAssTime);
            self.sync_ass();
        }
    }

    /// Mutates one cue's translation text and marks that row dirty, simulating
    /// interactive typing or a visual drag updating tags at frame rate.
    pub(crate) fn bench_step_edit(&mut self, step: usize, cx: &mut Context<Self>) {
        let Some(index) = self
            .anchor_cue_index()
            .or_else(|| (!self.cues.is_empty()).then_some(0))
        else {
            cx.notify();
            return;
        };
        let cue = &mut self.cues[index];
        let pos_x = (step % 1000) as f32;
        cue.set_editor_text(
            CueField::Translation,
            format!("{{\\pos({pos_x:.0},200)}}Benchmark edit {step}"),
        );
        self.anchor_id = Some(cue.id);
        self.anchor_index.set(Some(index));
        self.refresh_ass_after_visual_edit(CueTableDirty::index(index), cx);
        {
            let _bench = crate::bench::timer(crate::bench::Stat::SyncAssTime);
            self.sync_ass();
        }
        cx.notify();
    }

    /// Starts playback for the playback scenario. Returns false when there is
    /// no ready video.
    pub(crate) fn bench_play(&self) -> bool {
        let Some(player) = &self.player else {
            return false;
        };
        let (width, height) = player.video_size();
        if width == 0 || height == 0 {
            return false;
        }
        if player.ended() {
            player.seek_to_frame(0);
        }
        player.play();
        true
    }

    /// Loops playback back to frame 0 if the video reached EOF during a long
    /// benchmark run, or fails if the decoder reported an error.
    pub(crate) fn bench_keep_playing(&self) -> Result<(), String> {
        let Some(player) = &self.player else {
            return Err("no video player".into());
        };
        if let Some(error) = player.error() {
            return Err(format!("video playback error: {error}"));
        }
        if player.ended() {
            player.seek_to_frame(0);
            player.play();
        }
        Ok(())
    }

    /// The rendered video box, once the overlay has recorded it at prepaint.
    pub(crate) fn bench_video_bounds(&self) -> Option<Bounds<Pixels>> {
        let bounds = *self.visual_bounds.lock();
        (bounds.size.width > px(0.) && bounds.size.height > px(0.)).then_some(bounds)
    }

    /// The configuration and document size a report is measured against.
    pub(crate) fn bench_config(&self, window: &Window) -> Value {
        let viewport = window.viewport_size();
        let player = self.player.as_ref();
        let video_size = player.map(|player| player.video_size());
        let frame = player.map(|player| player.current_frame());
        let frame_count = player.and_then(|player| {
            let count = player.frame_count();
            (count > 0).then_some(count)
        });
        let paused = player.map(|player| player.paused());
        let ended = player.map(|player| player.ended());
        let position_ms = player.map(|player| (player.position_us().max(0) / 1_000) as u64);
        let fps = player.map(|player| player.fps());
        let hardware_decoding = player.map(|player| player.hardware_decoding());

        json!({
            "window": {
                "width": f32::from(viewport.width),
                "height": f32::from(viewport.height),
                "scale": window.scale_factor(),
                "active": window.is_window_active(),
            },
            "cues": self.cues.len(),
            "video": self.video_path.as_ref().map(|path| path.display().to_string()),
            "subtitles": self.subtitle_path.as_ref().map(|path| path.display().to_string()),
            "modified": self.modified,
            "dictionary": self.dictionary.is_some(),
            "player": {
                "video_size": video_size,
                "frame": frame,
                "frame_count": frame_count,
                "position_ms": position_ms,
                "paused": paused,
                "ended": ended,
                "fps": fps,
                "hardware_decoding": hardware_decoding,
            },
        })
    }
}
