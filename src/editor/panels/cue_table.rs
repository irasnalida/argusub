//! The cue table: a virtualized list of the loaded subtitles.

use std::{cell::Cell, collections::BTreeSet, ops::Range};

use gpui_kit::{
    Context, FocusHandle, IntoElement, Modifiers, MouseButton, MouseDownEvent, Render,
    SharedString, WeakEntity, Window, anchored, div, prelude::*, px, rgb, uniform_list,
};

use crate::{
    ass::format_ass_ts,
    subtitles::{Cue, CueField},
    theme::*,
    trace::trace,
    ui::{context_item, context_separator},
};

use super::{
    Editor,
    rows::{can_move_down, can_move_up},
};

// Cue table columns. Shared by the header and the rows so they stay aligned.
const COL_INDEX_W: f32 = 36.;
const COL_START_W: f32 = 96.;
const COL_END_W: f32 = 96.;
const COL_STYLE_W: f32 = 64.;
const COL_CPS_W: f32 = 32.;

const HEADER_FONT_SIZE: f32 = 11.;
const HEADER_H: f32 = 24.;
const ROW_H: f32 = 28.;
const ROW_FONT_SIZE: f32 = 13.;

/// Which rows of `CueTableView` need to be re-formatted on the next sync.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::editor) enum CueTableDirty {
    #[default]
    Clean,
    /// Only the listed cue indices changed in place (length and IDs unchanged).
    Indices(BTreeSet<usize>),
    /// Cues were inserted, deleted, reordered, or replaced; rebuild the cache.
    All,
}

impl CueTableDirty {
    pub fn index(index: usize) -> Self {
        let mut set = BTreeSet::new();
        set.insert(index);
        Self::Indices(set)
    }

    pub fn from_indices(indices: BTreeSet<usize>) -> Self {
        if indices.is_empty() {
            Self::Clean
        } else {
            Self::Indices(indices)
        }
    }

    pub fn is_clean(&self) -> bool {
        matches!(self, Self::Clean)
    }

    pub fn merge(&mut self, other: Self) {
        match (&mut *self, other) {
            (_, Self::Clean) | (Self::All, _) => {}
            (_, Self::All) => *self = Self::All,
            (Self::Clean, other) => *self = other,
            (Self::Indices(existing), Self::Indices(more)) => existing.extend(more),
        }
    }
}

/// Pre-formatted display fields for one row in the cue table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::editor) struct CueTableRow {
    pub id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    pub start_ts: SharedString,
    pub end_ts: SharedString,
    pub style: SharedString,
    pub cps: SharedString,
    pub source: SharedString,
    pub translation: SharedString,
}

impl CueTableRow {
    pub fn from_cue(cue: &Cue) -> Self {
        let source = cue
            .editor_text(CueField::Source)
            .replace('\r', "\\r")
            .replace('\n', "\\n");
        let translation = cue.translation.replace('\r', "\\r").replace('\n', "\\n");
        let cps = cue
            .cps()
            .map(|cps| SharedString::from(cps.to_string()))
            .unwrap_or_else(|| SharedString::from("—"));
        Self {
            id: cue.id,
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            start_ts: SharedString::from(format_ass_ts(cue.start_ms)),
            end_ts: SharedString::from(format_ass_ts(cue.end_ms)),
            style: SharedString::from(cue.style.clone()),
            cps,
            source: SharedString::from(source),
            translation: SharedString::from(translation),
        }
    }
}

/// Playhead interval `[lo, hi)` across which the currently visible rows keep
/// the exact same active highlighting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ValidWindow {
    lo: u64,
    hi: Option<u64>,
}

impl ValidWindow {
    const fn always() -> Self {
        Self { lo: 0, hi: None }
    }

    fn contains(self, ms: u64) -> bool {
        ms >= self.lo && self.hi.is_none_or(|hi| ms < hi)
    }
}

/// Computes the maximal playhead interval around `ms` that crosses no
/// `start_ms` or `end_ms` boundary of any visible row.
fn visibility_window(rows: &[CueTableRow], ms: u64) -> ValidWindow {
    let mut lo = 0u64;
    let mut hi: Option<u64> = None;
    for row in rows {
        if row.start_ms >= row.end_ms {
            continue;
        }
        for boundary in [row.start_ms, row.end_ms] {
            if boundary <= ms {
                lo = lo.max(boundary);
            } else {
                hi = Some(hi.map_or(boundary, |prev| prev.min(boundary)));
            }
        }
    }
    ValidWindow { lo, hi }
}

