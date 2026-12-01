//! The Shift Times dialog: move cue timings by a time offset or a frame count.

use std::collections::BTreeSet;

use gpui_kit::{
    Bounds, Context, Entity, IntoElement, Point, Render, SharedString, Size, TitlebarOptions,
    WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb,
};

use super::Editor;
use crate::editor::CueTableDirty;
use crate::{
    actions::ShiftTimes,
    ass::format_ass_ts,
    subtitles::Cue,
    theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    trace::trace,
    ui::{
        CaptionButtons, NumberChanged, NumberInput, TextChanged, TextInput, TitleAlignment,
        WindowTitleBar, dialog_button, form_section, radio_option,
    },
};

const PANEL_W: f32 = 320.;
const PANEL_H: f32 = 500.;
/// Keeps frame counts far below anything that could overflow the time math.
const MAX_FRAMES: i32 = 999_999;

/// What the shift amount is measured in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShiftUnit {
    Time,
    Frames,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Forward,
    Backward,
}

/// Which rows the shift applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum Affect {
    AllRows,
    SelectedRows,
    SelectionOnward,
}

/// Which cue endpoints the shift moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum TimeEdge {
    Both,
    StartOnly,
    EndOnly,
}

/// A validated request from the dialog, applied by [`Editor::shift_times`].
#[derive(Clone, Copy, Debug)]
pub(in crate::editor) struct ShiftSettings {
    pub delta_ms: i64,
    pub affect: Affect,
    pub edges: TimeEdge,
}

pub(in crate::editor) struct ShiftTimesWindow {
    editor: WeakEntity<Editor>,
    time: Entity<TextInput>,
    frames: Entity<NumberInput>,
    unit: ShiftUnit,
    direction: Direction,
    affect: Affect,
    edges: TimeEdge,
    /// The open video's frame rate; frames are unavailable without one.
    fps: Option<f64>,
    error: Option<SharedString>,
}

impl ShiftTimesWindow {
    fn new(
        editor: WeakEntity<Editor>,
        fps: Option<f64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let time = cx.new(|cx| TextInput::new("0", window, cx));
        cx.subscribe(&time, |this, _, _: &TextChanged, cx| {
            this.error = None;
            cx.notify();
        })
        .detach();

        let frames = cx.new(|cx| NumberInput::new(0, 0, MAX_FRAMES, 1, window, cx));
        cx.subscribe(&frames, |this, _, _: &NumberChanged, cx| {
            this.error = None;
            cx.notify();
        })
        .detach();

        let me = Self {
            editor,
            time,
            frames,
            unit: ShiftUnit::Time,
            direction: Direction::Forward,
            affect: Affect::SelectedRows,
            edges: TimeEdge::Both,
            fps,
            error: None,
        };
        me.update_controls(cx);
        me
    }

    /// Enables only the field belonging to the current unit, and Frames only
    /// when a video supplies a frame rate.
    fn update_controls(&self, cx: &mut Context<Self>) {
        let time_enabled = self.unit == ShiftUnit::Time;
        let frames_enabled = self.unit == ShiftUnit::Frames && self.fps.is_some();
        self.time
            .update(cx, |input, cx| input.set_enabled(time_enabled, cx));
        self.frames
            .update(cx, |input, cx| input.set_enabled(frames_enabled, cx));
    }

    fn set_unit(&mut self, unit: ShiftUnit, cx: &mut Context<Self>) {
        if unit == ShiftUnit::Frames && self.fps.is_none() {
            return;
        }
        if self.unit != unit {
            self.unit = unit;
            self.error = None;
            self.update_controls(cx);
            cx.notify();
        }
    }

    fn set_direction(&mut self, direction: Direction, cx: &mut Context<Self>) {
        if self.direction != direction {
            self.direction = direction;
            cx.notify();
        }
    }

    fn set_affect(&mut self, affect: Affect, cx: &mut Context<Self>) {
        if self.affect != affect {
            self.affect = affect;
            cx.notify();
        }
    }

    fn set_edges(&mut self, edges: TimeEdge, cx: &mut Context<Self>) {
        if self.edges != edges {
            self.edges = edges;
            cx.notify();
        }
    }

