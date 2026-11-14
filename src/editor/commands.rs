//! Playback commands and the action handlers that invoke them.

use gpui_kit::{Context, PathPromptOptions, Window};

use crate::actions::*;
use crate::trace::trace;

use super::{AssLoadState, Editor};

impl Editor {
    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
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

    pub(super) fn on_open_file(
        &mut self,
        _: &OpenFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |editor, cx| editor.open(path, window, cx));
                });
            }
        })
        .detach();
    }

    pub(super) fn on_open_subtitles(
        &mut self,
        _: &OpenSubtitles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |editor, cx| editor.open_subtitles(path, window, cx));
                });
            }
        })
        .detach();
    }
}
