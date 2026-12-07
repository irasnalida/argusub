//! Subtitle row operations: insert, delete, move and paste.
//!
//! The cue vector is both the table order and the ASS event order, so moving a
//! row is a plain vector swap followed by a script refresh. Clipboard lines use
//! the `Dialogue:` form Aegisub copies, which keeps styles and timings intact.

use std::collections::BTreeSet;

use gpui_kit::{ClipboardItem, Context, Modifiers, Window};

use crate::{
    ass::format_ass_ts,
    subtitles::{Cue, CueField, DEFAULT_STYLE_NAME, TextChoice},
    trace::trace,
};

use super::{CueTableDirty, Editor};

/// Duration given to a line inserted with no better timing information.
const DEFAULT_DURATION_MS: u64 = 2_000;
/// Keep a new line visible even when it must overlap its neighbour.
const MIN_DURATION_MS: u64 = 100;

/// The single empty line a fresh document starts with, at 0:00 for two
/// seconds.
pub(super) fn new_document_cue() -> Cue {
    Cue::new(1, 0, DEFAULT_DURATION_MS, "")
}

impl Editor {
    /// The selected cue IDs, falling back to the anchor when nothing is selected.
    pub(super) fn selected_row_ids(&self) -> BTreeSet<u64> {
        if !self.selected_ids.is_empty() {
            self.selected_ids.clone()
        } else {
            self.anchor_id.into_iter().collect()
        }
    }

    /// The anchor row, or the line under the playhead when there is no anchor.
    fn active_row_index(&self) -> Option<usize> {
        self.anchor_cue_index()
            .or_else(|| self.active_cue_at(self.current_ms()))
    }

    /// The cue the row commands act on: the anchor, else the line under the
    /// playhead.
    pub(super) fn active_row_cue(&self) -> Option<&Cue> {
        self.active_row_index()
            .and_then(|index| self.cues.get(index))
    }

    fn select_rows(
        &mut self,
        ids: BTreeSet<u64>,
        anchor: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_ids = ids;
        self.anchor_id = Some(anchor);
        self.anchor_index.set(None);
        self.cue_editor_loaded = None;
        self.load_cue_editor(window, cx);
        self.sync_playhead(cx);
        cx.notify();
    }