    /// The signed offset in milliseconds, or a message for the error line.
    fn delta_ms(&self, cx: &Context<Self>) -> Result<i64, String> {
        let magnitude = match self.unit {
            ShiftUnit::Time => {
                let raw = self.time.read(cx).value();
                raw.trim()
                    .parse::<u64>()
                    .map_err(|_| "Enter the shift in milliseconds".to_string())?
            }
            ShiftUnit::Frames => {
                let frames = self
                    .frames
                    .read(cx)
                    .value()
                    .ok_or_else(|| "Enter a frame count".to_string())?;
                let fps = self
                    .fps
                    .ok_or_else(|| "Frames need an open video".to_string())?;
                if frames < 0 {
                    return Err("Enter a frame count above zero".to_string());
                }
                (f64::from(frames) * 1000.0 / fps).round() as u64
            }
        };
        let magnitude = i64::try_from(magnitude).unwrap_or(i64::MAX);
        Ok(match self.direction {
            Direction::Forward => magnitude,
            Direction::Backward => -magnitude,
        })
    }

    fn apply(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let delta_ms = match self.delta_ms(cx) {
            Ok(delta_ms) => delta_ms,
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let Some(editor) = self.editor.upgrade() else {
            return;
        };
        let settings = ShiftSettings {
            delta_ms,
            affect: self.affect,
            edges: self.edges,
        };
        // Applying keeps the dialog open so several passes can be made.
        match editor.update(cx, |editor, cx| editor.shift_times(settings, cx)) {
            Ok(_) => {
                self.error = None;
                cx.notify();
            }
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }
}

impl Render for ShiftTimesWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frames_available = self.fps.is_some();
        let time_row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(radio_option(
                ("shift-unit", 0usize),
                "Time (ms):",
                self.unit == ShiftUnit::Time,
                false,
                cx.listener(|this, _, _, cx| this.set_unit(ShiftUnit::Time, cx)),
            ))
            .child(div().flex_1().min_w(px(0.)).child(self.time.clone()));

        let frames_row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(radio_option(
                ("shift-unit", 1usize),
                "Frames:",
                self.unit == ShiftUnit::Frames,
                !frames_available,
                cx.listener(|this, _, _, cx| this.set_unit(ShiftUnit::Frames, cx)),
            ))
            .child(div().flex_1().min_w(px(0.)).child(self.frames.clone()));

        let direction = div()
            .flex()
            .items_center()
            .gap_4()
            .child(radio_option(
                ("shift-direction", 0usize),
                "Forward",
                self.direction == Direction::Forward,
                false,
                cx.listener(|this, _, _, cx| this.set_direction(Direction::Forward, cx)),
            ))
            .child(radio_option(
                ("shift-direction", 1usize),
                "Backward",
                self.direction == Direction::Backward,
                false,
                cx.listener(|this, _, _, cx| this.set_direction(Direction::Backward, cx)),
            ));

        let shift_by = form_section(
            "Shift by",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(time_row)
                .child(frames_row)
                .child(direction),
        );

        let affect = form_section(
            "Affect",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(radio_option(
                    ("shift-affect", 0usize),
                    "All rows",
                    self.affect == Affect::AllRows,
                    false,
                    cx.listener(|this, _, _, cx| this.set_affect(Affect::AllRows, cx)),
                ))
                .child(radio_option(
                    ("shift-affect", 1usize),
                    "Selected rows",
                    self.affect == Affect::SelectedRows,
                    false,
                    cx.listener(|this, _, _, cx| this.set_affect(Affect::SelectedRows, cx)),
                ))
                .child(radio_option(
                    ("shift-affect", 2usize),
                    "Selection onward",
                    self.affect == Affect::SelectionOnward,
                    false,
                    cx.listener(|this, _, _, cx| this.set_affect(Affect::SelectionOnward, cx)),
                )),
        );

        let times = form_section(
            "Times",
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(radio_option(
                    ("shift-edges", 0usize),
                    "Start and End times",
                    self.edges == TimeEdge::Both,
                    false,
                    cx.listener(|this, _, _, cx| this.set_edges(TimeEdge::Both, cx)),
                ))
                .child(radio_option(
                    ("shift-edges", 1usize),
                    "Start times only",
                    self.edges == TimeEdge::StartOnly,
                    false,
                    cx.listener(|this, _, _, cx| this.set_edges(TimeEdge::StartOnly, cx)),
                ))
                .child(radio_option(
                    ("shift-edges", 2usize),
                    "End times only",
                    self.edges == TimeEdge::EndOnly,
                    false,
                    cx.listener(|this, _, _, cx| this.set_edges(TimeEdge::EndOnly, cx)),
                )),
        );

        let mut body = div()
            .id("shift-times-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .child(shift_by)
            .child(affect)
            .child(times);

        if !frames_available {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Frames are available once a video is open."),
            );
        }
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xfca5a5))
                    .child(error.clone()),
            );
        }

        let footer = div()
            .h(px(44.))
            .flex_none()
            .flex()
            .items_center()
            .justify_end()
            .gap_2()
            .px_4()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(dialog_button(
                "shift-times-close",
                "Close".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ))
            .child(dialog_button(
                "shift-times-apply",
                "Apply".into(),
                true,
                false,
                cx.listener(|this, _, window, cx| this.apply(window, cx)),
            ));

        div()
            .id("shift-times-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Shift Times")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(body)
            .child(footer)
    }
}

