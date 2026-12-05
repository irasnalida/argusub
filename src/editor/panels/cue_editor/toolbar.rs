//! The styling controls above the cue editor: inline toggles, the cue's style,
//! and the Edit button that opens the style editor.
//!
//! Inline controls write ASS override tags into the cue text, the same way
//! Aegisub's edit-box buttons do. The tag state at the cursor is read back from
//! the script style plus every `{...}` block up to the cursor, including the
//! block the cursor sits in, so a button reflects what is actually rendered at
//! that point. With the cursor inside a block, the buttons rewrite that block's
//! tag instead of splicing a new block into it.

use std::{collections::BTreeSet, ops::Range, sync::OnceLock};

use gpui_kit::base::input::EditorState;
use gpui_kit::{
    App, Context, Entity, FontWeight, IntoElement, MouseButton, MouseDownEvent, SharedString,
    Window, div, prelude::*, px, rgb, rgba,
};

use crate::{
    ass::{AssColor, AssStyle, AssStyleSet, standard_format},
    subtitles::{Cue, CueField},
    theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TEXT, TEXT_DIM},
    trace::trace,
    ui::DropdownChanged,
};

use super::Editor;
use crate::editor::CueTableDirty;
#[cfg(test)]
use crate::editor::dialogs::color_picker::hex_includes_alpha;
use crate::editor::dialogs::color_picker::{ColorPickerCallbacks, open_color_picker};
use crate::editor::dialogs::style_editor::{StyleEditorOwner, open_style_editor};
use crate::editor::dialogs::style_manager::{StyleTarget, edit_current_style, tool_button};
use crate::editor::tools::cue_tags::{
    insert_tags, override_block_at, replace_block, tag_name, tag_spans,
};

/// Height of one control row. The block is two rows tall.
const ROW_H: f32 = 28.;

/// Cached values last pushed to (or emitted by) `Editor::cue_style_dropdown`,
/// kept on `Editor` so `Editor::render` never calls `dropdown.read(cx)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) struct CueStyleDropdownState {
    pub selected: Option<usize>,
    pub enabled: bool,
}

impl Default for CueStyleDropdownState {
    fn default() -> Self {
        Self {
            selected: None,
            enabled: true,
        }
    }
}

impl CueStyleDropdownState {
    fn with_user_selection(self, selected: Option<usize>) -> Self {
        Self { selected, ..self }
    }

    fn sync_target(self, next: Self) -> Option<Self> {
        (self != next).then_some(next)
    }
}

/// The inline toggles, in toolbar order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum InlineStyle {
    Bold,
    Italic,
    Underline,
    Strikeout,
}

impl InlineStyle {
    fn label(self) -> &'static str {
        match self {
            Self::Bold => "B",
            Self::Italic => "I",
            Self::Underline => "U",
            Self::Strikeout => "S",
        }
    }

    /// The ASS override tag name, without the leading backslash.
    fn tag(self) -> &'static str {
        match self {
            Self::Bold => "b",
            Self::Italic => "i",
            Self::Underline => "u",
            Self::Strikeout => "s",
        }
    }
}

/// The style-derived defaults a line starts from, before any overrides.
#[derive(Clone, Copy, Debug)]
struct StyleBase {
    flags: [bool; 4],
}

/// The effective inline state at a byte offset in the cue text.
#[derive(Clone, Copy, Debug)]
pub(in crate::editor) struct OverrideState {
    base: StyleBase,
    flags: [bool; 4],
    /// Primary, secondary, outline and shadow, alpha included.
    colors: [AssColor; 4],
    /// One of these fields had an override tag before the cursor.
    overrides: [bool; 4],
}

impl OverrideState {
    pub(in crate::editor) fn new(style: Option<&AssStyle>) -> Self {
        static DEFAULT: OnceLock<AssStyle> = OnceLock::new();
        let style = style
            .unwrap_or_else(|| DEFAULT.get_or_init(|| AssStyle::new_default(&standard_format())));
        let colors = [
            style.primary_color(),
            style.secondary_color(),
            style.outline_color(),
            style.back_color(),
        ];
        let base = StyleBase {
            flags: [
                style.bold(),
                style.italic(),
                style.underline(),
                style.strikeout(),
            ],
        };
        Self {
            base,
            flags: base.flags,
            colors,
            overrides: [false; 4],
        }
    }

    fn enabled(&self, style: InlineStyle) -> bool {
        self.flags[style_index(style)]
    }

    fn color(&self, field: usize) -> AssColor {
        self.colors[field]
    }

    fn overridden(&self, field: usize) -> bool {
        self.overrides[field]
    }

    /// Applies every override block in `text`.
    fn apply(&mut self, text: &str) {
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after = &rest[open + 1..];
            let Some(close) = after.find('}') else {
                break;
            };
            self.apply_block(&after[..close]);
            rest = &after[close + 1..];
        }
    }

    /// Applies the overrides in `text` that start before `upto`.
    fn apply_before(&mut self, text: &str, upto: usize) {
        let mut upto = upto.min(text.len());
        while upto > 0 && !text.is_char_boundary(upto) {
            upto -= 1;
        }
        self.apply(&text[..upto]);
    }

    /// Applies every block before `offset`, plus the block the offset is
    /// inside. A cursor in the middle of `{\1c...}` sees that colour.
    fn apply_through(&mut self, text: &str, offset: usize) {
        let upto = override_block_at(text, offset).map_or(offset, |block| block.end + 1);
        self.apply_before(text, upto);
    }

    fn apply_block(&mut self, block: &str) {
        let mut rest = block;
        while let Some(position) = rest.find('\\') {
            let token = &rest[position + 1..];
            let end = token.find('\\').unwrap_or(token.len());
            self.apply_tag(&token[..end]);
            rest = &token[end..];
        }
    }

    fn apply_tag(&mut self, token: &str) {
        let bytes = token.as_bytes();
        let Some(&first) = bytes.first() else {
            return;
        };
        match first {
            b'1' | b'2' | b'3' | b'4' => {
                let field = (first - b'1') as usize;
                match bytes.get(1) {
                    Some(b'c') => self.set_color(field, &token[2..]),
                    Some(b'a') => self.set_alpha(field, &token[2..]),
                    _ => {}
                }
            }
            b'c' => self.set_color(0, &token[1..]),
            b'b' | b'i' | b'u' | b's' => self.set_flag(first, &token[1..]),
            b'a' if token.starts_with("alpha") => {
                if let Some(alpha) = parse_alpha(&token[5..]) {
                    for (field, color) in self.colors.iter_mut().enumerate() {
                        color.a = alpha;
                        self.overrides[field] = true;
                    }
                }
            }
            _ => {}
        }
    }

    fn set_flag(&mut self, tag: u8, value: &str) {
        // A bare tag (`\b`) resets the flag to the style's value.
        let base = match tag {
            b'b' => self.base.flags[0],
            b'i' => self.base.flags[1],
            b'u' => self.base.flags[2],
            _ => self.base.flags[3],
        };
        let value = value.trim();
        let enabled = if value.is_empty() {
            base
        } else {
            match value.parse::<i32>() {
                Ok(number) => number != 0,
                Err(_) => return,
            }
        };
        self.flags[flag_index(tag)] = enabled;
    }

    fn set_color(&mut self, field: usize, value: &str) {
        if let Some(color) = AssColor::parse(value) {
            self.colors[field] = AssColor {
                a: self.colors[field].a,
                ..color
            };
            self.overrides[field] = true;
        }
    }

    fn set_alpha(&mut self, field: usize, value: &str) {
        if let Some(alpha) = parse_alpha(value) {
            self.colors[field].a = alpha;
            self.overrides[field] = true;
        }
    }
}

