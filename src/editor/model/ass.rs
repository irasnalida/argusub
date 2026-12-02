//! ASS script generation and publishing to the video surface.

use std::{collections::BTreeSet, sync::Arc};

use gpui_kit::Context;

use crate::ass::{self, AssStyleSet, ResampleSettings, rename_style_in_text, resample};
use crate::subtitles::Cue;
use crate::trace::trace;

use super::cue_index::CueTimeIndex;
use crate::editor::{CueTableDirty, Editor};

/// Which event set the renderer holds for single-frame vs full playback sync.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) enum AssLoadState {
    /// The loaded track no longer matches the cue model.
    #[default]
    Stale,
    /// Only the events visible at this timestamp match what is currently displayed.
    VisibleAt(u64),
    /// Every event is loaded.
    Full,
}

/// Tracks the script handed to the subtitle renderer independently of editor
/// content revisions (`Editor::edit_gen`).
#[derive(Clone, Debug)]
pub(in crate::editor) struct AssTrackState {
    /// The ASS script the video surface should draw; empty when there are no subtitles.
    pub script: Arc<String>,
    /// Cached full generated script; dropped whenever cues or play resolution change.
    pub full_text: Option<Arc<String>>,
    /// The visible-only script last rendered at `rendered_at`, for deduplicating reloads.
    pub last_visible_text: Option<Arc<String>>,
    /// Timestamp at which `last_visible_text` was rendered.
    pub rendered_at: Option<u64>,
    /// Which event set the renderer currently holds.
    pub load_state: AssLoadState,
    /// Bumped only when `script` changes or a new video surface needs the script sent.
    pub script_gen: u64,
    /// Generation already handed to the renderer.
    pub script_applied: u64,
}

impl AssTrackState {
    pub fn new(script: Arc<String>) -> Self {
        Self {
            script,
            full_text: None,
            last_visible_text: None,
            rendered_at: None,
            load_state: AssLoadState::Full,
            script_gen: 1,
            script_applied: 0,
        }
    }

    pub fn reset_full(&mut self, script: Arc<String>) {
        self.script = script;
        self.full_text = None;
        self.last_visible_text = None;
        self.rendered_at = None;
        self.load_state = AssLoadState::Full;
        self.script_gen = self.script_gen.wrapping_add(1);
    }

    pub fn invalidate_surface(&mut self) {
        self.script_gen = self.script_gen.wrapping_add(1);
    }

    pub fn publish_visible_at(
        &mut self,
        builder: &ass::AssScript,
        cues: &[Cue],
        visible_indices: &[usize],
        time_ms: u64,
    ) -> bool {
        let text = builder.render_visible_indices(cues, visible_indices, false);
        let matched = self.last_visible_text.as_ref().and_then(|last| {
            let is_visible_only = Arc::ptr_eq(&self.script, last);
            // Cross-time reuse is only sound when `self.script` literally holds
            // only `last`; when `self.script` is a `Full` track, `last` only
            // describes what was visible at `self.rendered_at`.
            let valid_for_time = is_visible_only || self.rendered_at == Some(time_ms);
            (valid_for_time && last.as_str() == text.as_str()).then_some(is_visible_only)
        });
        if let Some(is_visible_only) = matched {
            trace!("libass: unchanged visible @{time_ms}ms");
            if is_visible_only {
                self.rendered_at = Some(time_ms);
                self.load_state = AssLoadState::VisibleAt(time_ms);
            }
            return false;
        }

        trace!(
            "libass: visible @{time_ms}ms ({} events)",
            dialogue_count(&text)
        );
        crate::bench::count(crate::bench::Stat::AssPublish);
        let text = Arc::new(text);
        self.script = text.clone();
        self.last_visible_text = Some(text);
        self.rendered_at = Some(time_ms);
        self.load_state = AssLoadState::VisibleAt(time_ms);
        self.script_gen = self.script_gen.wrapping_add(1);
        true
    }