impl Editor {
    /// Opens the modeless Shift Times dialog, focusing it if it is already up.
    pub(in crate::editor) fn open_shift_times(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.shift_times_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                self.open_menu = None;
                return;
            }
            self.shift_times_window = None;
        }

        let fps = self
            .player
            .as_ref()
            .map(|player| player.fps())
            .filter(|fps| *fps > 0.0);

        let parent_bounds = window.bounds();
        let x = f32::from(parent_bounds.origin.x)
            + (f32::from(parent_bounds.size.width) - PANEL_W) / 2.0;
        let y = f32::from(parent_bounds.origin.y)
            + (f32::from(parent_bounds.size.height) - PANEL_H) / 2.0;
        let bounds = Bounds {
            origin: Point {
                x: px(x.max(0.0)),
                y: px(y.max(0.0)),
            },
            size: Size {
                width: px(PANEL_W),
                height: px(PANEL_H),
            },
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Shift Times".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            focus: true,
            show: true,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };

        let editor = cx.weak_entity();
        let result = cx.open_window(options, move |window, cx| {
            cx.new(|cx| ShiftTimesWindow::new(editor, fps, window, cx))
        });

        self.open_menu = None;
        match result {
            Ok(handle) => self.shift_times_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening the shift times dialog: {error:#}").into();
            }
        }
        cx.notify();
    }

    pub(in crate::editor) fn on_shift_times(
        &mut self,
        _: &ShiftTimes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.open_shift_times(window, cx);
    }

    /// Applies a validated shift, returning how many rows changed.
    pub(in crate::editor) fn shift_times(
        &mut self,
        settings: ShiftSettings,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        let targets = self.shift_target_ids(settings.affect);
        if targets.is_empty() {
            return Err("Select at least one line to shift".into());
        }
        let dirty = shift_cue_times(&mut self.cues, &targets, settings.edges, settings.delta_ms);
        let changed = dirty.len();
        if changed == 0 {
            self.status = "No line times changed".into();
            cx.notify();
            return Ok(0);
        }

        self.bump_cue_timing_gen();
        self.refresh_ass_after_edit(CueTableDirty::from_indices(dirty), cx);
        let sign = if settings.delta_ms < 0 { "-" } else { "+" };
        let magnitude = settings.delta_ms.unsigned_abs();
        self.status = format!(
            "Shifted {changed} line(s) by {sign}{}",
            format_ass_ts(magnitude)
        )
        .into();
        trace!("shift times: {changed} line(s) by {sign}{}ms", magnitude);
        cx.notify();
        Ok(changed)
    }

    /// The cue IDs the chosen affect option covers.
    fn shift_target_ids(&self, affect: Affect) -> BTreeSet<u64> {
        match affect {
            Affect::AllRows => self.cues.iter().map(|cue| cue.id).collect(),
            Affect::SelectedRows => self.selected_row_ids(),
            Affect::SelectionOnward => {
                let selected = self.selected_row_ids();
                match self.cues.iter().position(|cue| selected.contains(&cue.id)) {
                    Some(first) => self.cues[first..].iter().map(|cue| cue.id).collect(),
                    None => BTreeSet::new(),
                }
            }
        }
    }
}