fn style_index(style: InlineStyle) -> usize {
    match style {
        InlineStyle::Bold => 0,
        InlineStyle::Italic => 1,
        InlineStyle::Underline => 2,
        InlineStyle::Strikeout => 3,
    }
}

fn flag_index(tag: u8) -> usize {
    match tag {
        b'b' => 0,
        b'i' => 1,
        b'u' => 2,
        _ => 3,
    }
}

fn parse_alpha(value: &str) -> Option<u8> {
    let value = value.trim();
    let hex = value
        .strip_prefix("&H")
        .or_else(|| value.strip_prefix("&h"))
        .unwrap_or(value);
    let hex = hex.strip_suffix('&').unwrap_or(hex);
    if hex.is_empty()
        || hex.len() > 2
        || !hex.chars().all(|character| character.is_ascii_hexdigit())
    {
        return None;
    }
    u8::from_str_radix(hex, 16).ok()
}

/// Wraps the selection in a toggle tag pair, or inserts a single tag at the
/// cursor when there is no selection.
fn toggle_tags(
    text: &str,
    range: Range<usize>,
    style: InlineStyle,
    active: bool,
) -> (String, Range<usize>) {
    let tag = style.tag();
    let (on, off) = if active { ("0", "1") } else { ("1", "0") };
    let open = format!("{{\\{tag}{on}}}");
    let close = format!("{{\\{tag}{off}}}");
    insert_tags(text, range, &open, &close)
}

/// The colour and (when it differs from `effective_alpha`) alpha override block for `field`.
fn color_override_tag(field: usize, color: AssColor, effective_alpha: u8) -> String {
    let number = field + 1;
    let mut tag = format!("\\{number}c{}", color.to_override_color());
    if color.a != effective_alpha {
        tag.push_str(&format!("\\{number}a{}", color.to_override_alpha()));
    }
    format!("{{{tag}}}")
}

/// Rewrites the colour tags for `field` in an override block's inner text.
///
/// Existing tags keep their position and spelling; a missing colour tag is
/// appended, and a missing alpha tag is appended only when the colour's alpha
/// differs from the effective alpha at the block.
fn set_color_in_block(block: &str, field: usize, color: AssColor, effective_alpha: u8) -> String {
    let color_name = format!("{}c", field + 1);
    let alpha_name = format!("{}a", field + 1);
    let mut seen_color = false;
    let mut seen_alpha = false;
    let mut out = String::with_capacity(block.len() + 16);
    let mut copied = 0;
    for span in tag_spans(block) {
        let name = tag_name(&block[span.clone()]);
        let is_color = name.eq_ignore_ascii_case(&color_name)
            || (field == 0 && name.eq_ignore_ascii_case("c"));
        let is_alpha = name.eq_ignore_ascii_case(&alpha_name);
        out.push_str(&block[copied..span.start]);
        if is_color {
            out.push('\\');
            out.push_str(name);
            out.push_str(&color.to_override_color());
            seen_color = true;
        } else if is_alpha {
            out.push('\\');
            out.push_str(name);
            out.push_str(&color.to_override_alpha());
            seen_alpha = true;
        } else {
            out.push_str(&block[span.clone()]);
        }
        copied = span.end;
    }
    out.push_str(&block[copied..]);
    if !seen_color {
        out.push_str(&format!("\\{color_name}{}", color.to_override_color()));
    }
    if !seen_alpha && color.a != effective_alpha {
        out.push_str(&format!("\\{alpha_name}{}", color.to_override_alpha()));
    }
    out
}

/// Rewrites the tag for `style` in an override block's inner text, appending
/// it when the block does not set it yet. A bare tag such as `\b` is replaced
/// with an explicit value.
fn set_flag_in_block(block: &str, style: InlineStyle, enabled: bool) -> String {
    let name = style.tag();
    let value = if enabled { "1" } else { "0" };
    let mut seen = false;
    let mut out = String::with_capacity(block.len() + name.len() + 1);
    let mut copied = 0;
    for span in tag_spans(block) {
        let tag = tag_name(&block[span.clone()]);
        out.push_str(&block[copied..span.start]);
        if tag.eq_ignore_ascii_case(name) {
            out.push('\\');
            out.push_str(tag);
            out.push_str(value);
            seen = true;
        } else {
            out.push_str(&block[span.clone()]);
        }
        copied = span.end;
    }
    out.push_str(&block[copied..]);
    if !seen {
        out.push('\\');
        out.push_str(name);
        out.push_str(value);
    }
    out
}

fn clamp_char_range(text: &str, range: Range<usize>) -> Range<usize> {
    let mut start = range.start.min(text.len());
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = range.end.min(text.len()).max(start);
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    start..end
}

/// Inserts or ensures an override tag for `field` when opening the color picker,
/// returning `(new_text, editor_selection, block_caret)`.
fn begin_color_edit(
    text: &str,
    range: Range<usize>,
    field: usize,
    initial: AssColor,
) -> (String, Range<usize>, usize) {
    let clamped = clamp_char_range(text, range);
    if let Some(block) = override_block_at(text, clamped.start) {
        let inner = &text[block.start + 1..block.end - 1];
        let new_inner = set_color_in_block(inner, field, initial, initial.a);
        let block_caret = block.start + 1;
        let (new_text, editor_range) = if new_inner == inner {
            (text.to_string(), clamped.start..clamped.start)
        } else {
            replace_block(text, block, &new_inner)
        };
        return (new_text, editor_range, block_caret);
    }

    let open = color_override_tag(field, initial, initial.a);
    let block_caret = clamped.start + 1;
    let (new_text, editor_range) = insert_tags(text, clamped.start..clamped.start, &open, "");
    (new_text, editor_range, block_caret)
}

