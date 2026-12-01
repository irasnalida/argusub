//! The Paste Lines Over dialog: copy fields from the clipboard's subtitle lines
//! onto the selected rows.
//!
//! The clipboard holds standard `Dialogue:` lines, so a copied line can be
//! applied to another one field by field. Only the fields checked in the dialog
//! change; everything else on the target line is kept.

use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::{
    Bounds, Context, IntoElement, Point, Render, SharedString, Size, TitlebarOptions, WeakEntity,
    Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, rgb,
};

use super::Editor;
use crate::editor::CueTableDirty;
use crate::{
    actions::PasteOver,
    ass::set_event_field,
    subtitles::{Cue, parse_srt_time, split_ass_prefix, split_translation, strip_ass_text},
    theme::{BG, BORDER, PANEL, TEXT, TEXT_DIM, UI_FONT},
    trace::trace,
    ui::{CaptionButtons, TitleAlignment, WindowTitleBar, checkbox, dialog_button},
};

const PANEL_W: f32 = 380.;
const PANEL_H: f32 = 512.;

/// The columns of a standard ASS `Dialogue:` line, used when the clipboard line
/// does not match the loaded file's own event format.
const STANDARD_FIELDS: [&str; 10] = [
    "Layer", "Start", "End", "Style", "Name", "MarginL", "MarginR", "MarginV", "Effect", "Text",
];

/// One field of a subtitle line that Paste Over can copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum PasteField {
    Layer = 0,
    StartTime = 1,
    EndTime = 2,
    Style = 3,
    Actor = 4,
    MarginLeft = 5,
    MarginRight = 6,
    MarginVertical = 7,
    Effect = 8,
    SourceText = 9,
    TranslationText = 10,
}

impl PasteField {
    pub(in crate::editor) const COUNT: usize = 11;

    /// Every field, in the order the dialog lists them.
    pub(in crate::editor) const ALL: [Self; Self::COUNT] = [
        Self::Layer,
        Self::StartTime,
        Self::EndTime,
        Self::Style,
        Self::Actor,
        Self::MarginLeft,
        Self::MarginRight,
        Self::MarginVertical,
        Self::Effect,
        Self::SourceText,
        Self::TranslationText,
    ];