    pub fn publish_full_at(
        &mut self,
        builder: &ass::AssScript,
        cues: &[Cue],
        visible_indices: &[usize],
        time_ms: u64,
    ) -> bool {
        let full = match self.full_text.clone() {
            Some(text) => text,
            None => {
                let text = Arc::new(builder.render(cues, false));
                self.full_text = Some(text.clone());
                text
            }
        };
        trace!(
            "libass: full @{time_ms}ms ({} events)",
            dialogue_count(&full)
        );
        crate::bench::count(crate::bench::Stat::AssPublish);

        self.last_visible_text = Some(Arc::new(builder.render_visible_indices(
            cues,
            visible_indices,
            false,
        )));
        self.rendered_at = Some(time_ms);
        self.script = full;
        self.load_state = AssLoadState::Full;
        self.script_gen = self.script_gen.wrapping_add(1);
        true
    }

    pub fn refresh_after_edit(
        &mut self,
        builder: Option<&ass::AssScript>,
        cues: &[Cue],
        visible_indices: &[usize],
        time_ms: u64,
    ) {
        // Everything downstream rebuilds from the cue model on the next seek.
        self.full_text = None;
        self.load_state = AssLoadState::Stale;

        if cues.is_empty() {
            self.last_visible_text = None;
            self.rendered_at = None;
            if !self.script.is_empty() {
                self.script = Arc::new(String::new());
                self.script_gen = self.script_gen.wrapping_add(1);
            }
            return;
        }

        // Playback is fine with the same visible-only publish: the next frame
        // promotes the track to the whole file through `refresh_for_time`.
        if let Some(builder) = builder {
            self.publish_visible_at(builder, cues, visible_indices, time_ms);
        }
    }

    pub fn refresh_for_time(
        &mut self,
        builder: Option<&ass::AssScript>,
        cues: &[Cue],
        index: &CueTimeIndex,
        time_ms: u64,
    ) {
        let Some(builder) = builder else {
            return;
        };
        match self.load_state {
            AssLoadState::Stale => {
                // A visible publish after an edit already compared the set at
                // this time, so a matching stamp means there is nothing to do.
                if cues.is_empty() || self.rendered_at == Some(time_ms) {
                    return;
                }
                let mut indices = Vec::new();
                let scanned = index.collect_at(time_ms, false, &mut indices);
                crate::bench::add(crate::bench::Stat::CuesScanned, scanned);
                self.publish_visible_at(builder, cues, &indices, time_ms);
            }
            // Seeking needs the whole file again; the visible track only covers
            // the frame it was published for.
            AssLoadState::VisibleAt(loaded) if loaded != time_ms => {
                let mut indices = Vec::new();
                let scanned = index.collect_at(time_ms, false, &mut indices);
                crate::bench::add(crate::bench::Stat::CuesScanned, scanned);
                self.publish_full_at(builder, cues, &indices, time_ms);
            }
            _ => {}
        }
    }
}

impl Editor {
    /// Publishes the whole script, caching it for later seeks.
    pub(in crate::editor) fn publish_full_ass_at(&mut self, time_ms: u64) -> bool {
        let Some(builder) = self.ass_builder.clone() else {
            return false;
        };
        let indices = self.visible_cue_indices_at(time_ms, false);
        self.ass_track
            .publish_full_at(&builder, &self.cues, &indices, time_ms)
    }

    /// Publishes the events visible at the current frame after an edit.
    ///
    /// The track is marked stale even when nothing visible changed, so a later
    /// seek rebuilds from the cue model instead of trusting the old track.
    pub(in crate::editor) fn refresh_ass_after_edit(
        &mut self,
        dirty: CueTableDirty,
        cx: &mut Context<Self>,
    ) {
        self.modified = true;
        self.edit_gen = self.edit_gen.wrapping_add(1);
        self.cue_table_dirty.merge(dirty);

        let time_ms = self.current_ms();
        let indices = if self.cues.is_empty() || self.ass_builder.is_none() {
            Vec::new()
        } else {
            self.visible_cue_indices_at(time_ms, false)
        };
        self.ass_track
            .refresh_after_edit(self.ass_builder.as_ref(), &self.cues, &indices, time_ms);

        self.sync_active_cue(cx);
        self.sync_playhead(cx);
        self.sync_ass();
    }

    /// Publishes a visual tool's tag changes and reloads the cue editor so its
    /// text shows the new overrides.
    pub(in crate::editor) fn refresh_ass_after_visual_edit(
        &mut self,
        dirty: CueTableDirty,
        cx: &mut Context<Self>,
    ) {
        self.cue_editor_stale = true;
        self.refresh_ass_after_edit(dirty, cx);
    }