/// Moves the requested endpoints of every target cue, returning the indices
/// that actually changed. Times clamp at zero; the untouched endpoint is left
/// alone, as Aegisub does.
fn shift_cue_times(
    cues: &mut [Cue],
    targets: &BTreeSet<u64>,
    edges: TimeEdge,
    delta_ms: i64,
) -> BTreeSet<usize> {
    let mut dirty = BTreeSet::new();
    for (index, cue) in cues.iter_mut().enumerate() {
        if !targets.contains(&cue.id) {
            continue;
        }
        let before = (cue.start_ms, cue.end_ms);
        if matches!(edges, TimeEdge::Both | TimeEdge::StartOnly) {
            cue.start_ms = shifted(cue.start_ms, delta_ms);
        }
        if matches!(edges, TimeEdge::Both | TimeEdge::EndOnly) {
            cue.end_ms = shifted(cue.end_ms, delta_ms);
        }
        if (cue.start_ms, cue.end_ms) != before {
            dirty.insert(index);
        }
    }
    dirty
}

fn shifted(ms: u64, delta_ms: i64) -> u64 {
    if delta_ms >= 0 {
        ms.saturating_add(delta_ms as u64)
    } else {
        ms.saturating_sub(delta_ms.unsigned_abs())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(id: u64, start_ms: u64, end_ms: u64) -> Cue {
        Cue::new(id, start_ms, end_ms, "")
    }

    fn targets(values: &[u64]) -> BTreeSet<u64> {
        values.iter().copied().collect()
    }

    #[test]
    fn formats_shift_amounts() {
        assert_eq!(format_ass_ts(13_260), "0:00:13.26");
    }

    #[test]
    fn shifts_both_endpoints_forward_and_backward() {
        let mut cues = vec![cue(1, 1_000, 2_000), cue(2, 4_000, 5_000)];
        assert_eq!(
            shift_cue_times(&mut cues, &targets(&[1]), TimeEdge::Both, 13_260),
            [0].into_iter().collect()
        );
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (14_260, 15_260));
        assert_eq!((cues[1].start_ms, cues[1].end_ms), (4_000, 5_000));

        assert_eq!(
            shift_cue_times(&mut cues, &targets(&[1]), TimeEdge::Both, -13_260),
            [0].into_iter().collect()
        );
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1_000, 2_000));
    }

    #[test]
    fn shifts_only_the_requested_endpoint() {
        let mut cues = vec![cue(1, 1_000, 2_000)];
        shift_cue_times(&mut cues, &targets(&[1]), TimeEdge::StartOnly, 500);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1_500, 2_000));

        shift_cue_times(&mut cues, &targets(&[1]), TimeEdge::EndOnly, -1_500);
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1_500, 500));
    }

    #[test]
    fn backward_shifts_clamp_at_zero() {
        let mut cues = vec![cue(1, 100, 900)];
        assert_eq!(
            shift_cue_times(&mut cues, &targets(&[1]), TimeEdge::Both, -5_000),
            [0].into_iter().collect()
        );
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (0, 0));
    }

    #[test]
    fn leaves_unselected_rows_untouched() {
        let mut cues = vec![cue(1, 1_000, 2_000), cue(2, 4_000, 5_000)];
        assert_eq!(
            shift_cue_times(&mut cues, &targets(&[2]), TimeEdge::Both, 500),
            [1].into_iter().collect()
        );
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1_000, 2_000));
        assert_eq!((cues[1].start_ms, cues[1].end_ms), (4_500, 5_500));
    }

    #[test]
    fn a_zero_shift_changes_nothing() {
        let mut cues = vec![cue(1, 1_000, 2_000)];
        assert_eq!(
            shift_cue_times(&mut cues, &targets(&[1]), TimeEdge::Both, 0),
            BTreeSet::new()
        );
        assert_eq!((cues[0].start_ms, cues[0].end_ms), (1_000, 2_000));
    }
}