fn sync_rows_cache(rows: &mut Vec<CueTableRow>, cues: &[Cue], dirty: CueTableDirty) {
    let _bench = crate::bench::timer(crate::bench::Stat::CueTableSyncTime);
    match dirty {
        CueTableDirty::Clean => {}
        CueTableDirty::Indices(indices)
            if rows.len() == cues.len()
                && indices
                    .iter()
                    .all(|&idx| cues.get(idx).is_some_and(|cue| rows[idx].id == cue.id)) =>
        {
            let formatted = indices.len() as u64;
            for idx in indices {
                rows[idx] = CueTableRow::from_cue(&cues[idx]);
            }
            crate::bench::add(crate::bench::Stat::CueTableRowsFormatted, formatted);
        }
        CueTableDirty::Indices(_) | CueTableDirty::All => {
            *rows = cues.iter().map(CueTableRow::from_cue).collect();
            crate::bench::add(crate::bench::Stat::CueTableRowsFormatted, rows.len() as u64);
        }
    }
}

/// The virtualized cue table view. Highlights every visible row active at the
/// current playhead and skips rebuilds while the playhead remains inside the
/// viewport's active-boundary window.
pub(in crate::editor) struct CueTableView {
    editor: WeakEntity<Editor>,
    table_focus: FocusHandle,
    rows: Vec<CueTableRow>,
    selected_ids: BTreeSet<u64>,
    playhead_ms: u64,
    valid_window: Cell<Option<ValidWindow>>,
    height: f32,
}

impl CueTableView {
    pub fn new(editor: WeakEntity<Editor>, table_focus: FocusHandle) -> Self {
        Self {
            editor,
            table_focus,
            rows: Vec::new(),
            selected_ids: BTreeSet::new(),
            playhead_ms: 0,
            valid_window: Cell::new(None),
            height: TABLE_H,
        }
    }

    /// Updates the playhead timestamp, notifying the table only when a visible
    /// row enters or leaves active playback range.
    pub fn set_playhead_ms(&mut self, ms: u64, cx: &mut Context<Self>) -> bool {
        if self.playhead_ms == ms {
            return false;
        }
        self.playhead_ms = ms;
        if self
            .valid_window
            .get()
            .is_some_and(|window| window.contains(ms))
        {
            return false;
        }
        crate::bench::count(crate::bench::Stat::ActiveCueNotify);
        cx.notify();
        true
    }
}