    /// Applies a rewritten `[V4+ Styles]` block, optionally renaming a style in the cues.
    pub(in crate::editor) fn apply_style_change(
        &mut self,
        styles: &AssStyleSet,
        rename: Option<(String, String)>,
        cx: &mut Context<Self>,
    ) {
        {
            let Some(builder) = self.ass_builder.as_mut() else {
                return;
            };
            if rename.is_none() && builder.styles() == *styles {
                return;
            }
            builder.set_styles(styles);
        }

        let dirty = if let Some((old, new)) = rename {
            let mut indices = BTreeSet::new();
            for (index, cue) in self.cues.iter_mut().enumerate() {
                let mut changed = false;
                if cue.style.eq_ignore_ascii_case(&old) {
                    cue.style = new.clone();
                    changed = true;
                }
                let next_text = rename_style_in_text(&cue.text, &old, &new);
                if next_text != cue.text {
                    cue.text = next_text;
                    changed = true;
                }
                let next_translation = rename_style_in_text(&cue.translation, &old, &new);
                if next_translation != cue.translation {
                    cue.translation = next_translation;
                    changed = true;
                }
                let next_prefix = rename_style_in_text(&cue.prefix, &old, &new);
                if next_prefix != cue.prefix {
                    cue.prefix = next_prefix;
                    changed = true;
                }
                if let Some(meta) = &mut cue.ass {
                    let next_body = rename_style_in_text(&meta.body, &old, &new);
                    if next_body != meta.body {
                        meta.body = next_body;
                        changed = true;
                    }
                }
                if changed {
                    indices.insert(index);
                }
            }
            CueTableDirty::from_indices(indices)
        } else {
            CueTableDirty::Clean
        };

        self.cue_editor_stale = true;
        self.refresh_ass_after_edit(dirty, cx);
        trace!("style: applied {} style(s)", styles.styles.len());
        cx.notify();
    }

    /// Rescales the script, its styles and the cue overrides in one step.
    pub(in crate::editor) fn resample_subtitles(
        &mut self,
        settings: ResampleSettings,
        cx: &mut Context<Self>,
    ) -> Result<(u32, u32), String> {
        let Some(mut builder) = self.ass_builder.clone() else {
            return Err("Load subtitles before resampling".into());
        };
        let mut cues = self.cues.clone();
        let report = resample(&mut builder, &mut cues, &settings)?;

        self.ass_builder = Some(builder);
        self.cues = cues;
        self.ass_play_res = report.destination;
        // The resampled header describes itself; `sync_ass` must not rebuild it
        // at the video size, which would throw the new styles away.
        self.ass_generated = false;
        self.cue_editor_stale = true;
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.status = format!(
            "Resampled subtitles to {}x{}",
            report.destination.0, report.destination.1
        )
        .into();
        trace!(
            "resample: {}x{} -> {}x{} (matrix converted: {})",
            settings.source_x,
            settings.source_y,
            report.destination.0,
            report.destination.1,
            report.matrix_converted
        );
        self.notify_style_manager(cx);
        cx.notify();
        Ok(report.destination)
    }

    /// Refreshes the Style Manager after a change it did not initiate itself.
    ///
    /// Never call this from inside a manager update: entities cannot be re-entered.
    pub(in crate::editor) fn notify_style_manager(&mut self, cx: &mut Context<Self>) {
        let Some(handle) = self.style_manager_window else {
            return;
        };
        let Some(builder) = &self.ass_builder else {
            return;
        };
        let styles = builder.styles();
        handle
            .update(cx, |manager, _, cx| manager.set_current_styles(styles, cx))
            .ok();
    }

    /// Advances the load state as playback or seeking moves the clock.
    pub(in crate::editor) fn refresh_ass_for_time(&mut self) {
        let Some(builder) = self.ass_builder.as_ref() else {
            return;
        };
        let time = self.current_ms();
        let mut cache = self.cue_time_index.borrow_mut();
        let index = cache.ensure(&self.cues, self.cue_timing_gen);
        self.ass_track
            .refresh_for_time(Some(builder), &self.cues, index, time);
    }

