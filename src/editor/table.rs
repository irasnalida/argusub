//! The cue table: a virtualized list of the loaded subtitles.

use std::ops::Range;

use gpui_kit::{
    Context, IntoElement, Modifiers, MouseButton, MouseDownEvent, Window, anchored, div,
    prelude::*, px, rgb, uniform_list,
};

use crate::{
    subtitles::{CueField, active_cue, format_ts},
    theme::*,
    trace::trace,
};

use super::{
    Editor,
    rows::{can_move_down, can_move_up},
};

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
            .id("cue-header")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.table_focus, cx);
                }),
            )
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
                .id("cue-empty")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        window.focus(&this.table_focus, cx);
                    }),
                )
                .flex_1()
                .min_h(px(0.))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(ROW_FONT_SIZE))
                .text_color(rgb(TEXT_DIM))
                .child("No cues yet — draw an OCR box or open a subtitle file with Ctrl+O")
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
                                        this.row_menu = None;
                                        window.focus(&this.table_focus, cx);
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
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(
                                        move |this, _event: &MouseDownEvent, window, cx| {
                                            window.focus(&this.table_focus, cx);
                                            let Some(id) = this.cues.get(index).map(|cue| cue.id)
                                            else {
                                                return;
                                            };
                                            if !this.selected_ids.contains(&id) {
                                                this.selected_ids.clear();
                                                this.selected_ids.insert(id);
                                                this.anchor_id = Some(id);
                                                this.cue_editor_loaded = None;
                                                this.load_cue_editor(window, cx);
                                            }
                                            cx.notify();
                                        },
                                    ),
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
            .id("cue-table-panel")
            .track_focus(&self.table_focus)
            .key_context("CueTable")
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.table_focus, cx);
                    this.row_menu = Some(event.position);
                    cx.notify();
                }),
            )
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

    /// The cue-row context menu, positioned at the last right-click.
    pub(super) fn row_context_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(position) = self.row_menu else {
            return div().into_any_element();
        };
        let selected = if self.selected_ids.is_empty() {
            self.anchor_id.into_iter().collect()
        } else {
            self.selected_ids.clone()
        };
        let has_selection = !selected.is_empty();
        let can_up = can_move_up(&self.cues, &selected);
        let can_down = can_move_down(&self.cues, &selected);

        let menu = div()
            .id("cue-row-menu")
            .w(px(210.))
            .py(px(3.))
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .rounded_md()
            .shadow_md()
            .text_xs()
            .text_color(rgb(TEXT))
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.row_menu = None;
                cx.notify();
            }))
            .child(context_item(
                ("cue-menu-before", 0),
                "Insert Line Before",
                "",
                true,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.insert_line(false, window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-after", 1),
                "Insert Line After",
                "",
                true,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.insert_line(true, window, cx);
                }),
            ))
            .child(context_separator())
            .child(context_item(
                ("cue-menu-up", 2),
                "Move Line Up",
                "Alt+Up",
                can_up,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.move_lines(true, window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-down", 3),
                "Move Line Down",
                "Alt+Down",
                can_down,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.move_lines(false, window, cx);
                }),
            ))
            .child(context_separator())
            .child(context_item(
                ("cue-menu-copy", 4),
                "Copy Lines",
                "Ctrl+C",
                has_selection,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.copy_lines(window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-cut", 5),
                "Cut Lines",
                "Ctrl+X",
                has_selection,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.cut_lines(window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-paste", 6),
                "Paste Lines",
                "Ctrl+V",
                true,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.paste_lines(window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-paste-over", 9),
                "Paste Lines Over...",
                "Ctrl+Shift+V",
                true,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.open_paste_over(window, cx);
                }),
            ))
            .child(context_separator())
            .child(context_item(
                ("cue-menu-delete", 7),
                "Delete Lines",
                "Del",
                has_selection,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.delete_lines(window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-select-all", 8),
                "Select All",
                "Ctrl+A",
                !self.cues.is_empty(),
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.select_all_cues(window, cx);
                }),
            ));

        anchored()
            .position(position)
            .snap_to_window_with_margin(px(4.))
            .child(menu)
            .into_any_element()
    }
}

fn context_item(
    id: (&'static str, usize),
    label: &'static str,
    shortcut: &'static str,
    enabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .mx(px(3.))
        .px_2()
        .h(px(24.))
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .rounded_sm()
        .text_color(rgb(if enabled { TEXT } else { TEXT_DIM }))
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(rgb(PANEL_HI)))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .when(!enabled, |this| this.opacity(0.5))
        .child(label)
        .child(div().text_color(rgb(TEXT_DIM)).child(shortcut))
}

fn context_separator() -> impl IntoElement {
    div().h(px(1.)).mx(px(6.)).my(px(3.)).bg(rgb(BORDER))
}