    /// The label shown in the dialog.
    fn label(self) -> &'static str {
        match self {
            Self::Layer => "Layer",
            Self::StartTime => "Start Time",
            Self::EndTime => "End Time",
            Self::Style => "Style",
            Self::Actor => "Actor",
            Self::MarginLeft => "Margin Left",
            Self::MarginRight => "Margin Right",
            Self::MarginVertical => "Margin Vertical",
            Self::Effect => "Effect",
            Self::SourceText => "Source Text",
            Self::TranslationText => "Translation Text",
        }
    }

    /// The `[Events]` `Format:` column the field lives in.
    fn column(self) -> &'static str {
        match self {
            Self::Layer => "Layer",
            Self::StartTime => "Start",
            Self::EndTime => "End",
            Self::Style => "Style",
            Self::Actor => "Name",
            Self::MarginLeft => "MarginL",
            Self::MarginRight => "MarginR",
            Self::MarginVertical => "MarginV",
            Self::Effect => "Effect",
            Self::SourceText | Self::TranslationText => "Text",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

pub(in crate::editor) type FieldMask = [bool; PasteField::COUNT];

/// The fields checked when the dialog first opens: times, which is the common
/// retiming pass.
pub(in crate::editor) fn default_fields() -> FieldMask {
    let mut fields = [false; PasteField::COUNT];
    fields[PasteField::StartTime.index()] = true;
    fields[PasteField::EndTime.index()] = true;
    fields
}

fn text_fields() -> FieldMask {
    let mut fields = [false; PasteField::COUNT];
    fields[PasteField::SourceText.index()] = true;
    fields[PasteField::TranslationText.index()] = true;
    fields
}

/// The `Text` column split into the parts argusub edits separately.
#[derive(Clone, Debug, Default)]
struct TextParts {
    /// Leading `{...}` override blocks of the source text.
    prefix: String,
    /// Source body after the leading blocks; inline tags intact.
    body: String,
    /// Text after `BILINGUAL_SEPARATOR`.
    translation: String,
}

impl TextParts {
    fn split(raw: &str) -> Self {
        let (prefix, rest) = split_ass_prefix(raw);
        let (body, translation) = split_translation(&rest);
        Self {
            prefix,
            body,
            translation,
        }
    }
}

/// One line read from the clipboard. Values are keyed by lowercased `Format:`
/// column name; plain-text clipboard lines only have `text`.
#[derive(Clone, Debug, Default)]
pub(in crate::editor) struct SourceLine {
    values: BTreeMap<String, String>,
    text: TextParts,
}

impl SourceLine {
    fn from_values(values: BTreeMap<String, String>) -> Self {
        let text = TextParts::split(values.get("text").map(String::as_str).unwrap_or_default());
        Self { values, text }
    }

    fn get(&self, column: &str) -> Option<&str> {
        self.values
            .get(&column.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// Parses one clipboard line. A line that is not `Dialogue:` is treated as
/// plain text, which can still be pasted over the Text field.
fn parse_source_line(line: &str, event_format: &[String]) -> Option<SourceLine> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let Some(rest) = strip_prefix_ci(line, "Dialogue:") else {
        let mut values = BTreeMap::new();
        values.insert("text".to_string(), line.to_string());
        return Some(SourceLine::from_values(values));
    };

    let mut source = (!event_format.is_empty())
        .then(|| {
            parse_fields(
                rest,
                &event_format.iter().map(String::as_str).collect::<Vec<_>>(),
            )
        })
        .flatten();
    // A line copied from a file with a different `Format:` may split into the
    // right number of columns yet put something else in Start/End. Fall back to
    // the standard ten columns whenever the times do not parse.
    if !source.as_ref().is_some_and(has_times) {
        source = parse_fields(rest, &STANDARD_FIELDS);
    }
    source.filter(has_times).map(SourceLine::from_values)
}

fn parse_fields(rest: &str, names: &[&str]) -> Option<BTreeMap<String, String>> {
    if !splits_into(rest, names.len()) {
        return None;
    }
    let mut parts = rest.splitn(names.len(), ',');
    let mut values = BTreeMap::new();
    for name in names {
        let value = parts.next()?;
        let key = name.to_ascii_lowercase();
        let value = if key == "text" {
            value.to_string()
        } else {
            value.trim().to_string()
        };
        values.insert(key, value);
    }
    Some(values)
}

fn has_times(values: &BTreeMap<String, String>) -> bool {
    values
        .get("start")
        .and_then(|value| parse_srt_time(value))
        .is_some()
        && values
            .get("end")
            .and_then(|value| parse_srt_time(value))
            .is_some()
}

/// Whether `text` has at least `count` comma-separated fields.
fn splits_into(text: &str, count: usize) -> bool {
    count > 0 && text.splitn(count, ',').count() == count
}

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

/// Applies the checked fields of `source` to `cue`, returning whether anything
/// changed. Times keep the model's `end >= start` invariant.
fn apply_source(
    cue: &mut Cue,
    source: &SourceLine,
    fields: &FieldMask,
    event_format: &[String],
) -> bool {
    let mut changed = false;

    let start = if fields[PasteField::StartTime.index()] {
        source.get("start").and_then(parse_srt_time)
    } else {
        None
    };
    let end = if fields[PasteField::EndTime.index()] {
        source.get("end").and_then(parse_srt_time)
    } else {
        None
    };
    match (start, end) {
        (Some(start), Some(end)) => {
            let end = end.max(start);
            if (cue.start_ms, cue.end_ms) != (start, end) {
                cue.start_ms = start;
                cue.end_ms = end;
                changed = true;
            }
        }
        (Some(start), None) => {
            if cue.start_ms != start {
                cue.start_ms = start;
                cue.end_ms = cue.end_ms.max(start);
                changed = true;
            }
        }
        (None, Some(end)) => {
            if cue.end_ms != end {
                cue.end_ms = end;
                cue.start_ms = cue.start_ms.min(end);
                changed = true;
            }
        }
        (None, None) => {}
    }

    if fields[PasteField::Style.index()]
        && let Some(style) = source.get("style")
        && cue.style != style
    {
        cue.style = style.to_string();
        changed = true;
    }

    if fields[PasteField::SourceText.index()] {
        changed |= apply_source_text(cue, &source.text);
    }
    if fields[PasteField::TranslationText.index()] {
        changed |= apply_translation(cue, &source.text.translation);
    }

    for field in [
        PasteField::Layer,
        PasteField::Actor,
        PasteField::MarginLeft,
        PasteField::MarginRight,
        PasteField::MarginVertical,
        PasteField::Effect,
    ] {
        if fields[field.index()]
            && let Some(value) = source.get(field.column())
            && set_event_field(cue, event_format, field.column(), value)
        {
            changed = true;
        }
    }

    changed
}

/// Replaces a cue's source text, keeping leading override blocks and inline
/// tags exactly as copied. The translation is left alone.
fn apply_source_text(cue: &mut Cue, text: &TextParts) -> bool {
    match &mut cue.ass {
        Some(meta) => {
            let body = strip_ass_text(&text.body);
            let changed = cue.prefix != text.prefix
                || cue.text != body
                || meta.body != text.body
                || meta.source_dirty;
            cue.prefix = text.prefix.clone();
            cue.text = body;
            meta.body = text.body.clone();
            meta.source_dirty = false;
            changed
        }
        None => {
            // SRT cues keep their converted inline tags in `text` itself.
            let changed = cue.prefix != text.prefix || cue.text != text.body;
            cue.prefix = text.prefix.clone();
            cue.text = text.body.clone();
            changed
        }
    }
}

/// Replaces a cue's translation. An empty copied translation clears it.
fn apply_translation(cue: &mut Cue, translation: &str) -> bool {
    if cue.translation == translation {
        return false;
    }
    cue.translation = translation.to_string();
    true
}

pub(in crate::editor) struct PasteOverWindow {
    editor: WeakEntity<Editor>,
    /// The clipboard lines captured when the dialog opened.
    sources: Vec<SourceLine>,
    fields: FieldMask,
    error: Option<SharedString>,
}

impl PasteOverWindow {
    fn new(editor: WeakEntity<Editor>, sources: Vec<SourceLine>, fields: FieldMask) -> Self {
        Self {
            editor,
            sources,
            fields,
            error: None,
        }
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.upgrade() else {
            window.remove_window();
            return;
        };
        let fields = self.fields;
        let result = editor.update(cx, |editor, cx| {
            editor.paste_over(&self.sources, fields, cx)
        });
        match result {
            Ok(_) => window.remove_window(),
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }
}

impl Render for PasteOverWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().id("paste-over-fields").flex().flex_col().gap_1();
        for (index, field) in PasteField::ALL.iter().enumerate() {
            list = list.child(checkbox(
                ("paste-over-field", index),
                field.label(),
                self.fields[index],
                false,
                cx.listener(move |this, _, _, cx| {
                    this.fields[index] = !this.fields[index];
                    cx.notify();
                }),
            ));
        }

        let fields = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Please select the fields that you want to paste over:"),
            )
            .child(list);

        let mut body = div()
            .id("paste-over-body")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .child(fields);
        if let Some(error) = &self.error {
            body = body.child(
                div()
                    .text_sm()
                    .text_color(rgb(0xfca5a5))
                    .child(error.clone()),
            );
        }

        let quick = div()
            .flex()
            .gap_2()
            .child(div().flex_1().min_w(px(0.)).child(dialog_button(
                "paste-over-all",
                "All".into(),
                false,
                false,
                cx.listener(|this, _, _, cx| {
                    this.fields = [true; PasteField::COUNT];
                    cx.notify();
                }),
            )))
            .child(div().flex_1().min_w(px(0.)).child(dialog_button(
                "paste-over-none",
                "None".into(),
                false,
                false,
                cx.listener(|this, _, _, cx| {
                    this.fields = [false; PasteField::COUNT];
                    cx.notify();
                }),
            )))
            .child(div().flex_1().min_w(px(0.)).child(dialog_button(
                "paste-over-times",
                "Times".into(),
                false,
                false,
                cx.listener(|this, _, _, cx| {
                    this.fields = default_fields();
                    cx.notify();
                }),
            )))
            .child(div().flex_1().min_w(px(0.)).child(dialog_button(
                "paste-over-text",
                "Text".into(),
                false,
                false,
                cx.listener(|this, _, _, cx| {
                    this.fields = text_fields();
                    cx.notify();
                }),
            )));

        let actions = div()
            .flex()
            .justify_end()
            .gap_2()
            .child(dialog_button(
                "paste-over-cancel",
                "Cancel".into(),
                false,
                false,
                cx.listener(|_, _, window, _| window.remove_window()),
            ))
            .child(dialog_button(
                "paste-over-ok",
                "OK".into(),
                true,
                false,
                cx.listener(|this, _, window, cx| this.apply(window, cx)),
            ));

        let footer = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_3()
            .border_t_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .child(quick)
            .child(actions);

        div()
            .id("paste-over-window")
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI_FONT)
            .child(
                WindowTitleBar::new("Select Fields to Paste Over")
                    .caption_buttons(CaptionButtons::close_only())
                    .title_alignment(TitleAlignment::Start)
                    .render(window),
            )
            .child(body)
            .child(footer)
    }
}