/// Rewrites the tracked override block at `block_caret` during a live color edit.
fn update_color_edit(
    text: &str,
    block_caret: usize,
    field: usize,
    color: AssColor,
    effective_alpha: u8,
) -> Option<(String, Range<usize>)> {
    let block = override_block_at(text, block_caret)?;
    let inner = &text[block.start + 1..block.end - 1];
    let new_inner = set_color_in_block(inner, field, color, effective_alpha);
    if new_inner == inner {
        return None;
    }
    Some(replace_block(text, block, &new_inner))
}

/// The pre-edit snapshot for one live color-picker session.
///
/// The picker writes into the cue while it is open, so cancel and commit need
/// the text and document flag from before the first edit. Keeping the snapshot
/// on `Editor` also lets the window-closed handler discard it if the dialog goes
/// away without reporting a result.
pub(in crate::editor) struct ColorEditSession {
    cue_id: u64,
    field: usize,
    block_caret: usize,
    effective_alpha: u8,
    original_text: String,
    original_range: Range<usize>,
    original_modified: bool,
    /// Selection after the latest live text, applied when OK commits it.
    preview_range: Range<usize>,
}

/// A deferred cue-editor text update, applied in `Editor::render`.
///
/// Programmatic text changes that should be undoable go through
/// `EditorState::replace_all`, which records one undo transaction and preserves
/// the earlier history. Its `Change` event is deferred by the event loop, but
/// applying from render keeps the editor unleased and lets the cue model settle
/// first. `text: None` is a focus/selection-only update (cancel, or OK with no
/// net change).
pub(in crate::editor) struct CueEditorApply {
    pub(in crate::editor) cue_id: u64,
    pub(in crate::editor) field: CueField,
    /// The editor state that receives the update.
    pub(in crate::editor) editor: Entity<EditorState>,
    pub(in crate::editor) text: Option<String>,
    pub(in crate::editor) selection: Range<usize>,
    pub(in crate::editor) focus: bool,
    /// Whether the replacement must join the editor's undo history.
    pub(in crate::editor) record_undo: bool,
}

impl CueEditorApply {
    /// A text replacement that should record one undo entry.
    pub(in crate::editor) fn text(
        editor: Entity<EditorState>,
        cue_id: u64,
        field: CueField,
        text: String,
        selection: Range<usize>,
    ) -> Self {
        Self {
            cue_id,
            field,
            editor,
            text: Some(text),
            selection,
            focus: true,
            record_undo: true,
        }
    }

    /// A silent text replacement for the disposable preview editor.
    pub(in crate::editor) fn preview(
        editor: Entity<EditorState>,
        cue_id: u64,
        field: CueField,
        text: String,
        selection: Range<usize>,
    ) -> Self {
        Self {
            cue_id,
            field,
            editor,
            text: Some(text),
            selection,
            focus: false,
            record_undo: false,
        }
    }

    /// A focus/selection-only update with no text replacement.
    pub(in crate::editor) fn selection(
        editor: Entity<EditorState>,
        cue_id: u64,
        field: CueField,
        selection: Range<usize>,
        focus: bool,
    ) -> Self {
        Self {
            cue_id,
            field,
            editor,
            text: None,
            selection,
            focus,
            record_undo: false,
        }
    }
}

/// Whether a color-picker session left the document dirty.
///
/// A live edit can change the text and then return it to the original value, so
/// the document-level flag must be recomputed from the final text rather than
/// left set by the last preview refresh.
fn document_modified(original_modified: bool, original_text: &str, final_text: &str) -> bool {
    original_modified || final_text != original_text
}

/// Toggles `style` at `range`, rewriting the override block the range starts in
/// or wrapping the selection with a toggle pair.
///
/// An empty caret on a block's opening brace edits that block, but a non-empty
/// selection that starts there is wrapped so the toggle stays scoped to the
/// selection instead of running to the end of the line.
fn apply_flag_toggle(
    text: &str,
    range: Range<usize>,
    style: InlineStyle,
    active: bool,
) -> (String, Range<usize>) {
    if let Some(block) = override_block_at(text, range.start)
        && (range.is_empty() || range.start > block.start)
    {
        let inner = &text[block.start + 1..block.end - 1];
        let new_inner = set_flag_in_block(inner, style, !active);
        return replace_block(text, block, &new_inner);
    }
    toggle_tags(text, range, style, active)
}

impl Editor {
    /// The two-row control block above the cue editor.
    pub(in crate::editor) fn cue_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let enabled = self.anchor_id.is_some();
        let style_exists = self.anchor_style().is_some();
        let state = self.override_state(cx);