    /// Hands the current script to the video surface, which owns the renderer.
    pub(in crate::editor) fn sync_ass(&mut self) {
        let _bench = crate::bench::timer(crate::bench::Stat::SyncAssTime);
        // A generated script's PlayRes has to match the video, which is unknown
        // until the decoder has parsed the stream.
        if self.ass_generated
            && let Some(player) = &self.player
        {
            let size = player.video_size();
            if size.0 > 0 && size.1 > 0 && size != self.ass_play_res {
                trace!("script: rebuilt for {}x{}", size.0, size.1);
                self.ass_play_res = size;
                self.ass_builder = Some(if self.subtitle_path.is_none() && !self.modified {
                    ass::AssScript::new_file(size.0, size.1)
                } else {
                    ass::AssScript::default_for(size.0, size.1)
                });
                self.edit_gen = self.edit_gen.wrapping_add(1);
                self.ass_track.full_text = None;
                self.ass_track.last_visible_text = None;
                self.ass_track.rendered_at = None;
                self.publish_full_ass_at(self.current_ms());
            }
        }

        self.refresh_ass_for_time();

        if self.ass_track.script_applied == self.ass_track.script_gen {
            return;
        }
        if let Some(player) = &self.player {
            let script = (!self.ass_track.script.is_empty()).then(|| self.ass_track.script.clone());
            player.set_subtitles(script);
            trace!(
                "overlay: published script ({} bytes)",
                self.ass_track.script.len()
            );
        }
        self.ass_track.script_applied = self.ass_track.script_gen;
    }
}

