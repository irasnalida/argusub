//! Window- and video-side accessors for the benchmark harness.
//!
//! These are compiled only with the `bench` feature. The harness itself lives
//! in `crate::bench`; this module gives it the few pieces of `Editor` state that
//! are private to the editor module.

use gpui_kit::{Bounds, Pixels, Window, px};
use serde_json::{Value, json};

use crate::editor::Editor;

impl Editor {
    /// Whether the video has parsed far enough to play.
    pub(crate) fn bench_ready(&self) -> bool {
        self.player.as_ref().is_some_and(|player| {
            let (width, height) = player.video_size();
            width > 0 && height > 0
        })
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