        let style_row = div()
            .h(px(ROW_H))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px(px(6.))
            .child(div().text_xs().text_color(rgb(TEXT_DIM)).child("Style"))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(self.cue_style_dropdown.clone()),
            )
            .child(tool_button(
                ("cue-style-edit", 0),
                "Edit",
                enabled && style_exists,
                cx.listener(|this, _, window, cx| this.on_edit_cue_style(window, cx)),
            ));

        let mut format_buttons = div().flex().items_center().gap(px(3.));
        let toggles = [
            InlineStyle::Bold,
            InlineStyle::Italic,
            InlineStyle::Underline,
            InlineStyle::Strikeout,
        ];
        for style in toggles {
            format_buttons = format_buttons.child(inline_button(
                style,
                state.enabled(style),
                enabled,
                cx.listener(move |this, _, window, cx| {
                    this.on_toggle_inline_style(style, window, cx)
                }),
            ));
        }

        let mut colors = div().flex().items_center().gap(px(3.));
        for field in 0..4 {
            colors = colors.child(self.color_control(field, &state, enabled, cx));
        }

        let format_row = div()
            .h(px(ROW_H))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px(px(6.))
            .child(format_buttons)
            .child(toolbar_divider())
            .child(colors);

        div()
            .w_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(BORDER))
            .child(style_row)
            .child(format_row)
    }

    fn color_control(
        &self,
        field: usize,
        state: &OverrideState,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let color = state.color(field);
        let overridden = state.overridden(field);

        div()
            .id(("cue-color", field))
            .h(px(22.))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded_sm()
            .border_1()
            .border_color(rgb(if overridden { ACCENT } else { BORDER }))
            .bg(rgb(BG))
            .when(enabled, |this| {
                this.cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.open_cue_color_picker(field, window, cx)
                        }),
                    )
            })
            .when(!enabled, |this| this.opacity(0.45))
            .child(
                div()
                    .size(px(12.))
                    .flex_none()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgba(color.to_rgba())),
            )
            .child(
                div()
                    .text_size(px(9.))
                    .text_color(rgb(TEXT_DIM))
                    .child((field + 1).to_string()),
            )
    }

    // -----------------------------------------------------------------------
    // Actions
    // -----------------------------------------------------------------------

    fn on_toggle_inline_style(
        &mut self,
        style: InlineStyle,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.anchor_id.is_none() {
            return;
        }
        let active = self.override_state(cx).enabled(style);
        let (text, range) = {
            let state = self.cue_translation_editor.read(cx);
            (state.value().to_string(), state.selected_range())
        };
        let (new_text, new_range) = apply_flag_toggle(&text, range.clone(), style, active);
        trace!(
            "format: {} {} at {}..{}",
            if active { "off" } else { "on" },
            style.tag(),
            range.start,
            range.end
        );
        self.apply_editor_text(new_text, new_range, cx);
    }

    fn open_cue_color_picker(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cue_id) = self.anchor_id else {
            return;
        };
        let Some(index) = self.cue_index_by_id(cue_id) else {
            return;
        };

        // Settle any committed text that is still waiting for the next render
        // before taking a new snapshot of the editor.
        self.apply_pending_editor(window, cx);

        // The picker is modal, so this only guards programmatic re-entry. Do
        // not replace a live session with a second one.
        if self.color_edit_session.is_some() {
            if let Some(handle) = self.color_picker_window {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            }
            return;
        }

        let original_modified = self.modified;
        let (original_text, original_range) = {
            let state = self.cue_translation_editor.read(cx);
            (state.value().to_string(), state.selected_range())
        };
        let clamped_range = clamp_char_range(&original_text, original_range.clone());
        let initial = self
            .override_state_including_caret(clamped_range.start, cx)
            .color(field);
        let effective_alpha = initial.a;

        let (live_text, live_range, block_caret) =
            begin_color_edit(&original_text, clamped_range, field, initial);
        if live_text != original_text {
            self.cues[index].set_editor_text(CueField::Translation, live_text.clone());
            self.refresh_ass_after_edit(CueTableDirty::index(index), cx);
        }

        // Show the live text - including the tag the picker is about to edit -
        // in a disposable editor. The real translation editor is left alone so
        // its undo history and selection survive the session.
        let scroll = self.cue_translation_editor.read(cx).scroll_offset();
        let preview = self.new_color_preview_editor(window, cx);
        preview.update(cx, |state, cx| {
            state.set_value(live_text, window, cx);
            state.set_selected_range(live_range.clone(), cx);
            state.set_scroll_offset(scroll, cx);
        });
        self.preview_translation_editor = Some(preview);

        self.color_edit_session = Some(ColorEditSession {
            cue_id,
            field,
            block_caret,
            effective_alpha,
            original_text,
            original_range,
            original_modified,
            preview_range: live_range,
        });

        let title = [
            "Select Primary Color",
            "Select Secondary Color",
            "Select Outline Color",
            "Select Shadow Color",
        ][field];

        let editor_change = cx.weak_entity();
        let editor_commit = cx.weak_entity();
        let editor_cancel = cx.weak_entity();

        let callbacks = ColorPickerCallbacks {
            on_change: Box::new(move |color, cx| {
                let _ = editor_change.update(cx, |this, cx| {
                    this.preview_picked_inline_color(color, cx);
                });
            }),
            on_commit: Box::new(move |color, cx| {
                let _ = editor_commit.update(cx, |this, cx| {
                    this.preview_picked_inline_color(color, cx);
                    this.finish_color_edit_commit(cx);
                    this.activate_main_window(cx);
                });
            }),
            on_cancel: Box::new(move |cx| {
                let _ = editor_cancel.update(cx, |this, cx| {
                    this.cancel_picked_inline_color(cx);
                });
            }),
        };

        if let Err(error) = open_color_picker(
            &mut self.color_picker_window,
            title,
            initial,
            window,
            cx,
            callbacks,
        ) {
            // `begin_color_edit` may already have changed the cue; undo the
            // whole session if the dialog could not be shown.
            self.cancel_picked_inline_color(cx);
            self.status = format!("Error opening color picker: {error:#}").into();
        }
        cx.notify();
    }

    fn preview_picked_inline_color(&mut self, color: AssColor, cx: &mut Context<Self>) {
        let (cue_id, field, block_caret, effective_alpha) = {
            let Some(session) = self.color_edit_session.as_ref() else {
                return;
            };
            (
                session.cue_id,
                session.field,
                session.block_caret,
                session.effective_alpha,
            )
        };
        let Some(index) = self.cue_index_by_id(cue_id) else {
            return;
        };
        let text = self.cues[index].editor_text(CueField::Translation);

        if let Some((new_text, new_range)) =
            update_color_edit(&text, block_caret, field, color, effective_alpha)
        {
            trace!(
                "format: colour {} {} at {}",
                field + 1,
                color.to_ass(),
                block_caret
            );
            self.cues[index].set_editor_text(CueField::Translation, new_text.clone());
            if let Some(session) = self.color_edit_session.as_mut() {
                session.preview_range = new_range.clone();
            }
            if let Some(preview) = self.preview_translation_editor.clone() {
                self.pending_editor_apply = Some(CueEditorApply::preview(
                    preview,
                    cue_id,
                    CueField::Translation,
                    new_text,
                    new_range,
                ));
            }
            self.refresh_ass_after_edit(CueTableDirty::index(index), cx);
        }
        cx.notify();
    }

    /// Finishes a committed picker session.
    ///
    /// The live preview only edited the shadow editor, so the real translation
    /// editor still shows the pre-session text. Queue one final replacement for
    /// the next render; `replace_all` records it as a single undo entry and
    /// keeps the previous history.
    fn finish_color_edit_commit(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.color_edit_session.take() else {
            return;
        };
        self.preview_translation_editor = None;
        self.pending_editor_apply = None;
        // A deferred reload would run `set_value` on the real editor and wipe
        // the undo entry this session is about to record. The final apply below
        // already carries the current model text.
        self.cue_editor_stale = false;
        let cue_id = session.cue_id;
        let Some(index) = self.cue_index_by_id(cue_id) else {
            return;
        };

        let final_text = self.cues[index].editor_text(CueField::Translation);
        self.modified = document_modified(
            session.original_modified,
            &session.original_text,
            &final_text,
        );

        let (text, selection) = if final_text != session.original_text {
            (Some(final_text), session.preview_range)
        } else {
            // No net text change: only restore focus/selection, no undo entry.
            (None, session.original_range)
        };
        self.pending_editor_apply = Some(CueEditorApply {
            cue_id,
            field: CueField::Translation,
            editor: self.cue_translation_editor.clone(),
            text,
            selection,
            focus: true,
            record_undo: true,
        });
        cx.notify();
    }

    fn cancel_picked_inline_color(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.color_edit_session.take() else {
            // A late cancel after the session was already consumed still needs
            // to bring the main window back to the foreground.
            self.preview_translation_editor = None;
            self.pending_editor_apply = None;
            self.activate_main_window(cx);
            cx.notify();
            return;
        };
        // The shadow was display-only; the real editor still holds the
        // pre-session text, selection and undo history.
        self.preview_translation_editor = None;
        self.pending_editor_apply = None;
        self.cue_editor_stale = false;
        let cue_id = session.cue_id;
        let Some(index) = self.cue_index_by_id(cue_id) else {
            self.activate_main_window(cx);
            cx.notify();
            return;
        };

        let changed = self.cues[index].editor_text(CueField::Translation) != session.original_text;
        if changed {
            self.cues[index].set_editor_text(CueField::Translation, session.original_text.clone());
            self.refresh_ass_after_edit(CueTableDirty::index(index), cx);
        }

        // The real editor was never touched during the session, so this only
        // needs to restore focus/selection. No undo entry and no reload.
        self.modified = document_modified(
            session.original_modified,
            &session.original_text,
            &self.cues[index].editor_text(CueField::Translation),
        );
        self.pending_editor_apply = Some(CueEditorApply::selection(
            self.cue_translation_editor.clone(),
            cue_id,
            CueField::Translation,
            session.original_range,
            true,
        ));

        self.activate_main_window(cx);
        cx.notify();
    }

    /// Applies the one deferred cue-editor update.
    ///
    /// Runs from `Editor::render`, where a window handle is available and the
    /// model is already final. Committed edits use `replace_all` on the real
    /// editor, which records one undo transaction and preserves the earlier
    /// history. Preview edits use `set_value` on the disposable shadow editor.
    pub(in crate::editor) fn apply_pending_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(apply) = self.pending_editor_apply.take() else {
            return;
        };
        if self.anchor_id != Some(apply.cue_id) {
            return;
        }
        let Some(index) = self.cue_index_by_id(apply.cue_id) else {
            return;
        };
        // If something else rewrote the cue after the commit, do not apply the
        // older text over it.
        if let Some(text) = apply.text.as_ref()
            && self.cues[index].editor_text(apply.field) != *text
        {
            return;
        }

        apply.editor.update(cx, |state, cx| {
            let scroll = state.scroll_offset();
            if let Some(text) = apply.text.as_ref()
                && state.value().as_ref() != text.as_str()
            {
                if apply.record_undo {
                    state.replace_all(text.clone(), window, cx);
                } else {
                    // The preview editor's history is disposable, so a silent
                    // replacement avoids recording a transaction per drag.
                    state.set_value(text.clone(), window, cx);
                }
            }
            state.set_selected_range(apply.selection.clone(), cx);
            state.set_scroll_offset(scroll, cx);
            if apply.focus {
                state.focus(window, cx);
            }
        });
    }

    /// The picker window closed before reporting a result. Treat that as a
    /// cancel so the live cue-model preview is rolled back instead of leaving
    /// the model and editor out of sync.
    pub(in crate::editor) fn color_picker_window_closed(&mut self, cx: &mut Context<Self>) {
        if self.color_edit_session.is_some() {
            self.cancel_picked_inline_color(cx);
        }
    }

    pub(in crate::editor) fn on_cue_style_changed(
        &mut self,
        change: &DropdownChanged,
        cx: &mut Context<Self>,
    ) {
        self.last_cue_style_state.set(
            self.last_cue_style_state
                .get()
                .with_user_selection(change.selected),
        );
        let Some(index) = change.selected else {
            return;
        };
        let Some(name) = self.cue_style_names.get(index).cloned() else {
            return;
        };
        let Some(anchor) = self.anchor_id else {
            return;
        };
        let ids = if self.selected_ids.is_empty() {
            [anchor].into_iter().collect()
        } else {
            self.selected_ids.clone()
        };

        let mut dirty = BTreeSet::new();
        for (index, cue) in self.cues.iter_mut().enumerate() {
            if ids.contains(&cue.id) && cue.style != name {
                cue.style = name.clone();
                dirty.insert(index);
            }
        }
        if !dirty.is_empty() {
            trace!("style: set {} cue(s) to \"{}\"", ids.len(), name);
            self.refresh_ass_after_edit(CueTableDirty::from_indices(dirty), cx);
            cx.notify();
        }
    }

    pub(in crate::editor) fn on_edit_cue_style(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(styles) = self.current_styles() else {
            return;
        };
        let Some(cue) = self.anchor_cue() else {
            return;
        };
        let Some(index) = styles.find(&cue.style) else {
            return;
        };
        let style = styles.styles[index].clone();
        let target = StyleTarget::Current(style.name().to_string());

        if let Some(handle) = self.style_editor_window {
            if handle
                .update(cx, |_, window, _| window.activate_window())
                .is_ok()
            {
                return;
            }
            self.style_editor_window = None;
        }

        let owner = StyleEditorOwner::Editor(cx.weak_entity());
        match open_style_editor(owner, target, style, styles.format, window, cx) {
            Ok(handle) => self.style_editor_window = Some(handle),
            Err(error) => {
                self.status = format!("Error opening the style editor: {error:#}").into();
            }
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // State helpers shared with the style editor
    // -----------------------------------------------------------------------

    /// Applies a style edit made from the cue toolbar's style editor.
    pub(in crate::editor) fn commit_current_style(
        &mut self,
        target: StyleTarget,
        style: AssStyle,
        retarget: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        if target.is_storage() {
            return Err("Only the script's styles can be edited here".into());
        }
        let Some(styles) = self.current_styles() else {
            return Err("No subtitles are loaded.".into());
        };
        let (set, rename) = edit_current_style(&styles, &target, style, retarget)?;
        self.apply_style_change(&set, rename, cx);
        self.notify_style_manager(cx);
        Ok(())
    }

    /// Number of cues using `name`, directly or through a `\r` override.
    pub(in crate::editor) fn style_usage(&self, name: &str) -> usize {
        cues_style_usage(&self.cues, name)
    }

    fn current_styles(&self) -> Option<AssStyleSet> {
        self.ass_builder.as_ref().map(|builder| builder.styles())
    }

    pub(in crate::editor) fn anchor_style(&self) -> Option<AssStyle> {
        let cue = self.anchor_cue()?;
        let styles = self.current_styles()?;
        let index = styles.find(&cue.style)?;
        Some(styles.styles[index].clone())
    }

    fn override_state(&self, cx: &App) -> OverrideState {
        let offset = self.cue_translation_editor.read(cx).selected_range().start;
        self.override_state_including_caret(offset, cx)
    }

    /// The state the toolbar shows: every block before the offset plus the one
    /// the cursor is inside.
    fn override_state_including_caret(&self, offset: usize, cx: &App) -> OverrideState {
        let mut state = OverrideState::new(self.anchor_style().as_ref());
        let text = self.cue_translation_editor.read(cx).value();
        state.apply_through(&text, offset);
        state
    }

    /// Commits a one-shot formatting edit to the cue and queues the matching
    /// editor update.
    ///
    /// The editor text is replaced in `Editor::render` through `replace_all`, so
    /// the change joins the undo history as one entry instead of clearing it.
    fn apply_editor_text(&mut self, text: String, range: Range<usize>, cx: &mut Context<Self>) {
        let Some(cue_id) = self.anchor_id else {
            return;
        };
        self.commit_cue_text(text.clone(), cx);
        self.pending_editor_apply = Some(CueEditorApply::text(
            self.cue_translation_editor.clone(),
            cue_id,
            CueField::Translation,
            text,
            range,
        ));
        cx.notify();
    }

    fn commit_cue_text(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(index) = self.anchor_cue_index() else {
            return;
        };
        let field = CueField::Translation;
        let cue = &mut self.cues[index];
        if cue.editor_text(field) == text {
            return;
        }
        cue.set_editor_text(field, text);
        self.refresh_ass_after_edit(CueTableDirty::index(index), cx);
    }

    /// Keeps the dropdown in step with the script's styles and the anchor cue.
    pub(in crate::editor) fn sync_cue_style_dropdown(&mut self, cx: &mut Context<Self>) {
        let styles = self.ass_builder.as_ref().map(|script| script.styles_ref());
        let enabled = self.anchor_id.is_some() && styles.is_some_and(|set| !set.styles.is_empty());
        let changed = match styles {
            Some(set) => {
                set.styles.len() != self.cue_style_names.len()
                    || set
                        .styles
                        .iter()
                        .zip(&self.cue_style_names)
                        .any(|(style, name)| style.name() != *name)
            }
            None => !self.cue_style_names.is_empty(),
        };

        if changed {
            self.cue_style_names = styles
                .map(|set| set.names().into_iter().map(str::to_string).collect())
                .unwrap_or_default();
        }

        let selected = self
            .anchor_cue()
            .and_then(|cue| styles?.find(&cue.style))
            .filter(|&index| index < self.cue_style_names.len());
        let next = CueStyleDropdownState { selected, enabled };

        if changed {
            let options = std::sync::Arc::new(
                self.cue_style_names
                    .iter()
                    .map(|name| SharedString::from(name.clone()))
                    .collect::<Vec<_>>(),
            );
            self.last_cue_style_state.set(next);
            self.cue_style_dropdown.update(cx, |dropdown, cx| {
                dropdown.set_options(options, next.selected, cx);
                dropdown.set_enabled(next.enabled, cx);
            });
        } else if let Some(next) = self.last_cue_style_state.get().sync_target(next) {
            self.last_cue_style_state.set(next);
            self.cue_style_dropdown.update(cx, |dropdown, cx| {
                dropdown.set_selected(next.selected, cx);
                dropdown.set_enabled(next.enabled, cx);
            });
        }
    }
}

fn cues_style_usage(cues: &[Cue], name: &str) -> usize {
    cues.iter()
        .filter(|cue| {
            cue.style.eq_ignore_ascii_case(name)
                || crate::ass::text_uses_style(cue.render_text(), name)
                || crate::ass::text_uses_style(&cue.text, name)
        })
        .count()
}

fn inline_button(
    style: InlineStyle,
    active: bool,
    enabled: bool,
    handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut button = div()
        .id(("cue-inline", style_index(style)))
        .size(px(22.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(if active { ACCENT } else { BORDER }))
        .bg(rgb(if active { ACCENT } else { PANEL_HI }))
        .text_size(px(12.))
        .text_color(rgb(if active { 0xffffff } else { TEXT }))
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.border_color(rgb(ACCENT)))
                .on_mouse_down(MouseButton::Left, handler)
        })
        .when(!enabled, |this| this.opacity(0.45));

    button = match style {
        InlineStyle::Bold => button.font_weight(FontWeight::BOLD),
        InlineStyle::Italic => button.italic(),
        InlineStyle::Underline => button.underline(),
        InlineStyle::Strikeout => button.line_through(),
    };
    button.child(style.label())
}

