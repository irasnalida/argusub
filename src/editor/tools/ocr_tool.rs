//! Crop OCR: capture the current frame, send the selected region to Gemini,
//! and write the recognized text and translation into a cue.

use std::sync::Arc;

use anyhow::Context as _;
use gpui_kit::{AppContext, Context};

use crate::{
    ocr::{self, OcrArea, OcrResult},
    secrets,
    subtitles::Cue,
};

use super::{Editor, visual_tool::Point};
use crate::editor::CueTableDirty;

/// The crop box currently being dragged, in video-local display pixels.
#[derive(Clone, Copy, Debug)]
pub(in crate::editor) struct OcrDragState {
    pub start: Point,
    pub current: Point,
    pub overwrite: bool,
}

impl Editor {
    /// Creates the default ASS script for a video that has no subtitle file, so
    /// a newly inserted OCR cue has a track to render.
    fn ensure_ass_builder(&mut self) {
        let (width, height) = self
            .player
            .as_ref()
            .map(|player| player.video_size())
            .filter(|(width, height)| *width > 0 && *height > 0)
            .unwrap_or((384, 288));
        let needs_builder = self.ass_builder.is_none()
            || (self.ass_generated && self.cues.is_empty() && self.ass_play_res != (width, height));
        if !needs_builder {
            return;
        }
        let builder = if self.cues.is_empty() {
            crate::ass::AssScript::new_file(width, height)
        } else {
            crate::ass::AssScript::default_for(width, height)
        };
        self.ass_script = Arc::new(builder.render(&self.cues, false));
        self.ass_script_gen = self.ass_script_gen.wrapping_add(1);
        self.ass_builder = Some(builder);
        self.ass_generated = true;
        self.ass_play_res = (width, height);
        self.ass_full_text = None;
        self.ass_last_visible_text = None;
        self.ass_rendered_at = None;
        self.ass_load_state = super::AssLoadState::Full;
    }

    /// Starts OCR for a normalized crop area. `overwrite` replaces the anchor
    /// cue instead of creating a new cue at the playhead.
    pub(in crate::editor) fn start_ocr(
        &mut self,
        area: OcrArea,
        overwrite: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self.video_path.clone() else {
            self.status = "Open a video before running OCR".into();
            cx.notify();
            return;
        };
        if !secrets::gemini_key_configured() {
            self.status = "Gemini API key is not set. Open Settings (Ctrl+,) and add it.".into();
            cx.notify();
            return;
        }
        if area.is_empty() {
            self.status = "Draw a larger OCR crop".into();
            cx.notify();
            return;
        }

        // Keep the OCR frame on screen while the request runs, and make sure a
        // script exists even when the video was opened without subtitles.
        if let Some(player) = &self.player {
            player.pause();
        }
        self.ensure_ass_builder();
        let style = self
            .anchor_cue()
            .map(|cue| cue.style.clone())
            .or_else(|| {
                self.ass_builder.as_ref().and_then(|builder| {
                    builder
                        .styles()
                        .styles
                        .first()
                        .map(|style| style.name().to_string())
                })
            })
            .unwrap_or_else(|| crate::subtitles::DEFAULT_STYLE_NAME.to_string());
        let start_ms = self.current_ms();
        let overwrite_id = overwrite
            .then(|| self.anchor_cue().map(|cue| cue.id))
            .flatten();
        let is_new = overwrite_id.is_none();

        let cue_id = match overwrite_id {
            Some(id) => id,
            None => {
                let id = self.cues.iter().map(|cue| cue.id).max().unwrap_or(0) + 1;
                let end_ms = self
                    .cues
                    .iter()
                    .filter(|cue| cue.start_ms > start_ms)
                    .map(|cue| cue.start_ms)
                    .min()
                    .unwrap_or(start_ms + 2_000)
                    .max(start_ms + 500);
                let index = self
                    .cues
                    .iter()
                    .position(|cue| cue.start_ms > start_ms)
                    .unwrap_or(self.cues.len());
                let mut cue = Cue::new(id, start_ms, end_ms, "Scanning...");
                cue.style = style;
                self.cues.insert(index, cue);
                self.bump_cue_timing_gen();
                self.selected_ids.clear();
                self.selected_ids.insert(id);
                self.anchor_id = Some(id);
                self.anchor_index.set(Some(index));
                self.cue_editor_stale = true;
                self.refresh_ass_after_edit(CueTableDirty::All, cx);
                id
            }
        };

        self.status = "Scanning subtitles...".into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    // The key is read only on the background worker; the UI
                    // never receives the decrypted value.
                    let api_key = secrets::load_gemini_key()?
                        .filter(|key| !key.trim().is_empty())
                        .context("Gemini API key is not configured")?;
                    let frame = gpui_video::capture_frame(&path, start_ms)?;
                    ocr::recognize_frame(
                        &api_key,
                        ocr::DEFAULT_GEMINI_MODEL,
                        ocr::DEFAULT_TARGET_LANGUAGE,
                        &frame,
                        area,
                    )
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.apply_ocr_result(cue_id, is_new, result, cx)
            });
        })
        .detach();
    }

    fn apply_ocr_result(
        &mut self,
        cue_id: u64,
        is_new: bool,
        result: anyhow::Result<OcrResult>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.cues.iter().position(|cue| cue.id == cue_id) else {
            return;
        };

        match result {
            Ok(ocr) if !ocr.text.is_empty() => {
                let cue = &mut self.cues[index];
                cue.text = ocr.text;
                cue.translation = ocr.translation;
                if let Some(meta) = &mut cue.ass {
                    meta.source_dirty = true;
                }
                if is_new {
                    let id = self.cues[index].id;
                    self.selected_ids.clear();
                    self.selected_ids.insert(id);
                    self.anchor_id = Some(id);
                    self.anchor_index.set(Some(index));
                }
                self.status = "OCR complete".into();
                self.cue_editor_stale = true;
                self.refresh_ass_after_edit(CueTableDirty::index(index), cx);
            }
            Ok(_) => {
                let dirty = if is_new {
                    self.cues.remove(index);
                    self.bump_cue_timing_gen();
                    self.fix_ocr_selection(index);
                    CueTableDirty::All
                } else {
                    CueTableDirty::Clean
                };
                self.status = "OCR found no text".into();
                self.refresh_ass_after_edit(dirty, cx);
            }
            Err(error) => {
                let dirty = if is_new {
                    self.cues.remove(index);
                    self.bump_cue_timing_gen();
                    self.fix_ocr_selection(index);
                    CueTableDirty::All
                } else {
                    CueTableDirty::Clean
                };
                self.status = format!("OCR error: {error:#}").into();
                self.refresh_ass_after_edit(dirty, cx);
            }
        }
        cx.notify();
    }

    fn fix_ocr_selection(&mut self, removed_index: usize) {
        self.selected_ids.clear();
        if self.cues.is_empty() {
            self.anchor_id = None;
            self.anchor_index.set(None);
        } else {
            let index = removed_index.min(self.cues.len() - 1);
            let id = self.cues[index].id;
            self.selected_ids.insert(id);
            self.anchor_id = Some(id);
            self.anchor_index.set(Some(index));
        }
        self.cue_editor_stale = true;
    }
}