    fn focus_cue_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_source_editor(window, cx);
    }

    fn focus_table(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.table_focus, cx);
    }

    /// Inserts an empty line before or after the anchor, or appends one at the
    /// playhead when nothing is selected.
    pub(super) fn insert_line(&mut self, after: bool, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.active_row_index();
        let style = active
            .and_then(|index| self.cues.get(index))
            .map(|cue| cue.style.clone())
            .filter(|style| !style.is_empty())
            .unwrap_or_else(|| DEFAULT_STYLE_NAME.to_string());

        let (index, start, end) = match (active, after) {
            (Some(index), true) => {
                let start = self.cues[index].end_ms;
                (index + 1, start, clamped_end(&self.cues, start))
            }
            (Some(index), false) => {
                let end = self.cues[index].start_ms;
                (index, clamped_start(&self.cues, end), end)
            }
            (None, _) => {
                let start = self.current_ms();
                (self.cues.len(), start, clamped_end(&self.cues, start))
            }
        };
        let (start, end) = ensure_duration(start, end);

        let id = next_cue_id(&self.cues);
        let mut cue = Cue::new(id, start, end, "");
        cue.style = style;
        self.cues.insert(index.min(self.cues.len()), cue);
        self.bump_cue_timing_gen();

        trace!("row: inserted line {id} ({start}ms..{end}ms) at {}", index);
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.select_rows([id].into_iter().collect(), id, window, cx);
        self.focus_cue_editor(window, cx);
        self.status = format!(
            "Inserted line {} {}",
            index + 1,
            if after { "after" } else { "before" }
        )
        .into();
        cx.notify();
    }

    /// Duplicates the active line after itself and empties both text fields, so
    /// the drawing tool has a fresh line for its shape. Timing, style and the
    /// non-text event fields are kept.
    pub(super) fn duplicate_line_for_drawing(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> u64 {
        let id = next_cue_id(&self.cues);
        let (index, mut cue) = match self.active_row_index() {
            Some(index) => (index + 1, self.cues[index].clone()),
            None => {
                let start = self.current_ms();
                (
                    self.cues.len(),
                    Cue::new(id, start, clamped_end(&self.cues, start), ""),
                )
            }
        };
        cue.id = id;
        cue.text.clear();
        cue.translation.clear();
        cue.prefix.clear();
        if let Some(meta) = &mut cue.ass {
            meta.body.clear();
            meta.source_dirty = true;
        }
        if cue.style.is_empty() {
            cue.style = DEFAULT_STYLE_NAME.to_string();
        }
        let start_ms = cue.start_ms;
        self.cues.insert(index.min(self.cues.len()), cue);
        self.bump_cue_timing_gen();

        // Put the playhead on the new line so the video and the drawing tools
        // show it; the duplicate has the selected line's timing.
        if let Some(player) = &self.player {
            let frame = ((start_ms as f64 * player.fps()) / 1000.0).ceil() as usize;
            player.seek_to_frame(frame);
        }

        trace!("row: created drawing line {id} at {index}");
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.select_rows([id].into_iter().collect(), id, window, cx);
        self.status = "Created a drawing line".into();
        cx.notify();
        id
    }

    pub(super) fn delete_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_row_ids();
        if ids.is_empty() {
            return;
        }
        let indices: Vec<usize> = self
            .cues
            .iter()
            .enumerate()
            .filter(|(_, cue)| ids.contains(&cue.id))
            .map(|(index, _)| index)
            .collect();
        let (Some(&first), Some(&last)) = (indices.first(), indices.last()) else {
            return;
        };
        let fallback_style = self.cues[first].style.clone();
        let new_anchor = self
            .cues
            .iter()
            .enumerate()
            .skip(last + 1)
            .find(|(_, cue)| !ids.contains(&cue.id))
            .map(|(_, cue)| cue.id)
            .or_else(|| {
                self.cues[..first]
                    .iter()
                    .rev()
                    .find(|cue| !ids.contains(&cue.id))
                    .map(|cue| cue.id)
            });
        let removed = indices.len();
        self.cues.retain(|cue| !ids.contains(&cue.id));
        let emptied = self.cues.is_empty();
        self.bump_cue_timing_gen();
        trace!("row: deleted {removed} line(s)");

        if let Some(anchor) = new_anchor {
            self.refresh_ass_after_edit(CueTableDirty::All, cx);
            self.select_rows([anchor].into_iter().collect(), anchor, window, cx);
            self.focus_table(window, cx);
        } else {
            let start = self.current_ms();
            let end = start.saturating_add(DEFAULT_DURATION_MS);
            let id = next_cue_id(&self.cues);
            let mut cue = Cue::new(id, start, end, "");
            cue.style = if fallback_style.is_empty() {
                DEFAULT_STYLE_NAME.to_string()
            } else {
                fallback_style
            };
            self.cues.push(cue);
            self.refresh_ass_after_edit(CueTableDirty::All, cx);
            self.select_rows([id].into_iter().collect(), id, window, cx);
            self.focus_cue_editor(window, cx);
        }

        self.status = if emptied {
            "Deleted all lines".into()
        } else {
            format!("Deleted {removed} line(s)").into()
        };
        cx.notify();
    }

    pub(super) fn move_lines(&mut self, up: bool, window: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_row_ids();
        if ids.is_empty() {
            return;
        }
        let changed = if up {
            move_up(&mut self.cues, &ids)
        } else {
            move_down(&mut self.cues, &ids)
        };
        if !changed {
            return;
        }
        self.bump_cue_timing_gen();
        trace!(
            "row: moved {} line(s) {}",
            ids.len(),
            if up { "up" } else { "down" }
        );
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.focus_table(window, cx);
        self.status = format!(
            "Moved {} line(s) {}",
            ids.len(),
            if up { "up" } else { "down" }
        )
        .into();
        cx.notify();
    }

    /// Sets the start or end of every selected row to the playhead. The edit
    /// needs a video for the playhead to mean anything, matching the disabled
    /// transport buttons.
    fn set_selected_time(&mut self, start: bool, cx: &mut Context<Self>) {
        if self.player.is_none() {
            return;
        }
        let ids = self.selected_row_ids();
        if ids.is_empty() {
            return;
        }
        let now = self.current_ms();
        let mut dirty = BTreeSet::new();
        for (index, cue) in self.cues.iter_mut().enumerate() {
            if !ids.contains(&cue.id) {
                continue;
            }
            let row_changed = if start {
                set_cue_start(cue, now)
            } else {
                set_cue_end(cue, now)
            };
            if row_changed {
                dirty.insert(index);
            }
        }
        if dirty.is_empty() {
            return;
        }

        self.bump_cue_timing_gen();
        trace!(
            "time: set {} of {} line(s) to {now}ms",
            if start { "start" } else { "end" },
            ids.len()
        );
        self.refresh_ass_after_edit(CueTableDirty::from_indices(dirty), cx);
        let edge = if start { "start" } else { "end" };
        let time = format_ass_ts(now);
        self.status = if ids.len() == 1 {
            format!("Set {edge} to {time}").into()
        } else {
            format!("Set {edge} of {} lines to {time}", ids.len()).into()
        };
        cx.notify();
    }

    /// Copies the selected rows as Aegisub-compatible `Dialogue:` lines.
    pub(super) fn copy_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let lines = {
            let Some(builder) = self.ass_builder.as_ref() else {
                self.status = "Open subtitles before copying".into();
                cx.notify();
                return false;
            };
            let ids = self.selected_row_ids();
            self.cues
                .iter()
                .filter(|cue| ids.contains(&cue.id))
                .map(|cue| builder.event_line(cue, TextChoice::Both))
                .collect::<Vec<_>>()
        };
        if lines.is_empty() {
            self.status = "Select a line to copy".into();
            cx.notify();
            return false;
        }
        let count = lines.len();
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\r\n")));
        trace!("row: copied {count} line(s)");
        self.focus_table(window, cx);
        self.status = format!("Copied {count} line(s)").into();
        cx.notify();
        true
    }

    /// Copies only the selected rows' text for one cue field.
    pub(super) fn copy_cue_text(
        &mut self,
        field: CueField,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ids = self.selected_row_ids();
        let lines: Vec<String> = self
            .cues
            .iter()
            .filter(|cue| ids.contains(&cue.id))
            .map(|cue| cue.editor_text(field))
            .collect();
        if lines.is_empty() {
            self.status = "Select a line to copy".into();
            cx.notify();
            return;
        }

        let count = lines.len();
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\r\n")));
        trace!("row: copied {count} {} text line(s)", field.label());
        self.focus_table(window, cx);
        self.status = format!(
            "Copied {count} {} text line(s)",
            field.label().to_ascii_lowercase()
        )
        .into();
        cx.notify();
    }

    pub(super) fn cut_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_row_ids().is_empty() {
            return;
        }
        if self.copy_lines(window, cx) {
            self.delete_lines(window, cx);
        }
    }

    /// Pastes `Dialogue:` lines as cues, or the whole clipboard as one plain
    /// text cue. The block goes after the active row.
    pub(super) fn paste_lines(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.status = "Clipboard is empty".into();
            cx.notify();
            return;
        };
        if text.trim().is_empty() {
            self.status = "Clipboard is empty".into();
            cx.notify();
            return;
        }

        let pasted = {
            let Some(builder) = self.ass_builder.as_ref() else {
                self.status = "Open subtitles before pasting".into();
                cx.notify();
                return;
            };
            let lines: Vec<&str> = text
                .lines()
                .map(str::trim_end)
                .filter(|line| !line.trim().is_empty())
                .collect();
            let all_dialogue = !lines.is_empty()
                && lines.iter().all(|line| {
                    line.trim_start()
                        .get(..9)
                        .is_some_and(|head| head.eq_ignore_ascii_case("Dialogue:"))
                });
            let mut next_id = next_cue_id(&self.cues);
            if all_dialogue {
                let mut cues = Vec::with_capacity(lines.len());
                for line in lines {
                    if let Some(cue) = builder.parse_event_line(line, next_id) {
                        next_id = next_id.saturating_add(1).max(1);
                        cues.push(cue);
                    }
                }
                cues
            } else {
                let cursor = self.active_row_index();
                let (start, end, style) = match cursor {
                    Some(index) => {
                        let cue = &self.cues[index];
                        (cue.start_ms, cue.end_ms, cue.style.clone())
                    }
                    None => {
                        let start = self.current_ms();
                        (
                            start,
                            start.saturating_add(DEFAULT_DURATION_MS),
                            DEFAULT_STYLE_NAME.to_string(),
                        )
                    }
                };
                let mut cue = Cue::new(
                    next_id,
                    start,
                    end,
                    text.replace("\r\n", "\n")
                        .replace('\r', "\n")
                        .trim_end()
                        .to_string(),
                );
                cue.style = if style.is_empty() {
                    DEFAULT_STYLE_NAME.to_string()
                } else {
                    style
                };
                vec![cue]
            }
        };

        if pasted.is_empty() {
            self.status = "Nothing to paste".into();
            cx.notify();
            return;
        }

        let insert_at = self
            .active_row_index()
            .map(|index| index + 1)
            .unwrap_or(self.cues.len());
        let ids: BTreeSet<u64> = pasted.iter().map(|cue| cue.id).collect();
        let anchor = pasted[0].id;
        let count = pasted.len();
        self.cues.splice(insert_at..insert_at, pasted);
        self.bump_cue_timing_gen();

        trace!("row: pasted {count} line(s) at {insert_at}");
        self.refresh_ass_after_edit(CueTableDirty::All, cx);
        self.select_rows(ids, anchor, window, cx);
        self.focus_table(window, cx);
        self.status = format!("Pasted {count} line(s)").into();
        cx.notify();
    }

    pub(super) fn select_all_cues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cues.is_empty() {
            return;
        }
        let ids: BTreeSet<u64> = self.cues.iter().map(|cue| cue.id).collect();
        let anchor = self
            .anchor_id
            .filter(|id| ids.contains(id))
            .unwrap_or(self.cues[0].id);
        self.select_rows(ids, anchor, window, cx);
        self.focus_table(window, cx);
    }

    /// Moves the active row up or down without reordering it.
    pub(super) fn navigate_row(
        &mut self,
        delta: isize,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.cues.is_empty() {
            return;
        }
        let next = self
            .anchor_id
            .and_then(|id| self.cues.iter().position(|cue| cue.id == id))
            .map(|index| (index as isize + delta).clamp(0, self.cues.len() as isize - 1) as usize)
            .unwrap_or_else(|| if delta < 0 { self.cues.len() - 1 } else { 0 });
        self.focus_table(window, cx);
        self.select_row(next, modifiers, window, cx);
    }

    // -----------------------------------------------------------------------
    // Action handlers
    // -----------------------------------------------------------------------

    pub(super) fn on_insert_line_before(
        &mut self,
        _: &crate::actions::InsertLineBefore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.insert_line(false, window, cx);
    }

    pub(super) fn on_insert_line_after(
        &mut self,
        _: &crate::actions::InsertLineAfter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.insert_line(true, window, cx);
    }

    pub(super) fn on_delete_lines(
        &mut self,
        _: &crate::actions::DeleteLines,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.delete_lines(window, cx);
    }

    pub(super) fn on_move_lines_up(
        &mut self,
        _: &crate::actions::MoveLinesUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.move_lines(true, window, cx);
    }

    pub(super) fn on_move_lines_down(
        &mut self,
        _: &crate::actions::MoveLinesDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.move_lines(false, window, cx);
    }

    pub(super) fn on_copy_lines(
        &mut self,
        _: &crate::actions::CopyLines,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.copy_lines(window, cx);
    }

    pub(super) fn on_cut_lines(
        &mut self,
        _: &crate::actions::CutLines,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.cut_lines(window, cx);
    }

    pub(super) fn on_paste_lines(
        &mut self,
        _: &crate::actions::PasteLines,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.paste_lines(window, cx);
    }

    pub(super) fn on_select_all_cues(
        &mut self,
        _: &crate::actions::SelectAllCues,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.select_all_cues(window, cx);
    }

    pub(super) fn on_select_previous_row(
        &mut self,
        _: &crate::actions::SelectPreviousRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        let modifiers = window.modifiers();
        self.navigate_row(-1, modifiers, window, cx);
    }

    pub(super) fn on_select_next_row(
        &mut self,
        _: &crate::actions::SelectNextRow,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        let modifiers = window.modifiers();
        self.navigate_row(1, modifiers, window, cx);
    }

    pub(super) fn on_set_start_time(
        &mut self,
        _: &crate::actions::SetStartTime,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.set_selected_time(true, cx);
    }

    pub(super) fn on_set_end_time(
        &mut self,
        _: &crate::actions::SetEndTime,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.set_selected_time(false, cx);
    }

    pub(super) fn on_dismiss_row_menu(
        &mut self,
        _: &crate::actions::DismissRowMenu,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.row_menu.take().is_some() {
            cx.notify();
        }
    }
}