impl Render for CueTableView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _bench = crate::bench::timer(crate::bench::Stat::CueTableRenderTime);
        crate::bench::count(crate::bench::Stat::CueTableRender);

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

        let body = if self.rows.is_empty() {
            self.valid_window.set(Some(ValidWindow::always()));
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
                self.rows.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    let _bench = crate::bench::timer(crate::bench::Stat::CueTableRowsTime);
                    crate::bench::add(crate::bench::Stat::RowsRendered, range.len() as u64);
                    let ms = this.playhead_ms;
                    this.valid_window
                        .set(Some(visibility_window(&this.rows[range.clone()], ms)));
                    range
                        .map(|index| {
                            let row = &this.rows[index];
                            let is_selected = this.selected_ids.contains(&row.id);
                            let is_active = row.start_ms <= ms && ms < row.end_ms;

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
                                        window.focus(&this.table_focus, cx);
                                        let modifiers = event.modifiers;
                                        let double_click = event.click_count >= 2;
                                        let _ = this.editor.update(cx, |editor, cx| {
                                            editor.row_menu = None;
                                            editor.dismiss_cue_menu(cx);
                                            if double_click {
                                                editor.select_row(
                                                    index,
                                                    Modifiers::default(),
                                                    window,
                                                    cx,
                                                );
                                                editor.seek_to_cue(index);
                                            } else {
                                                editor.select_row(index, modifiers, window, cx);
                                            }
                                        });
                                    }),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(
                                        move |this, _event: &MouseDownEvent, window, cx| {
                                            window.focus(&this.table_focus, cx);
                                            let _ = this.editor.update(cx, |editor, cx| {
                                                editor.dismiss_cue_menu(cx);
                                                let Some(id) =
                                                    editor.cues.get(index).map(|cue| cue.id)
                                                else {
                                                    return;
                                                };
                                                if !editor.selected_ids.contains(&id) {
                                                    editor.selected_ids.clear();
                                                    editor.selected_ids.insert(id);
                                                    editor.anchor_id = Some(id);
                                                    editor.anchor_index.set(Some(index));
                                                    editor.cue_editor_loaded = None;
                                                    editor.load_cue_editor(window, cx);
                                                    editor.sync_playhead(cx);
                                                }
                                                cx.notify();
                                            });
                                        },
                                    ),
                                )
                                .child(cell(
                                    COL_INDEX_W,
                                    SharedString::from((index + 1).to_string()),
                                ))
                                .child(
                                    cell(COL_START_W, row.start_ts.clone()).font_family(TAG_FONT),
                                )
                                .child(cell(COL_END_W, row.end_ts.clone()).font_family(TAG_FONT))
                                .child(
                                    cell(COL_STYLE_W, row.style.clone())
                                        .overflow_hidden()
                                        .whitespace_nowrap(),
                                )
                                .child(
                                    cell(COL_CPS_W, row.cps.clone())
                                        .text_left()
                                        .font_family(TAG_FONT),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(row.source.clone()),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(row.translation.clone()),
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
                    let position = event.position;
                    let _ = this.editor.update(cx, |editor, cx| {
                        editor.dismiss_cue_menu(cx);
                        editor.row_menu = Some(position);
                        cx.notify();
                    });
                }),
            )
            .w_full()
            .h(px(self.height))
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
}

impl Editor {
    pub(in crate::editor) fn sync_cue_table(&mut self, height: f32, cx: &mut Context<Self>) {
        let dirty = std::mem::take(&mut self.cue_table_dirty);
        let height_bits = height.to_bits();
        let height_changed = self.last_table_height_bits.get() != height_bits;
        let selection_changed = *self.last_table_selected.borrow() != self.selected_ids;
        if dirty.is_clean() && !height_changed && !selection_changed {
            return;
        }
        self.last_table_height_bits.set(height_bits);
        let next_selected = selection_changed.then(|| {
            let cloned = self.selected_ids.clone();
            *self.last_table_selected.borrow_mut() = cloned.clone();
            cloned
        });
        let cues = &self.cues;
        let playhead_ms = self.current_ms();
        self.cue_table_view.update(cx, |table, cx| {
            sync_rows_cache(&mut table.rows, cues, dirty);
            table.playhead_ms = playhead_ms;
            table.valid_window.set(None);
            if let Some(selected_ids) = next_selected {
                table.selected_ids = selected_ids;
            }
            table.height = height;
            cx.notify();
        });
    }

    pub(in crate::editor) fn cue_table(
        &mut self,
        height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.sync_cue_table(height, cx);
        self.cue_table_view.clone()
    }

