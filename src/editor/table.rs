//! The cue table: a virtualized list of the loaded subtitles.

use std::ops::Range;

use gpui_kit::{
    Context, IntoElement, Modifiers, MouseButton, MouseDownEvent, Window, div, prelude::*, px, rgb,
    uniform_list,
};

use crate::{
    subtitles::{CueField, active_cue, format_ts},
    theme::*,
    trace::trace,
};

use super::Editor;

// Cue table columns. Shared by the header and the rows so they stay aligned.
const COL_INDEX_W: f32 = 40.;
const COL_START_W: f32 = 110.;
const COL_END_W: f32 = 110.;
const COL_STYLE_W: f32 = 64.;
const COL_CPS_W: f32 = 32.;

const HEADER_FONT_SIZE: f32 = 11.;
const HEADER_H: f32 = 24.;
const ROW_H: f32 = 30.;
const ROW_FONT_SIZE: f32 = 14.;

impl Editor {
    pub(super) fn cue_table(&self, height: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .h(px(HEADER_H))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .bg(rgb(PANEL_HI))
            .text_size(px(HEADER_FONT_SIZE))
            .text_color(rgb(TEXT_DIM))
            .child(cell(COL_INDEX_W, "#"))
            .child(cell(COL_START_W, "START"))
            .child(cell(COL_END_W, "END"))
            .child(cell(COL_STYLE_W, "STYLE"))
            .child(cell(COL_CPS_W, "CPS"))
            .child(div().flex_1().min_w(px(0.)).child("SOURCE"))
            .child(div().flex_1().min_w(px(0.)).child("TRANSLATION"));

        let body = if self.cues.is_empty() {
            div()
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(ROW_FONT_SIZE))
                .text_color(rgb(TEXT_DIM))
                .child("No cues yet — draw an OCR box or open a subtitle file with Ctrl+Shift+O")
                .into_any_element()
        } else {
            uniform_list(
                "cue-table",
                self.cues.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    let active = active_cue(&this.cues, this.current_ms());
                    range
                        .map(|index| {
                            let cue = &this.cues[index];
                            let is_selected = this.selected_ids.contains(&cue.id);
                            let is_active = active == Some(index);
                            let text = cue
                                .editor_text(CueField::Source)
                                .replace('\r', "\\r")
                                .replace('\n', "\\n");
                            let translation =
                                cue.translation.replace('\r', "\\r").replace('\n', "\\n");
                            let cps = cue
                                .cps()
                                .map(|cps| cps.to_string())
                                .unwrap_or_else(|| "—".to_string());

                            div()
                                .id(("cue", index))
                                .w_full()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .h(px(ROW_H))
                                .text_size(px(ROW_FONT_SIZE))
                                .cursor_pointer()
                                .text_color(rgb(if is_active { 0xffffff } else { TEXT }))
                                .bg(rgb(if is_selected {
                                    ROW_SELECTED
                                } else if is_active {
                                    ROW_ACTIVE
                                } else {
                                    PANEL
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        if event.click_count >= 2 {
                                            this.select_row(
                                                index,
                                                Modifiers::default(),
                                                window,
                                                cx,
                                            );
                                            this.seek_to_cue(index);
                                        } else {
                                            this.select_row(index, event.modifiers, window, cx);
                                        }
                                    }),
                                )
                                .child(cell(COL_INDEX_W, (index + 1).to_string()))
                                .child(
                                    cell(COL_START_W, format_ts(cue.start_ms))
                                        .font_family(TAG_FONT),
                                )
                                .child(cell(COL_END_W, format_ts(cue.end_ms)).font_family(TAG_FONT))
                                .child(
                                    cell(COL_STYLE_W, cue.style.clone())
                                        .overflow_hidden()
                                        .whitespace_nowrap(),
                                )
                                .child(cell(COL_CPS_W, cps).text_left().font_family(TAG_FONT))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(text),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(translation),
                                )
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .w_full()
            .flex_1()
            .min_h(px(0.))
            .into_any_element()
        };

        div()
            .w_full()
            .h(px(height))
            .min_h(px(0.))
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(header)
            .child(body)
    }

    pub(super) fn select_row(
        &mut self,
        index: usize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.cues.get(index).map(|cue| cue.id) else {
            return;
        };
        let additive = modifiers.control || modifiers.platform;
        let anchor = self
            .anchor_id
            .and_then(|id| self.cues.iter().position(|cue| cue.id == id));

        if modifiers.shift {
            if let Some(anchor) = anchor {
                let (start, end) = if anchor <= index {
                    (anchor, index)
                } else {
                    (index, anchor)
                };
                let ids: Vec<u64> = self.cues[start..=end].iter().map(|cue| cue.id).collect();
                if additive {
                    self.selected_ids.extend(ids);
                } else {
                    self.selected_ids = ids.into_iter().collect();
                }
            } else {
                self.selected_ids.clear();
                self.selected_ids.insert(id);
                self.anchor_id = Some(id);
            }
        } else if additive {
            if !self.selected_ids.remove(&id) {
                self.selected_ids.insert(id);
            }
            self.anchor_id = Some(id);
        } else {
            self.selected_ids.clear();
            self.selected_ids.insert(id);
            self.anchor_id = Some(id);
        }

        self.load_cue_editor(window, cx);
        // Selecting a row is a manual transport: drop a pending line-play stop.
        self.play_until_ms = None;
        trace!(
            "select: cue {} ({} selected)",
            index + 1,
            self.selected_ids.len()
        );
        cx.notify();
    }

    fn seek_to_cue(&self, index: usize) {
        let (Some(cue), Some(player)) = (self.cues.get(index), self.player.as_ref()) else {
            return;
        };
        // Jump to the first frame on which a line starting at `start_ms` is visible.
        let frame = ((cue.start_ms as f64 * player.fps()) / 1000.0).ceil() as usize;
        trace!(
            "seek: cue {} @ {}ms (frame {frame})",
            index + 1,
            cue.start_ms
        );
        player.seek_to_frame(frame);
    }
}