fn next_cue_id(cues: &[Cue]) -> u64 {
    cues.iter()
        .map(|cue| cue.id)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
        .max(1)
}

/// End time for a line inserted after `start`, capped by the next start.
fn clamped_end(cues: &[Cue], start: u64) -> u64 {
    let limit = cues
        .iter()
        .filter(|cue| cue.start_ms >= start)
        .map(|cue| cue.start_ms)
        .min()
        .unwrap_or(u64::MAX);
    start
        .saturating_add(DEFAULT_DURATION_MS)
        .min(limit)
        .max(start.saturating_add(MIN_DURATION_MS))
}

/// Start time for a line inserted before `end`, capped by the previous end.
fn clamped_start(cues: &[Cue], end: u64) -> u64 {
    let limit = cues
        .iter()
        .filter(|cue| cue.end_ms <= end)
        .map(|cue| cue.end_ms)
        .max()
        .unwrap_or(0);
    end.saturating_sub(DEFAULT_DURATION_MS)
        .max(limit)
        .min(end.saturating_sub(MIN_DURATION_MS))
}

fn ensure_duration(start: u64, end: u64) -> (u64, u64) {
    if end > start {
        (start, end)
    } else {
        (start, start.saturating_add(MIN_DURATION_MS))
    }
}

/// Moves a cue's start to `now`, keeping the end at or after it.
fn set_cue_start(cue: &mut Cue, now: u64) -> bool {
    if cue.start_ms == now {
        return false;
    }
    cue.start_ms = now;
    cue.end_ms = cue.end_ms.max(now);
    true
}

