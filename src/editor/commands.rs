//! Playback commands and the action handlers that invoke them.

use std::path::PathBuf;

use gpui_kit::{Context, ExternalPaths, PathPromptOptions, ScrollDelta, ScrollEvent, Window};

use crate::actions::*;
use crate::trace::trace;

use super::{AssLoadState, Editor};
use crate::editor::io::file_drop;

impl Editor {
    /// Clicking the speaker: mute or restore, keeping the last level.
    pub(super) fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        self.muted = !self.muted;
        if let Some(player) = &self.player {
            player.set_muted(self.muted);
        }
        trace!("volume: muted = {}", self.muted);
        cx.notify();
    }

    /// Scrolling over the speaker: 2% per wheel notch. Changing the level
    /// unmutes, so the adjustment is audible straight away.
    pub(super) fn adjust_volume(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        // Windows reports the system "lines to scroll" setting as the delta (4
        // here), but one wheel notch is still one event, so lines only carry a
        // sign. Precise trackpad deltas are pixels and scale with distance.
        let steps = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y) / 50.0,
            ScrollDelta::Lines(delta) => delta.y.signum(),
        };
        if steps == 0.0 {
            return;
        }
        self.volume = (self.volume + steps * 0.02).clamp(0.0, 1.0);
        self.muted = false;
        if let Some(player) = &self.player {
            player.set_volume(self.volume);
            player.set_muted(false);
        }
        trace!("volume: {:.0}%", self.volume * 100.0);
        cx.notify();
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        // Stepping is a manual transport: a pending "play line" stop is stale.
        self.play_until_ms = None;
        if let Some(player) = &self.player {
            player.step_frames(delta);
            trace!(
                "step {delta:+} -> frame {} ({}ms)",
                player.current_frame(),
                self.current_ms()
            );
            cx.notify();
        }
    }

    fn toggle_play(&mut self, cx: &mut Context<Self>) {
        self.play_until_ms = None;
        let Some(starting) = self.player.as_ref().map(|player| player.paused()) else {
            return;
        };
        trace!(
            "{} at frame {} ({}ms)",
            if starting { "play" } else { "pause" },
            self.player
                .as_ref()
                .map_or(0, |player| player.current_frame()),
            self.current_ms()
        );
        // Playback crosses events, so a visible-only track would go blank after
        // the current frame. Load everything once, before it starts moving.
        if starting && self.ass_generated && self.ass_load_state != AssLoadState::Full {
            self.publish_full_ass_at(self.current_ms());
            self.sync_ass();
        }
        if let Some(player) = &self.player {
            player.toggle_pause();
            cx.notify();
        }
    }

    pub(super) fn on_step_forward(
        &mut self,
        _: &StepForward,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(1, cx);
    }

    pub(super) fn on_step_back(&mut self, _: &StepBack, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, cx);
    }

    pub(super) fn on_step_forward10(
        &mut self,
        _: &StepForward10,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(10, cx);
    }

    pub(super) fn on_step_back10(
        &mut self,
        _: &StepBack10,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.step(-10, cx);
    }

    pub(super) fn on_toggle_play(
        &mut self,
        _: &TogglePlay,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.toggle_play(cx);
    }

    /// Plays the line under the playhead from its first frame, pausing at its
    /// end. With no line under the playhead, the selected cue is used.
    fn play_current_line(&mut self, cx: &mut Context<Self>) {
        let Some(player) = &self.player else {
            return;
        };
        let Some(cue) = self.play_line_cue() else {
            return;
        };
        let fps = player.fps();
        if fps <= 0.0 {
            return;
        }
        // The first frame on which a line starting at `start_ms` is visible,
        // matching the table's double-click seek.
        let frame = ((cue.start_ms as f64 * fps) / 1000.0).ceil() as usize;
        let end_ms = cue.end_ms;
        trace!("play line: {}ms..{end_ms}ms (frame {frame})", cue.start_ms);
        player.seek_to_frame(frame);
        player.play();
        self.play_until_ms = Some(end_ms);
        self.play_line_armed = false;
        cx.notify();
    }

    pub(super) fn on_play_current_line(
        &mut self,
        _: &PlayCurrentLine,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.play_current_line(cx);
    }

    pub(super) fn on_open_file(&mut self, _: &OpenFile, _: &mut Window, cx: &mut Context<Self>) {
        // Replacing the video no longer touches the subtitle, so this does not
        // need the unsaved-changes prompt.
        self.pick_video(cx);
    }

    /// Brings the main window forward so native dialogs attach to it rather
    /// than to a prompt window that is in the middle of closing.
    pub(super) fn activate_main_window(&self, cx: &mut Context<Self>) {
        let _ = self
            .main_window
            .update(cx, |_, window, _| window.activate_window());
    }

    /// Opens the video picker. Runs after the unsaved-changes prompt, if any.
    pub(super) fn pick_video(&mut self, cx: &mut Context<Self>) {
        self.activate_main_window(cx);
        let handle = self.main_window;
        let editor = cx.weak_entity();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |_this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = editor.update(cx, |editor, cx| editor.open(path, window, cx));
                });
            }
        })
        .detach();
    }

    pub(super) fn on_new_subtitles(
        &mut self,
        _: &NewSubtitles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_action(super::unsaved::PendingAction::NewSubtitles, window, cx);
    }

    pub(super) fn on_open_subtitles(
        &mut self,
        _: &OpenSubtitles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.request_action(super::unsaved::PendingAction::OpenSubtitles, window, cx);
    }

    /// Opens the subtitle picker. Runs after the unsaved-changes prompt, if any.
    pub(super) fn pick_subtitles(&mut self, cx: &mut Context<Self>) {
        self.activate_main_window(cx);
        let handle = self.main_window;
        let editor = cx.weak_entity();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |_this, cx| match rx.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ =
                            editor.update(cx, |editor, cx| editor.open_subtitles(path, window, cx));
                    });
                }
            }
            Ok(Ok(None)) => trace!("open subtitles: dialog cancelled"),
            Ok(Err(error)) => trace!("open subtitles: dialog failed: {error:#}"),
            Err(error) => trace!("open subtitles: dialog channel closed: {error}"),
        })
        .detach();
    }

    /// Opens the first supported file dragged from the operating system.
    pub(super) fn on_file_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dropped = paths.paths();
        let Some((path, kind)) = file_drop::first_supported(dropped) else {
            let name = dropped
                .first()
                .and_then(|path| path.file_name())
                .and_then(|name| name.to_str());
            trace!("drop: no supported file in {dropped:?}");
            self.status = match name {
                Some(name) => format!("Unsupported file: {name}").into(),
                None => "Drop a video or subtitle (ASS/SSA/SRT) file".into(),
            };
            cx.notify();
            return;
        };

        trace!("drop: {}", path.display());
        self.pending_drop = Some(path);
        // A video drop keeps the loaded subtitles; only a subtitle replaces the
        // document and therefore needs the unsaved-changes prompt.
        if kind == file_drop::FileKind::Subtitles && self.modified {
            self.prompt_unsaved(super::unsaved::PendingAction::OpenDropped, window, cx);
        } else {
            self.open_pending_drop(cx);
        }
    }

    /// Opens the file from the latest drop after the current update unwinds,
    /// so a prompt or save can run first and no entity is re-entered.
    pub(super) fn open_pending_drop(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.pending_drop.take() else {
            return;
        };
        let handle = self.main_window;
        let editor = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| {
                let _ = editor.update(cx, |editor, cx| editor.open_dropped(path, window, cx));
            });
        });
    }

    fn open_dropped(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match file_drop::classify(&path) {
            file_drop::FileKind::Video => self.open(path, window, cx),
            file_drop::FileKind::Subtitles => self.open_subtitles(path, window, cx),
            file_drop::FileKind::Unsupported => {
                self.status = format!("Unsupported file: {}", path.display()).into();
                cx.notify();
            }
        }
    }
}
