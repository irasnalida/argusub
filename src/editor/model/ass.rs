//! ASS script generation and publishing to the video surface.

use std::{collections::BTreeSet, sync::Arc};

use gpui_kit::Context;

use crate::ass::{self, AssStyleSet, ResampleSettings, rename_style_in_text, resample};
use crate::trace::trace;

use crate::editor::{AssLoadState, CueTableDirty, Editor};

impl Editor {
    pub(in crate::editor) fn publish_visible_ass_at(&mut self, time_ms: u64) -> bool {
        if self.ass_builder.is_none() {
            return false;
        }
        let indices = self.visible_cue_indices_at(time_ms, false);
        let builder = self.ass_builder.as_ref().expect("checked above");
        let text = builder.render_visible_indices(&self.cues, &indices, false);
        let unchanged = self.ass_rendered_at == Some(time_ms)
            && self
                .ass_last_visible_text
                .as_deref()
                .is_some_and(|last| last == text.as_str());
        if unchanged {
            trace!("libass: unchanged visible @{time_ms}ms");
            return false;
        }

        trace!(
            "libass: visible @{time_ms}ms ({} events)",
            dialogue_count(&text)
        );
        crate::bench::count(crate::bench::Stat::AssPublish);
        let text = Arc::new(text);
        self.ass_script = text.clone();
        self.ass_last_visible_text = Some(text);
        self.ass_rendered_at = Some(time_ms);
        self.ass_load_state = AssLoadState::VisibleAt(time_ms);
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        true
    }

    /// Publishes the whole script, caching it for later seeks.
    pub(in crate::editor) fn publish_full_ass_at(&mut self, time_ms: u64) -> bool {
        let Some(builder) = self.ass_builder.clone() else {
            return false;
        };
        let full = match self.ass_full_text.clone() {
            Some(text) => text,
            None => {
                let text = Arc::new(builder.render(&self.cues, false));
                self.ass_full_text = Some(text.clone());
                text
            }
        };
        trace!(
            "libass: full @{time_ms}ms ({} events)",
            dialogue_count(&full)
        );
        crate::bench::count(crate::bench::Stat::AssPublish);

        let indices = self.visible_cue_indices_at(time_ms, false);
        self.ass_last_visible_text = Some(Arc::new(
            builder.render_visible_indices(&self.cues, &indices, false),
        ));
        self.ass_rendered_at = Some(time_ms);
        self.ass_script = full;
        self.ass_load_state = AssLoadState::Full;
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        true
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
        self.cue_table_dirty.merge(dirty);
        // Everything downstream rebuilds from the cue model on the next seek.
        self.ass_full_text = None;
        self.ass_load_state = AssLoadState::Stale;

        if self.cues.is_empty() {
            self.ass_last_visible_text = None;
            self.ass_rendered_at = None;
            if !self.ass_script.is_empty() {
                self.ass_script = Arc::new(String::new());
            }
            self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
            self.sync_active_cue(cx);
            self.sync_playhead(cx);
            self.sync_ass();
            return;
        }

        // Playback is fine with the same visible-only publish: the next frame
        // promotes the track to the whole file through `refresh_ass_for_time`.
        if !self.publish_visible_ass_at(self.current_ms()) {
            self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        }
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
        if self.ass_builder.is_none() {
            return;
        }
        let time = self.current_ms();
        match self.ass_load_state {
            AssLoadState::Stale => {
                // A visible publish after an edit already compared the set at
                // this time, so a matching stamp means there is nothing to do.
                if self.cues.is_empty() || self.ass_rendered_at == Some(time) {
                    return;
                }
                self.publish_visible_ass_at(time);
            }
            // Seeking needs the whole file again; the visible track only covers
            // the frame it was published for.
            AssLoadState::VisibleAt(loaded) if loaded != time => {
                self.publish_full_ass_at(time);
            }
            _ => {}
        }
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
                    // Aegisub's blank new file keeps its own Default style.
                    ass::AssScript::new_file(size.0, size.1)
                } else {
                    ass::AssScript::default_for(size.0, size.1)
                });
                self.ass_full_text = None;
                self.ass_last_visible_text = None;
                self.ass_rendered_at = None;
                self.publish_full_ass_at(self.current_ms());
            }
        }

        self.refresh_ass_for_time();

        if self.ass_script_applied == self.ass_script_gen {
            return;
        }
        if let Some(player) = &self.player {
            let script = (!self.ass_script.is_empty()).then(|| self.ass_script.clone());
            player.set_subtitles(script);
            trace!(
                "overlay: published script ({} bytes)",
                self.ass_script.len()
            );
        }
        self.ass_script_applied = self.ass_script_gen;
    }
}

fn dialogue_count(script: &str) -> usize {
    script
        .lines()
        .filter(|line| line.starts_with("Dialogue:"))
        .count()
}