/// Moves a cue's end to `now`, keeping the start at or before it.
fn set_cue_end(cue: &mut Cue, now: u64) -> bool {
    if cue.end_ms == now {
        return false;
    }
    cue.end_ms = now;
    cue.start_ms = cue.start_ms.min(now);
    true
}

fn move_up(cues: &mut [Cue], selected: &BTreeSet<u64>) -> bool {
    let mut changed = false;
    for index in 1..cues.len() {
        if !selected.contains(&cues[index].id) {
            continue;
        }
        if selected.contains(&cues[index - 1].id) {
            continue;
        }
        cues.swap(index, index - 1);
        changed = true;
    }
    changed
}

fn move_down(cues: &mut [Cue], selected: &BTreeSet<u64>) -> bool {
    let mut changed = false;
    for index in (0..cues.len().saturating_sub(1)).rev() {
        if !selected.contains(&cues[index].id) {
            continue;
        }
        if selected.contains(&cues[index + 1].id) {
            continue;
        }
        cues.swap(index, index + 1);
        changed = true;
    }
    changed
}

pub(super) fn can_move_up(cues: &[Cue], selected: &BTreeSet<u64>) -> bool {
    (1..cues.len())
        .any(|index| selected.contains(&cues[index].id) && !selected.contains(&cues[index - 1].id))
}