    pub(in crate::editor) fn select_row(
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
        let anchor = self.anchor_cue_index();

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
                self.anchor_index.set(Some(index));
            }
        } else if additive {
            if !self.selected_ids.remove(&id) {
                self.selected_ids.insert(id);
            }
            self.anchor_id = Some(id);
            self.anchor_index.set(Some(index));
        } else {
            self.selected_ids.clear();
            self.selected_ids.insert(id);
            self.anchor_id = Some(id);
            self.anchor_index.set(Some(index));
        }

        self.load_cue_editor(window, cx);
        self.sync_playhead(cx);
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
    pub(in crate::editor) fn row_context_menu(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                ("cue-menu-copy-source", 10),
                "Copy Source Text",
                "",
                has_selection,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.copy_cue_text(CueField::Source, window, cx);
                }),
            ))
            .child(context_item(
                ("cue-menu-copy-translation", 11),
                "Copy Translation Text",
                "",
                has_selection,
                cx.listener(|this, _, window, cx| {
                    this.row_menu = None;
                    this.copy_cue_text(CueField::Translation, window, cx);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cues() -> Vec<Cue> {
        vec![
            Cue::new(10, 0, 1_000, "first"),
            Cue::new(20, 1_000, 2_000, "second"),
            Cue::new(30, 2_000, 3_000, "third"),
        ]
    }

    #[test]
    fn dirty_state_merges_clean_indices_and_all() {
        let mut dirty = CueTableDirty::Clean;
        dirty.merge(CueTableDirty::Clean);
        assert_eq!(dirty, CueTableDirty::Clean);

        dirty.merge(CueTableDirty::index(2));
        dirty.merge(CueTableDirty::index(5));
        assert_eq!(dirty, CueTableDirty::Indices([2, 5].into_iter().collect()));

        dirty.merge(CueTableDirty::Clean);
        assert_eq!(dirty, CueTableDirty::Indices([2, 5].into_iter().collect()));

        dirty.merge(CueTableDirty::All);
        assert_eq!(dirty, CueTableDirty::All);

        dirty.merge(CueTableDirty::index(0));
        assert_eq!(dirty, CueTableDirty::All);
    }

    #[test]
    fn sync_rows_cache_updates_only_dirty_indices_when_layout_matches() {
        let mut cues = sample_cues();
        let mut rows = Vec::new();
        sync_rows_cache(&mut rows, &cues, CueTableDirty::All);
        assert_eq!(rows.len(), 3);

        let untouched_before = rows[0].clone();
        cues[1].translation = "edited".into();
        sync_rows_cache(&mut rows, &cues, CueTableDirty::index(1));

        assert_eq!(rows[0], untouched_before);
        assert_eq!(rows[1].translation.as_ref(), "edited");
        assert_eq!(rows[2].source.as_ref(), "third");
    }

    #[test]
    fn sync_rows_cache_falls_back_to_full_rebuild_on_len_or_id_mismatch() {
        let mut cues = sample_cues();
        let mut rows = Vec::new();
        sync_rows_cache(&mut rows, &cues, CueTableDirty::All);

        // Reordering changes row IDs at the dirty index without changing length.
        cues.swap(0, 1);
        sync_rows_cache(&mut rows, &cues, CueTableDirty::index(0));
        assert_eq!(rows[0].id, 20);
        assert_eq!(rows[1].id, 10);
        assert_eq!(rows[2].id, 30);

        // Length change also forces a rebuild even if `Indices` was passed.
        cues.push(Cue::new(40, 3_000, 4_000, "fourth"));
        sync_rows_cache(&mut rows, &cues, CueTableDirty::index(3));
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[3].id, 40);
    }

    #[test]
    fn visibility_window_tracks_visible_boundaries_including_overlaps() {
        let cues = [
            Cue::new(1, 0, 2_000, "first"),
            Cue::new(2, 2_000, 4_000, "second"),
            Cue::new(3, 500, 10_000, "eof song scrolled in"),
            Cue::new(4, 3_000, 3_000, "zero-duration"),
        ];
        let rows: Vec<CueTableRow> = cues.iter().map(CueTableRow::from_cue).collect();

        // At t = 0, row 0 is active and the next transition is row 2 starting at 500.
        let w0 = visibility_window(&rows, 0);
        assert_eq!(
            w0,
            ValidWindow {
                lo: 0,
                hi: Some(500)
            }
        );
        assert!(w0.contains(0));
        assert!(w0.contains(499));
        assert!(!w0.contains(500));

        // At t = 1500, both row 0 and row 2 are active until t = 2000.
        let w1 = visibility_window(&rows, 1_500);
        assert_eq!(
            w1,
            ValidWindow {
                lo: 500,
                hi: Some(2_000),
            }
        );
        assert!(!w1.contains(499));
        assert!(w1.contains(500));
        assert!(w1.contains(1_999));
        assert!(!w1.contains(2_000));

        // Zero-duration row 4 (3000..3000) never adds a spurious boundary at 3000.
        let w2 = visibility_window(&rows, 2_500);
        assert_eq!(
            w2,
            ValidWindow {
                lo: 2_000,
                hi: Some(4_000),
            }
        );

        // Past the last visible boundary, window remains open-ended on the right.
        let w_end = visibility_window(&rows, 10_000);
        assert_eq!(
            w_end,
            ValidWindow {
                lo: 10_000,
                hi: None,
            }
        );
        assert!(!w_end.contains(9_999));
        assert!(w_end.contains(10_000));
        assert!(w_end.contains(u64::MAX));
    }
}