impl Editor {
    /// Opens the modeless Paste Over dialog, focusing it if it is already up.
    pub(in crate::editor) fn open_paste_over(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_menu = None;
        if let Some(handle) = self.paste_over_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.paste_over_window = None;
        }

        let event_format = self
            .ass_builder
            .as_ref()
            .map(|builder| builder.event_format.clone())
            .unwrap_or_default();
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            self.status = "The clipboard is empty".into();
            cx.notify();
            return;
        };
        let sources: Vec<SourceLine> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| parse_source_line(line, &event_format))
            .collect();
        if sources.is_empty() {
            self.status = "The clipboard does not contain subtitle lines".into();
            cx.notify();
            return;
        }
        let source_count = sources.len();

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
                title: Some("Select Fields to Paste Over".into()),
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
        let fields = self.paste_over_fields;
        let result = cx.open_window(options, move |_window, cx| {
            cx.new(|_| PasteOverWindow::new(editor, sources, fields))
        });

        trace!("paste over: opened with {source_count} copied line(s)");
        match result {
            Ok(handle) => self.paste_over_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening the paste over dialog: {error:#}").into();
            }
        }
        cx.notify();
    }

    pub(in crate::editor) fn on_paste_over(
        &mut self,
        _: &PasteOver,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.row_menu = None;
        self.open_paste_over(window, cx);
    }

    /// Applies the checked fields from `sources` to the selected rows. One
    /// copied line fills every selected row; extra copied lines repeat the last
    /// one once the clipboard runs out.
    pub(in crate::editor) fn paste_over(
        &mut self,
        sources: &[SourceLine],
        fields: FieldMask,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.paste_over_fields = fields;
        if sources.is_empty() {
            return Err("Copy a line before pasting over".into());
        }
        if !fields.iter().any(|selected| *selected) {
            return Err("Select at least one field to paste over".into());
        }
        let ids = self.selected_row_ids();
        if ids.is_empty() {
            return Err("Select at least one line to paste over".into());
        }
        let targets: Vec<usize> = self
            .cues
            .iter()
            .enumerate()
            .filter(|(_, cue)| ids.contains(&cue.id))
            .map(|(index, _)| index)
            .collect();
        if targets.is_empty() {
            return Err("Select at least one line to paste over".into());
        }

        let event_format = self
            .ass_builder
            .as_ref()
            .map(|builder| builder.event_format.clone())
            .unwrap_or_default();
        let mut dirty = BTreeSet::new();
        for (position, index) in targets.iter().enumerate() {
            let source = &sources[position.min(sources.len() - 1)];
            if apply_source(&mut self.cues[*index], source, &fields, &event_format) {
                dirty.insert(*index);
            }
        }
        let changed = dirty.len();

        trace!(
            "paste over: {} line(s) changed from {} copied line(s)",
            changed,
            sources.len()
        );
        if changed == 0 {
            self.status = "No lines changed".into();
            cx.notify();
            return Ok(0);
        }

        if fields[PasteField::StartTime as usize] || fields[PasteField::EndTime as usize] {
            self.bump_cue_timing_gen();
        }
        self.cue_editor_stale = true;
        self.refresh_ass_after_edit(CueTableDirty::from_indices(dirty), cx);
        self.status = format!("Pasted over {changed} line(s)").into();
        cx.notify();
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: [&str; 10] = STANDARD_FIELDS;

    fn format() -> Vec<String> {
        FORMAT.iter().map(|name| (*name).to_string()).collect()
    }

    fn line(text: &str, format: &[String]) -> SourceLine {
        parse_source_line(text, format).expect("line parses")
    }

    fn mask(fields: &[PasteField]) -> FieldMask {
        let mut mask = [false; PasteField::COUNT];
        for field in fields {
            mask[field.index()] = true;
        }
        mask
    }

    #[test]
    fn reads_standard_dialogue_fields() {
        let source = line(
            "Dialogue: 2,0:00:03.50,0:00:05.25,Fancy,Bob,10,20,30,Scroll up,{\\i1}Hello, world<tr>Hola",
            &format(),
        );
        assert_eq!(source.get("layer"), Some("2"));
        assert_eq!(source.get("start"), Some("0:00:03.50"));
        assert_eq!(source.get("end"), Some("0:00:05.25"));
        assert_eq!(source.get("style"), Some("Fancy"));
        assert_eq!(source.get("name"), Some("Bob"));
        assert_eq!(source.get("marginl"), Some("10"));
        assert_eq!(source.get("marginr"), Some("20"));
        assert_eq!(source.get("marginv"), Some("30"));
        assert_eq!(source.get("effect"), Some("Scroll up"));
        assert_eq!(source.get("text"), Some("{\\i1}Hello, world<tr>Hola"));
    }

    #[test]
    fn falls_back_to_the_standard_columns() {
        let custom = vec!["Actor".to_string(), "Start".to_string(), "End".to_string()];
        let source = line(
            "Dialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Hi",
            &custom,
        );
        assert_eq!(source.get("start"), Some("0:00:01.00"));
        assert_eq!(source.get("text"), Some("Hi"));
    }

    #[test]
    fn plain_text_becomes_a_text_only_source() {
        let source = line("Just some words", &format());
        assert_eq!(source.get("text"), Some("Just some words"));
        assert_eq!(source.get("start"), None);
    }

    #[test]
    fn applies_only_the_checked_fields() {
        let source = line(
            "Dialogue: 3,0:00:05.00,0:00:06.00,NewStyle,Actor,1,2,3,Effect,New text",
            &format(),
        );
        let mut cue = Cue::new(1, 1_000, 2_000, "Old text");
        cue.style = "OldStyle".into();

        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::StartTime, PasteField::EndTime]),
            &format()
        ));
        assert_eq!((cue.start_ms, cue.end_ms), (5_000, 6_000));
        assert_eq!(cue.style, "OldStyle");
        assert_eq!(cue.text, "Old text");
    }

    #[test]
    fn source_text_keeps_the_translation() {
        let source = line(
            "Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,{\\pos(1,2)}He{\\i1}llo<tr>Hola",
            &format(),
        );
        let mut cue = Cue::new(1, 0, 1_000, "Old");
        cue.translation = "Keep me".into();
        cue.ass = Some(crate::subtitles::AssCueMeta {
            fields: vec![String::new(); 10],
            body: "Old".into(),
            source_dirty: true,
        });

        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::SourceText]),
            &format()
        ));
        assert_eq!(cue.prefix, "{\\pos(1,2)}");
        assert_eq!(cue.text, "Hello");
        assert_eq!(cue.translation, "Keep me");
        let meta = cue.ass.as_ref().unwrap();
        assert_eq!(meta.body, "He{\\i1}llo");
        assert!(!meta.source_dirty);
    }

    #[test]
    fn translation_text_keeps_the_source() {
        let source = line(
            "Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,{\\i1}Hello<tr>Hola",
            &format(),
        );
        let mut cue = Cue::new(1, 0, 1_000, "Old");
        cue.prefix = "{\\b1}".into();
        cue.ass = Some(crate::subtitles::AssCueMeta {
            fields: vec![String::new(); 10],
            body: "Old".into(),
            source_dirty: false,
        });

        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::TranslationText]),
            &format()
        ));
        assert_eq!(cue.prefix, "{\\b1}");
        assert_eq!(cue.text, "Old");
        assert_eq!(cue.translation, "Hola");
        assert_eq!(cue.ass.as_ref().unwrap().body, "Old");
    }

    #[test]
    fn translation_text_can_be_cleared() {
        let source = line(
            "Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,Hello",
            &format(),
        );
        let mut cue = Cue::new(1, 0, 1_000, "Old");
        cue.translation = "Hola".into();

        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::TranslationText]),
            &format()
        ));
        assert_eq!(cue.translation, "");
        assert_eq!(cue.text, "Old");
    }

    #[test]
    fn both_text_fields_replace_source_and_translation() {
        let source = line(
            "Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,New<tr>Nuevo",
            &format(),
        );
        let mut cue = Cue::new(1, 0, 1_000, "Old");
        cue.translation = "Viejo".into();

        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::SourceText, PasteField::TranslationText]),
            &format()
        ));
        assert_eq!(cue.text, "New");
        assert_eq!(cue.translation, "Nuevo");
    }

    #[test]
    fn srt_cues_keep_inline_tags_in_text() {
        let source = line(
            "Dialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,{\\i1}Hi",
            &format(),
        );
        let mut cue = Cue::new(1, 0, 1_000, "Old");
        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::SourceText]),
            &format()
        ));
        assert_eq!(cue.prefix, "{\\i1}");
        assert_eq!(cue.text, "Hi");
        assert_eq!(
            cue.editor_text(crate::subtitles::CueField::Source),
            "{\\i1}Hi"
        );
        assert_eq!(cue.translation, "");
        assert!(cue.ass.is_none());
    }

    #[test]
    fn materialises_ass_fields_for_srt_cues() {
        let source = line(
            "Dialogue: 4,0:00:00.00,0:00:01.00,Default,Actor,7,8,9,Fade,Hi",
            &format(),
        );
        let mut cue = Cue::new(1, 0, 1_000, "Old");
        assert!(apply_source(
            &mut cue,
            &source,
            &mask(&[
                PasteField::Layer,
                PasteField::Actor,
                PasteField::MarginLeft,
                PasteField::Effect,
            ]),
            &format()
        ));
        let meta = cue.ass.as_ref().expect("metadata created");
        assert_eq!(meta.fields[0], "4");
        assert_eq!(meta.fields[4], "Actor");
        assert_eq!(meta.fields[5], "7");
        assert_eq!(meta.fields[8], "Fade");
        assert_eq!(meta.body, "Old");
    }

    #[test]
    fn a_single_endpoint_keeps_times_valid() {
        let source = line(
            "Dialogue: 0,0:00:09.00,0:00:10.00,Default,,0,0,0,,Hi",
            &format(),
        );
        let mut cue = Cue::new(1, 1_000, 2_000, "Old");
        apply_source(
            &mut cue,
            &source,
            &mask(&[PasteField::StartTime]),
            &format(),
        );
        assert_eq!((cue.start_ms, cue.end_ms), (9_000, 9_000));

        let early = line(
            "Dialogue: 0,0:00:00.00,0:00:04.00,Default,,0,0,0,,Hi",
            &format(),
        );
        let mut cue = Cue::new(1, 5_000, 6_000, "Old");
        apply_source(&mut cue, &early, &mask(&[PasteField::EndTime]), &format());
        assert_eq!((cue.start_ms, cue.end_ms), (4_000, 4_000));

        let mut cue = Cue::new(1, 1_000, 2_000, "Old");
        apply_source(&mut cue, &early, &mask(&[PasteField::EndTime]), &format());
        assert_eq!((cue.start_ms, cue.end_ms), (1_000, 4_000));
    }

    #[test]
    fn times_button_matches_the_default_mask() {
        assert!(default_fields()[PasteField::StartTime.index()]);
        assert!(default_fields()[PasteField::EndTime.index()]);
        assert_eq!(default_fields().iter().filter(|on| **on).count(), 2);
        assert!(text_fields()[PasteField::SourceText.index()]);
        assert!(text_fields()[PasteField::TranslationText.index()]);
        assert_eq!(text_fields().iter().filter(|on| **on).count(), 2);
    }
}