pub(super) fn can_move_down(cues: &[Cue], selected: &BTreeSet<u64>) -> bool {
    (0..cues.len().saturating_sub(1))
        .any(|index| selected.contains(&cues[index].id) && !selected.contains(&cues[index + 1].id))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(id: u64, start_ms: u64, end_ms: u64) -> Cue {
        Cue::new(id, start_ms, end_ms, "")
    }

    fn ids(values: &[u64]) -> BTreeSet<u64> {
        values.iter().copied().collect()
    }

    #[test]
    fn a_new_document_starts_with_one_empty_line() {
        let cue = new_document_cue();
        assert_eq!(cue.id, 1);
        assert_eq!((cue.start_ms, cue.end_ms), (0, DEFAULT_DURATION_MS));
        assert!(cue.text.is_empty());
        assert!(cue.translation.is_empty());
        assert_eq!(cue.style, DEFAULT_STYLE_NAME);
    }

    #[test]
    fn moves_a_contiguous_block_up_and_down() {
        let mut cues = vec![
            cue(1, 0, 1_000),
            cue(2, 1_000, 2_000),
            cue(3, 2_000, 3_000),
            cue(4, 3_000, 4_000),
        ];
        let selected = ids(&[2, 3]);
        assert!(move_up(&mut cues, &selected));
        assert_eq!(
            cues.iter().map(|cue| cue.id).collect::<Vec<_>>(),
            vec![2, 3, 1, 4]
        );

        assert!(move_down(&mut cues, &selected));
        assert_eq!(
            cues.iter().map(|cue| cue.id).collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
    }

    #[test]
    fn moves_non_contiguous_rows_individually() {
        let mut cues = vec![
            cue(1, 0, 1_000),
            cue(2, 1_000, 2_000),
            cue(3, 2_000, 3_000),
            cue(4, 3_000, 4_000),
        ];
        assert!(move_up(&mut cues, &ids(&[2, 4])));
        assert_eq!(
            cues.iter().map(|cue| cue.id).collect::<Vec<_>>(),
            vec![2, 1, 4, 3]
        );
    }

    #[test]
    fn boundary_rows_do_not_move() {
        let mut cues = vec![cue(1, 0, 1_000), cue(2, 1_000, 2_000)];
        assert!(!move_up(&mut cues, &ids(&[1])));
        assert!(!move_down(&mut cues, &ids(&[2])));
        assert!(!can_move_up(&cues, &ids(&[1])));
        assert!(!can_move_down(&cues, &ids(&[2])));
    }

    #[test]
    fn insert_after_uses_two_seconds_capped_by_the_next_start() {
        let cues = vec![cue(1, 0, 1_000), cue(2, 2_000, 3_000)];
        assert_eq!(clamped_end(&cues, 1_000), 2_000);
        assert_eq!(clamped_end(&cues, 3_000), 5_000);

        let tight = vec![cue(1, 0, 1_000), cue(2, 1_050, 2_000)];
        assert_eq!(clamped_end(&tight, 1_000), 1_100);
    }

    #[test]
    fn insert_before_uses_two_seconds_capped_by_the_previous_end() {
        let cues = vec![cue(1, 0, 1_000), cue(2, 2_000, 3_000)];
        assert_eq!(clamped_start(&cues, 2_000), 1_000);
        assert_eq!(clamped_start(&cues, 500), 0);

        let tight = vec![cue(1, 0, 900), cue(2, 1_000, 2_000)];
        assert_eq!(clamped_start(&tight, 1_000), 900);
        assert_eq!(ensure_duration(0, 0), (0, 100));
    }

    #[test]
    fn allocates_ids_after_the_current_maximum() {
        let cues = vec![cue(3, 0, 1_000), cue(7, 1_000, 2_000)];
        assert_eq!(next_cue_id(&cues), 8);
        assert_eq!(next_cue_id(&[]), 1);
    }

    #[test]
    fn setting_start_keeps_the_end_at_or_after_it() {
        let mut cue = cue(1, 100, 1_000);
        assert!(set_cue_start(&mut cue, 400));
        assert_eq!((cue.start_ms, cue.end_ms), (400, 1_000));
        assert!(!set_cue_start(&mut cue, 400));

        assert!(set_cue_start(&mut cue, 1_500));
        assert_eq!((cue.start_ms, cue.end_ms), (1_500, 1_500));
    }

    #[test]
    fn setting_end_keeps_the_start_at_or_before_it() {
        let mut cue = cue(1, 1_000, 2_000);
        assert!(set_cue_end(&mut cue, 1_500));
        assert_eq!((cue.start_ms, cue.end_ms), (1_000, 1_500));
        assert!(!set_cue_end(&mut cue, 1_500));

        assert!(set_cue_end(&mut cue, 500));
        assert_eq!((cue.start_ms, cue.end_ms), (500, 500));
    }
}
