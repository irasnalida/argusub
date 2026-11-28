//! Playback clock and active-cue state, kept outside `Editor`.
//!
//! The ticker updates these entities once per presented frame. Views that read
//! them (transport, timeline, status bar) re-render; `Editor` only re-renders
//! when the document, selection, or active cue actually changes.

use gpui_kit::Context;
use gpui_video::VideoSurface;

/// The clock values a frame of playback carries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) struct PlayheadState {
    pub frame: usize,
    pub frame_count: usize,
    pub position_ms: u64,
    pub paused: bool,
    pub ended: bool,
    pub video_size: (u32, u32),
    pub scaled_size: (u32, u32),
}

impl PlayheadState {
    pub fn of(player: &VideoSurface) -> Self {
        Self {
            frame: player.current_frame(),
            frame_count: player.frame_count(),
            position_ms: (player.position_us().max(0) / 1000) as u64,
            paused: player.paused(),
            ended: player.ended(),
            video_size: player.video_size(),
            scaled_size: player.scaled_size(),
        }
    }
}

/// The playback clock, notified once per changed frame.
#[derive(Default)]
pub(in crate::editor) struct Playhead {
    state: PlayheadState,
}

impl Playhead {
    pub fn state(&self) -> PlayheadState {
        self.state
    }

    /// Replaces the state and notifies the clock's readers when it changed.
    pub fn set(&mut self, state: PlayheadState, cx: &mut Context<Self>) -> bool {
        if self.state == state {
            return false;
        }
        self.state = state;
        cx.notify();
        true
    }
}

/// The cue under the playhead, notified only when its index changes.
///
/// The table and visual overlay still compute their own row/geometry data from
/// the clock; this entity exists so `Editor` can re-render at cue boundaries
/// without rendering on every playhead tick.
#[derive(Default)]
pub(in crate::editor) struct ActiveCue {
    index: Option<usize>,
}

impl ActiveCue {
    #[allow(dead_code)]
    pub fn index(&self) -> Option<usize> {
        self.index
    }

    pub fn set(&mut self, index: Option<usize>, cx: &mut Context<Self>) -> bool {
        if self.index == index {
            return false;
        }
        self.index = index;
        crate::bench::count(crate::bench::Stat::ActiveCueNotify);
        cx.notify();
        true
    }
}