fn toolbar_divider() -> impl IntoElement {
    div()
        .w(px(1.))
        .h(px(16.))
        .flex_none()
        .mx_1()
        .bg(rgb(BORDER))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> AssStyle {
        AssStyle::new_default(&standard_format())
    }

    #[test]
    fn toggles_bold_around_a_selection() {
        let (text, range) = toggle_tags("Hello", 0..5, InlineStyle::Bold, false);
        assert_eq!(text, "{\\b1}Hello{\\b0}");
        assert_eq!(range, 5..10);

        let (text, range) = toggle_tags(&text, 5..10, InlineStyle::Bold, true);
        assert_eq!(text, "{\\b1}{\\b0}Hello{\\b1}{\\b0}");
        assert_eq!(range, 10..15);
    }

    #[test]
    fn toggle_at_the_cursor_inserts_one_tag() {
        let (text, range) = toggle_tags("Hi", 1..1, InlineStyle::Italic, false);
        assert_eq!(text, "H{\\i1}i");
        assert_eq!(range, 6..6);

        let (text, _) = toggle_tags(&text, 6..6, InlineStyle::Italic, true);
        assert_eq!(text, "H{\\i1}{\\i0}i");
    }

    #[test]
    fn override_state_reads_style_and_tags() {
        let mut s = style();
        s.set_bold(true);
        let mut state = OverrideState::new(Some(&s));
        assert!(state.enabled(InlineStyle::Bold));
        assert!(!state.enabled(InlineStyle::Italic));

        state.apply_before("{\\i1}Hi{\\b0}there", 12);
        assert!(!state.enabled(InlineStyle::Bold));
        assert!(state.enabled(InlineStyle::Italic));

        // Tags after the offset, or an unclosed block there, do not count.
        let mut early = OverrideState::new(Some(&s));
        early.apply_before("{\\i1}Hi", 1);
        assert!(!early.enabled(InlineStyle::Italic));
        early.apply_before("{\\i1}Hi", 5);
        assert!(early.enabled(InlineStyle::Italic));
    }

    #[test]
    fn override_state_ignores_resembling_tags() {
        let mut state = OverrideState::new(None);
        state.apply("{\\be1\\blur2\\bord3\\shad4\\fs20}Hi");
        assert!(!state.enabled(InlineStyle::Bold));
        assert!(!state.enabled(InlineStyle::Strikeout));
        assert_eq!(state.color(0), AssColor::WHITE);
    }

    #[test]
    fn override_state_reads_colours_and_alpha() {
        let mut state = OverrideState::new(None);
        state.apply("{\\1c&H00FF00&\\2c&H0000FF&\\3a&H80&}Hi");
        assert_eq!(
            state.color(0),
            AssColor {
                r: 0,
                g: 255,
                b: 0,
                a: 0
            }
        );
        assert_eq!(
            state.color(1),
            AssColor {
                r: 255,
                g: 0,
                b: 0,
                a: 0
            }
        );
        assert_eq!(state.color(2).a, 0x80);
        assert!(state.overridden(0));
        assert!(!state.overridden(3));

        // `\1c` only overrides RGB; alpha from `\alpha` or `\1a` stays intact.
        let mut preserved = OverrideState::new(None);
        preserved.apply("{\\alpha&H80&\\1c&H00FF00&}Hi");
        assert_eq!(
            preserved.color(0),
            AssColor {
                r: 0,
                g: 255,
                b: 0,
                a: 0x80
            }
        );
        assert_eq!(preserved.color(1).a, 0x80);
    }

    #[test]
    fn colour_tag_formats_color_and_optional_alpha() {
        let color = AssColor {
            r: 0,
            g: 255,
            b: 0,
            a: 0x80,
        };
        assert_eq!(color_override_tag(2, color, 0), "{\\3c&H00FF00&\\3a&H80&}");
        assert_eq!(color_override_tag(2, color, 0x80), "{\\3c&H00FF00&}");
    }

    #[test]
    fn alpha_parsing_accepts_ass_forms() {
        assert_eq!(parse_alpha("&H80&"), Some(0x80));
        assert_eq!(parse_alpha("&h0"), Some(0));
        assert_eq!(parse_alpha("FF"), Some(0xFF));
        assert_eq!(parse_alpha(""), None);
        assert_eq!(parse_alpha("&H123&"), None);
    }

    #[test]
    fn alpha_digits_are_detected_in_colour_values() {
        assert!(!hex_includes_alpha("&H00FF00&"));
        assert!(!hex_includes_alpha("&H00FF00"));
        assert!(hex_includes_alpha("&H8000FF00&"));
        assert!(hex_includes_alpha("&H8000FF00"));
    }

    #[test]
    fn legacy_primary_colour_tag_is_read() {
        let mut state = OverrideState::new(None);
        state.apply("{\\c&H0000FF&}red");
        assert_eq!(
            state.color(0),
            AssColor {
                r: 255,
                g: 0,
                b: 0,
                a: 0
            }
        );
    }

    fn red() -> AssColor {
        AssColor {
            r: 255,
            g: 0,
            b: 0,
            a: 0,
        }
    }

    #[test]
    fn colour_edit_rewrites_the_block_under_the_cursor() {
        let text = "aaaa{\\1c&HFFFF00&}bbbb{\\1c&H0000FF&}ccc{\\1c&HC0C0C0&}ddd";
        let offset = text.find("&HFFFF00&").unwrap() + 5;
        let cyan = AssColor {
            r: 0,
            g: 255,
            b: 255,
            a: 0,
        };
        let orange = AssColor {
            r: 255,
            g: 128,
            b: 192,
            a: 0,
        };
        let (live, _sel, caret) = begin_color_edit(text, offset..offset, 0, cyan);
        assert_eq!(live, text);
        let (new_text, range) = update_color_edit(&live, caret, 0, orange, cyan.a).unwrap();
        assert_eq!(
            new_text,
            "aaaa{\\1c&HC080FF&}bbbb{\\1c&H0000FF&}ccc{\\1c&HC0C0C0&}ddd"
        );
        assert_eq!(range, 18..18);
    }

    #[test]
    fn colour_edit_keeps_the_other_block_tags() {
        assert_eq!(
            set_color_in_block("\\b1\\1c&HFFFF00&\\fs20", 0, red(), 0),
            "\\b1\\1c&H0000FF&\\fs20"
        );
        // Another field's tag is left alone; the picked field is appended.
        assert_eq!(
            set_color_in_block("\\3c&H00FF00&", 0, red(), 0),
            "\\3c&H00FF00&\\1c&H0000FF&"
        );
        // A tag nested in a transform is not rewritten on its own.
        assert_eq!(
            set_color_in_block("\\t(0,500,\\1c&HFFFF00&)", 0, red(), 0),
            "\\t(0,500,\\1c&HFFFF00&)\\1c&H0000FF&"
        );
    }

    #[test]
    fn colour_edit_updates_or_adds_alpha() {
        let translucent = AssColor { a: 0x20, ..red() };
        assert_eq!(
            set_color_in_block("\\1c&HFFFF00&\\1a&H80&", 0, translucent, 0),
            "\\1c&H0000FF&\\1a&H20&"
        );
        assert_eq!(
            set_color_in_block("\\1c&HFFFF00&", 0, translucent, 0x80),
            "\\1c&H0000FF&\\1a&H20&"
        );
        // No alpha tag when the alpha matches the colour before the block.
        assert_eq!(
            set_color_in_block("\\1c&HFFFF00&", 0, AssColor { a: 0x80, ..red() }, 0x80),
            "\\1c&H0000FF&"
        );
    }

    #[test]
    fn colour_edit_rewrites_the_legacy_primary_tag() {
        assert_eq!(
            set_color_in_block("\\c&HFFFF00&", 0, red(), 0),
            "\\c&H0000FF&"
        );
    }

    #[test]
    fn colour_edit_outside_a_block_inserts_at_start_without_closing() {
        let (text, range, caret) = begin_color_edit("Hi", 0..2, 0, AssColor::WHITE);
        assert_eq!(text, "{\\1c&HFFFFFF&}Hi");
        assert_eq!(range, 14..14);

        let (text, range) = update_color_edit(&text, caret, 0, red(), AssColor::WHITE.a).unwrap();
        assert_eq!(text, "{\\1c&H0000FF&}Hi");
        assert_eq!(range, 14..14);
    }

    #[test]
    fn live_color_edit_inserts_tag_immediately_and_updates_in_place() {
        // Caret outside a block inserts the color tag right away even when matching the style.
        let (text, sel, caret) = begin_color_edit("Hello", 2..2, 0, AssColor::WHITE);
        assert_eq!(text, "He{\\1c&HFFFFFF&}llo");
        assert_eq!(sel, 16..16);

        let (text, sel) =
            update_color_edit(&text, caret, 0, red(), AssColor::WHITE.a).expect("live drag update");
        assert_eq!(text, "He{\\1c&H0000FF&}llo");
        assert_eq!(sel, 16..16);

        // Selection outside a block inserts at start without closing and collapses the selection.
        let (text, sel, caret) = begin_color_edit("Hi", 0..2, 0, AssColor::WHITE);
        assert_eq!(text, "{\\1c&HFFFFFF&}Hi");
        assert_eq!(sel, 14..14);

        let translucent = AssColor { a: 0x40, ..red() };
        let (text, sel) = update_color_edit(&text, caret, 0, translucent, AssColor::WHITE.a)
            .expect("live alpha update");
        assert_eq!(text, "{\\1c&H0000FF&\\1a&H40&}Hi");
        assert_eq!(sel, 22..22);

        // Inside an existing block without a color tag, it appends cleanly and rewrites in place.
        let (text, _sel, caret) = begin_color_edit("{\\b1}Hi", 2..2, 1, AssColor::WHITE);
        assert_eq!(text, "{\\b1\\2c&HFFFFFF&}Hi");
        let (text, _) =
            update_color_edit(&text, caret, 1, red(), AssColor::WHITE.a).expect("in-block update");
        assert_eq!(text, "{\\b1\\2c&H0000FF&}Hi");
    }

    #[test]
    fn live_color_edit_overrides_global_alpha_when_picking_opaque() {
        let text = "{\\alpha&H80&\\1c&HFFFFFF&}Hello";
        let mut state = OverrideState::new(None);
        state.apply_through(text, 2);
        let initial = state.color(0);
        assert_eq!(initial.a, 0x80);

        let (live, sel, caret) = begin_color_edit(text, 2..2, 0, initial);
        assert_eq!(live, text);
        assert_eq!(sel, 2..2);

        // Picking an opaque colour over `\\alpha&H80&` emits `\\1a&H00&`.
        let (updated, _) =
            update_color_edit(&live, caret, 0, red(), initial.a).expect("opaque override");
        assert_eq!(updated, "{\\alpha&H80&\\1c&H0000FF&\\1a&H00&}Hello");

        // Picking a colour with the same alpha as `\\alpha&H80&` does not add a redundant `\\1a`.
        let same_alpha = AssColor { a: 0x80, ..red() };
        let (updated, _) =
            update_color_edit(&live, caret, 0, same_alpha, initial.a).expect("same alpha");
        assert_eq!(updated, "{\\alpha&H80&\\1c&H0000FF&}Hello");
    }

    #[test]
    fn live_color_edit_at_opening_brace_updates_existing_block() {
        let text = "{\\1c&HFF0000&}Hello";
        let mut state = OverrideState::new(None);
        state.apply_through(text, 0);
        let initial = state.color(0);
        assert_eq!(
            initial,
            AssColor {
                r: 0,
                g: 0,
                b: 255,
                a: 0
            }
        );

        let (live, sel, caret) = begin_color_edit(text, 0..0, 0, initial);
        assert_eq!(live, text);
        assert_eq!(sel, 0..0);

        let (updated, sel) =
            update_color_edit(&live, caret, 0, red(), initial.a).expect("update block at 0");
        assert_eq!(updated, "{\\1c&H0000FF&}Hello");
        assert_eq!(sel, 14..14);
    }

    #[test]
    fn document_modified_reflects_net_text_change() {
        assert!(!document_modified(false, "same", "same"));
        assert!(!document_modified(
            false,
            "{\\1c&HFFFFFF&}Hi",
            "{\\1c&HFFFFFF&}Hi"
        ));
        assert!(document_modified(false, "old", "new"));
        assert!(document_modified(true, "same", "same"));
        assert!(document_modified(true, "old", "new"));
    }

    #[test]
    fn toggle_edits_the_block_under_the_cursor() {
        let (text, range) =
            apply_flag_toggle("aaaa{\\1c&HFFFF00&}bbbb", 13..13, InlineStyle::Bold, false);
        assert_eq!(text, "aaaa{\\1c&HFFFF00&\\b1}bbbb");
        assert_eq!(range, 21..21);

        assert_eq!(
            set_flag_in_block("\\b1\\1c&HFFFF00&", InlineStyle::Bold, false),
            "\\b0\\1c&HFFFF00&"
        );
        assert_eq!(set_flag_in_block("\\b", InlineStyle::Bold, true), "\\b1");
        // `\blur` and `\shad` are not bold tags.
        assert_eq!(
            set_flag_in_block("\\blur2\\shad3", InlineStyle::Bold, true),
            "\\blur2\\shad3\\b1"
        );
    }

    #[test]
    fn toggle_wraps_a_selection_that_starts_on_the_opening_brace() {
        // The selection starts on `{`, so it should still be wrapped rather than
        // treated as a point edit that affects the rest of the line.
        let text = "{\\i1}Hello world";
        let (toggled, range) = apply_flag_toggle(text, 0..10, InlineStyle::Bold, false);
        assert_eq!(toggled, "{\\b1}{\\i1}Hello{\\b0} world");
        assert_eq!(range, 5..15);

        // With the block already bold, the wrapped selection is unbolded and the
        // state after it is restored.
        let (toggled, range) =
            apply_flag_toggle("{\\b1}Hello world", 0..10, InlineStyle::Bold, true);
        assert_eq!(toggled, "{\\b0}{\\b1}Hello{\\b1} world");
        assert_eq!(range, 5..15);

        // An empty caret on the brace still edits the existing block in place.
        let (toggled, range) = apply_flag_toggle("{\\i1}Hi", 0..0, InlineStyle::Bold, false);
        assert_eq!(toggled, "{\\i1\\b1}Hi");
        assert_eq!(range, 8..8);
    }

    #[test]
    fn caret_state_includes_the_block_under_the_cursor() {
        let text = "aaaa{\\1c&HFFFF00&}bbbb";
        let cyan = AssColor {
            r: 0,
            g: 255,
            b: 255,
            a: 0,
        };

        let mut inside = OverrideState::new(None);
        inside.apply_through(text, 13);
        assert_eq!(inside.color(0), cyan);
        assert!(inside.overridden(0));

        let mut before = OverrideState::new(None);
        before.apply_through(text, 3);
        assert_eq!(before.color(0), AssColor::WHITE);

        let mut at_open = OverrideState::new(None);
        at_open.apply_through(text, 4);
        assert_eq!(at_open.color(0), cyan);

        let mut just_before_close = OverrideState::new(None);
        just_before_close.apply_through(text, 17);
        assert_eq!(just_before_close.color(0), cyan);

        let mut after = OverrideState::new(None);
        after.apply_through(text, 18);
        assert_eq!(after.color(0), cyan);
    }

    #[test]
    fn cue_style_dropdown_state_skips_unchanged_and_tracks_user_selection() {
        let initial = CueStyleDropdownState::default();
        assert_eq!(initial.selected, None);
        assert!(initial.enabled);

        let disabled = CueStyleDropdownState {
            selected: None,
            enabled: false,
        };
        let synced = initial.sync_target(disabled).expect("initial sync needed");
        assert_eq!(synced, disabled);
        assert_eq!(synced.sync_target(disabled), None);

        let active = CueStyleDropdownState {
            selected: Some(0),
            enabled: true,
        };
        let synced = synced.sync_target(active).expect("active sync needed");
        assert_eq!(synced.sync_target(active), None);

        let picked = synced.with_user_selection(Some(2));
        assert_eq!(
            picked.sync_target(CueStyleDropdownState {
                selected: Some(2),
                enabled: true,
            }),
            None
        );
        assert_eq!(
            picked.sync_target(CueStyleDropdownState {
                selected: Some(1),
                enabled: true,
            }),
            Some(CueStyleDropdownState {
                selected: Some(1),
                enabled: true,
            })
        );
    }
}