fn dialogue_count(script: &str) -> usize {
    script
        .lines()
        .filter(|line| line.starts_with("Dialogue:"))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visible_at(index: &CueTimeIndex, ms: u64) -> Vec<usize> {
        let mut out = Vec::new();
        index.collect_at(ms, false, &mut out);
        out
    }

    #[test]
    fn offscreen_edit_skips_reload_when_snapshot_matches_current_track() {
        let builder = ass::AssScript::default_for(1280, 720);
        let mut cues = vec![
            Cue::new(1, 0, 1_000, "visible"),
            Cue::new(2, 5_000, 6_000, "offscreen"),
        ];
        let index = CueTimeIndex::build(&cues);
        let mut track = AssTrackState::new(Arc::new(builder.render(&cues, false)));
        track.publish_full_at(&builder, &cues, &visible_at(&index, 500), 500);
        let gen_after_full = track.script_gen;

        // Paused off-screen edit at the same timestamp skips libass reload and
        // stays Stale because `script` still holds the old Full track.
        cues[1].text = "offscreen edit 1".into();
        track.refresh_after_edit(Some(&builder), &cues, &visible_at(&index, 500), 500);
        assert_eq!(track.script_gen, gen_after_full);
        assert_eq!(track.load_state, AssLoadState::Stale);

        // Moving to another timestamp while Stale transitions to VisibleAt,
        // then advancing again promotes to Full with the updated off-screen cue.
        track.refresh_for_time(Some(&builder), &cues, &index, 600);
        let gen_after_visible = track.script_gen;
        assert_eq!(gen_after_visible, gen_after_full + 1);
        assert_eq!(track.load_state, AssLoadState::VisibleAt(600));

        // While holding a visible-only track (`Arc::ptr_eq`), off-screen edits
        // at another timestamp with identical visible text also skip reloading.
        cues[1].text = "offscreen edit 2".into();
        track.refresh_after_edit(Some(&builder), &cues, &visible_at(&index, 700), 700);
        assert_eq!(track.script_gen, gen_after_visible);
        assert_eq!(track.load_state, AssLoadState::VisibleAt(700));
        assert_eq!(track.rendered_at, Some(700));

        // Next frame advances to 740ms -> promotes to Full with the latest edit.
        track.refresh_for_time(Some(&builder), &cues, &index, 740);
        assert_eq!(track.script_gen, gen_after_visible + 1);
        assert_eq!(track.load_state, AssLoadState::Full);
        assert!(track.script.contains("offscreen edit 2"));
    }

    #[test]
    fn deleting_offscreen_cue_from_full_purges_it_on_later_seek() {
        let builder = ass::AssScript::default_for(1280, 720);
        let mut cues = vec![
            Cue::new(1, 1_000, 2_000, "to delete"),
            Cue::new(2, 8_000, 9_000, "later"),
        ];
        let full_index = CueTimeIndex::build(&cues);
        let mut track = AssTrackState::new(Arc::new(builder.render(&cues, false)));
        track.publish_full_at(&builder, &cues, &visible_at(&full_index, 5_000), 5_000);
        let gen_after_full = track.script_gen;

        // Delete cue 1 while paused at 5_000ms (0 visible cues there).
        cues.remove(0);
        let after_delete_index = CueTimeIndex::build(&cues);
        track.refresh_after_edit(
            Some(&builder),
            &cues,
            &visible_at(&after_delete_index, 5_000),
            5_000,
        );
        assert_eq!(track.script_gen, gen_after_full);
        assert_eq!(track.load_state, AssLoadState::Stale);

        // Seeking back to 1_500ms (where cue 1 used to live) leaves the old
        // snapshot invalid for 1_500ms and publishes a script without cue 1.
        track.refresh_for_time(Some(&builder), &cues, &after_delete_index, 1_500);
        assert_eq!(track.script_gen, gen_after_full + 1);
        assert_eq!(track.load_state, AssLoadState::VisibleAt(1_500));
        assert!(!track.script.contains("to delete"));
    }

    #[test]
    fn deleting_active_cue_after_full_publish_at_earlier_time_reloads() {
        let builder = ass::AssScript::default_for(1280, 720);
        let mut cues = vec![
            Cue::new(1, 0, 10_000, "cue A"),
            Cue::new(2, 2_000, 3_000, "cue B"),
        ];
        let full_index = CueTimeIndex::build(&cues);
        let mut track = AssTrackState::new(Arc::new(builder.render(&cues, false)));

        // Play starts at 0ms: renderer holds Full(A, B), while `last_visible_text`
        // only holds the 0ms subset `[A]`.
        track.publish_full_at(&builder, &cues, &visible_at(&full_index, 0), 0);
        let gen_after_full = track.script_gen;

        // Pause at 2_500ms (while `B` is active on screen) and delete `B`.
        // The new visible subset `[A]` matches the stale 0ms snapshot text,
        // so `publish_visible_at` must NOT treat it as unchanged.
        cues.remove(1);
        let after_delete_index = CueTimeIndex::build(&cues);
        track.refresh_after_edit(
            Some(&builder),
            &cues,
            &visible_at(&after_delete_index, 2_500),
            2_500,
        );
        assert_eq!(track.script_gen, gen_after_full + 1);
        assert_eq!(track.load_state, AssLoadState::VisibleAt(2_500));
        assert!(track.script.contains("cue A"));
        assert!(!track.script.contains("cue B"));
    }

    #[test]
    fn empty_cues_only_bump_script_gen_when_script_was_non_empty() {
        let builder = ass::AssScript::default_for(1280, 720);
        let cues: Vec<Cue> = Vec::new();
        let mut track = AssTrackState::new(Arc::new(String::from("Dialogue: old")));
        let initial_gen = track.script_gen;

        track.refresh_after_edit(Some(&builder), &cues, &[], 0);
        assert!(track.script.is_empty());
        assert_eq!(track.script_gen, initial_gen + 1);

        // Subsequent edits while cues remain empty do not bump script_gen.
        track.refresh_after_edit(Some(&builder), &cues, &[], 0);
        assert_eq!(track.script_gen, initial_gen + 1);
    }

    #[test]
    fn visible_cue_edit_bumps_script_gen_and_updates_script() {
        let builder = ass::AssScript::default_for(1280, 720);
        let mut cues = vec![Cue::new(1, 0, 2_000, "hello")];
        let index = CueTimeIndex::build(&cues);
        let mut track = AssTrackState::new(Arc::new(builder.render(&cues, false)));
        let gen0 = track.script_gen;

        cues[0].text = "hello!".into();
        track.refresh_after_edit(Some(&builder), &cues, &visible_at(&index, 500), 500);
        assert_eq!(track.script_gen, gen0 + 1);
        assert_eq!(track.load_state, AssLoadState::VisibleAt(500));
        assert!(track.script.contains("hello!"));
    }
}
