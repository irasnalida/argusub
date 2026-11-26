//! The styling controls above the cue editor: inline toggles, the cue's style,
//! and the Edit button that opens the style editor.
//!
//! Inline controls write ASS override tags into the cue text, the same way
//! Aegisub's edit-box buttons do. The tag state at the cursor is read back from
//! the script style plus every `{...}` block up to the cursor, including the
//! block the cursor sits in, so a button reflects what is actually rendered at
//! that point. With the cursor inside a block, the buttons rewrite that block's
//! tag instead of splicing a new block into it.

use std::{ops::Range, sync::OnceLock};

use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    SharedString, Subscription, Window, deferred, div, prelude::*, px, rgb, rgba,
};

use crate::{
    ass::{AssColor, AssStyle, AssStyleSet, standard_format},
    subtitles::{Cue, CueField},
    theme::{ACCENT, BG, BORDER, PANEL, PANEL_HI, TEXT, TEXT_DIM},
    trace::trace,
    ui::{DropdownChanged, NumberChanged, NumberInput, TextChanged, TextInput, dialog_button},
};

use super::{
    Editor,
    style_editor::{StyleEditorOwner, open_style_editor},
    style_manager::{StyleTarget, edit_current_style, tool_button},
};

/// Height of one control row. The block is two rows tall.
const ROW_H: f32 = 28.;

/// The inline toggles, in toolbar order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum InlineStyle {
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
pub(super) struct OverrideState {
    base: StyleBase,
    flags: [bool; 4],
    /// Primary, secondary, outline and shadow, alpha included.
    colors: [AssColor; 4],
    /// One of these fields had an override tag before the cursor.
    overrides: [bool; 4],
}

impl OverrideState {
    pub(super) fn new(style: Option<&AssStyle>) -> Self {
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
            self.colors[field] = color;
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

/// Whether a colour value spells out alpha (seven or eight hex digits).
fn hex_includes_alpha(value: &str) -> bool {
    let value = value.trim();
    let hex = value
        .strip_prefix("&H")
        .or_else(|| value.strip_prefix("&h"))
        .unwrap_or(value);
    let hex = hex.strip_suffix('&').unwrap_or(hex);
    hex.len() >= 7
}

/// Inserts `open` at the start of `range` and `close` at its end, returning the
/// new text and the range covering the original selection.
fn insert_tags(text: &str, range: Range<usize>, open: &str, close: &str) -> (String, Range<usize>) {
    let start = range.start.min(text.len());
    let end = range.end.min(text.len()).max(start);
    let mut out = String::with_capacity(text.len() + open.len() + close.len());
    out.push_str(&text[..start]);
    out.push_str(open);
    out.push_str(&text[start..end]);
    let selection_start = start + open.len();
    let selection_end = if start == end {
        selection_start
    } else {
        out.push_str(close);
        end + open.len()
    };
    out.push_str(&text[end..]);
    (out, selection_start..selection_end)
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

/// The colour and (when it changes) alpha override for a field, plus the tags
/// that restore what was effective before it.
fn color_override_tags(field: usize, color: AssColor, base: AssColor) -> (String, String) {
    let number = field + 1;
    let mut open = format!("\\{number}c{}", color.to_override_color());
    let mut close = format!("\\{number}c{}", base.to_override_color());
    if color.a != base.a {
        open.push_str(&format!("\\{number}a{}", color.to_override_alpha()));
        close.push_str(&format!("\\{number}a{}", base.to_override_alpha()));
    }
    (format!("{{{open}}}"), format!("{{{close}}}"))
}

/// The `{...}` block whose braces contain `offset`, braces included.
///
/// A cursor on the opening brace or just after the closing brace is outside the
/// block: the tags only take effect after the block ends.
fn override_block_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let mut position = 0;
    while let Some(relative) = text[position..].find('{') {
        let open = position + relative;
        let Some(relative_close) = text[open + 1..].find('}') else {
            return None;
        };
        let close = open + 1 + relative_close;
        if offset > open && offset <= close {
            return Some(open..close + 1);
        }
        if offset <= open {
            return None;
        }
        position = close + 1;
    }
    None
}

/// The byte spans of the top-level tags in an override block, leading
/// backslashes included.
///
/// Tags nested in parentheses (`\t(\1c...)`) belong to their parent tag, so
/// they are never rewritten on their own.
fn tag_spans(block: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut position = 0;
    while let Some(relative) = block[position..].find('\\') {
        let start = position + relative;
        let mut depth = 0i32;
        let mut end = block.len();
        for (offset, character) in block[start..].char_indices().skip(1) {
            match character {
                '(' => depth += 1,
                ')' => depth = (depth - 1).max(0),
                '\\' if depth == 0 => {
                    end = start + offset;
                    break;
                }
                _ => {}
            }
        }
        spans.push(start..end);
        position = end;
    }
    spans
}

/// The name of a tag token (`\1c`, `\bord`), without the backslash or value.
fn tag_name(token: &str) -> &str {
    let body = token.strip_prefix('\\').unwrap_or(token);
    let name_len = if body.starts_with(|character: char| character.is_ascii_alphabetic()) {
        body.find(|character: char| !character.is_ascii_alphabetic())
            .unwrap_or(body.len())
    } else {
        body.find(|character: char| !character.is_ascii_alphanumeric())
            .unwrap_or(body.len())
    };
    &body[..name_len]
}

/// Rewrites the colour tags for `field` in an override block's inner text.
///
/// Existing tags keep their position and spelling; a missing colour tag is
/// appended, and a missing alpha tag is appended only when the colour's alpha
/// differs from the colour before the block.
fn set_color_in_block(block: &str, field: usize, color: AssColor, base_alpha: u8) -> String {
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
    if !seen_alpha && color.a != base_alpha {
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

/// Rebuilds `text` with the block at `block` replaced by `inner`, returning the
/// new text and a collapsed caret just after the rebuilt block.
fn replace_block(text: &str, block: Range<usize>, inner: &str) -> (String, Range<usize>) {
    let caret = block.start + 1 + inner.len() + 1;
    let mut out = String::with_capacity(text.len() + inner.len());
    out.push_str(&text[..block.start]);
    out.push('{');
    out.push_str(inner);
    out.push('}');
    out.push_str(&text[block.end..]);
    (out, caret..caret)
}

/// Applies a colour at `range`.
///
/// When the range starts inside an override block, that block's own tag is
/// rewritten so the cursor edits the colour it sits in. Otherwise the selection
/// is wrapped with a colour tag and a tag restoring `base`.
fn apply_color_override(
    text: &str,
    range: Range<usize>,
    field: usize,
    color: AssColor,
    base: AssColor,
) -> Option<(String, Range<usize>)> {
    if let Some(block) = override_block_at(text, range.start) {
        let inner = &text[block.start + 1..block.end - 1];
        let new_inner = set_color_in_block(inner, field, color, base.a);
        if new_inner == inner {
            return None;
        }
        return Some(replace_block(text, block, &new_inner));
    }
    if color == base {
        return None;
    }
    let (open, close) = color_override_tags(field, color, base);
    Some(insert_tags(text, range, &open, &close))
}

/// Toggles `style` at `range`, rewriting the override block the range starts in
/// or wrapping the selection with a toggle pair.
fn apply_flag_toggle(
    text: &str,
    range: Range<usize>,
    style: InlineStyle,
    active: bool,
) -> (String, Range<usize>) {
    if let Some(block) = override_block_at(text, range.start) {
        let inner = &text[block.start + 1..block.end - 1];
        let new_inner = set_flag_in_block(inner, style, !active);
        return replace_block(text, block, &new_inner);
    }
    toggle_tags(text, range, style, active)
}

/// The colour picker shown under a colour button. The cue editor loses focus
/// while the hex field is used, so the selection is captured when it opens.
pub(crate) struct CueColorPopup {
    field: usize,
    color: AssColor,
    valid: bool,
    range: Range<usize>,
    hex: Entity<TextInput>,
    alpha: Entity<NumberInput>,
    _hex_events: Subscription,
    _alpha_events: Subscription,
}

/// An opaque ASS colour for the preset swatches.
const fn swatch(r: u8, g: u8, b: u8) -> AssColor {
    AssColor { r, g, b, a: 0 }
}

/// A compact set of ASS-friendly swatches for the colour popover.
const PRESET_COLORS: [AssColor; 16] = [
    swatch(255, 255, 255),
    swatch(0, 0, 0),
    swatch(255, 255, 0),
    swatch(255, 0, 0),
    swatch(0, 255, 0),
    swatch(0, 128, 255),
    swatch(0, 255, 255),
    swatch(255, 0, 255),
    swatch(192, 192, 192),
    swatch(96, 96, 96),
    swatch(255, 165, 0),
    swatch(128, 255, 0),
    swatch(0, 128, 128),
    swatch(128, 0, 255),
    swatch(255, 128, 192),
    swatch(139, 69, 19),
];

impl Editor {
    /// The two-row control block above the cue editor.
    pub(super) fn cue_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
        let open = self
            .cue_color_popup
            .as_ref()
            .is_some_and(|popup| popup.field == field);
        let color = state.color(field);
        let overridden = state.overridden(field);

        let mut root = div().relative().child(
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
                .bg(rgb(if open { PANEL_HI } else { BG }))
                .when(enabled, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.border_color(rgb(ACCENT)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.open_color_popup(field, window, cx)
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
                ),
        );

        if open {
            root = root.child(deferred(self.color_popup(field, cx)).priority(3));
        }
        root
    }

    fn color_popup(&self, field: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(popup) = self
            .cue_color_popup
            .as_ref()
            .filter(|popup| popup.field == field)
        else {
            return div().into_any_element();
        };
        let color = popup.color;
        let valid = popup.valid;
        let name = ["Primary", "Secondary", "Outline", "Shadow"][field];

        let mut presets = div().flex().flex_wrap().gap(px(3.));
        for (index, preset) in PRESET_COLORS.iter().enumerate() {
            let preset = *preset;
            presets = presets.child(
                div()
                    .id(("color-preset", field * 100 + index))
                    .size(px(18.))
                    .flex_none()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .bg(rgba(preset.to_rgba()))
                    .cursor_pointer()
                    .hover(|style| style.border_color(rgb(ACCENT)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            let alpha = this
                                .cue_color_popup
                                .as_ref()
                                .map(|popup| popup.color.a)
                                .unwrap_or(0);
                            this.apply_inline_color(
                                field,
                                AssColor { a: alpha, ..preset },
                                window,
                                cx,
                            );
                        }),
                    ),
            );
        }

        let hex_row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(30.))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Hex"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .h(px(26.))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if valid { BORDER } else { 0xdc2626 }))
                    .bg(rgb(BG))
                    .child(popup.hex.clone()),
            );

        let alpha_row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .w(px(30.))
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(TEXT_DIM))
                    .child("Alpha"),
            )
            .child(
                div()
                    .w(px(70.))
                    .flex_none()
                    .rounded_sm()
                    .bg(rgb(BG))
                    .child(popup.alpha.clone()),
            )
            .child(
                div()
                    .text_size(px(10.))
                    .text_color(rgb(TEXT_DIM))
                    .child("0 = opaque"),
            );

        div()
            .id(("cue-color-popup", field))
            .absolute()
            .bottom(px(24.))
            // Keep the panel inside the narrow timeline column for the right
            // pair of swatches.
            .left(px(if field >= 2 { -160. } else { -44. }))
            .w(px(212.))
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .shadow_md()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                this.cue_color_popup = None;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_xs().text_color(rgb(TEXT_DIM)).child(name))
                    .child(
                        div()
                            .size(px(16.))
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .bg(rgba(color.to_rgba())),
                    ),
            )
            .child(presets)
            .child(hex_row)
            .child(alpha_row)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(10.))
                            .text_color(rgb(if valid { TEXT_DIM } else { 0xfca5a5 }))
                            .child(if valid { "&HBBGGRR" } else { "Invalid colour" }),
                    )
                    .child(dialog_button(
                        ("color-apply", field),
                        "Apply".into(),
                        true,
                        !valid,
                        cx.listener(move |this, _, window, cx| {
                            let color = this.cue_color_popup.as_ref().map(|popup| popup.color);
                            if let Some(color) = color {
                                this.apply_inline_color(field, color, window, cx);
                            }
                        }),
                    )),
            )
            .into_any_element()
    }

    // -----------------------------------------------------------------------
    // Actions
    // -----------------------------------------------------------------------

    fn on_toggle_inline_style(
        &mut self,
        style: InlineStyle,
        window: &mut Window,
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
        self.apply_editor_text(new_text, new_range, window, cx);
    }

    fn open_color_popup(&mut self, field: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .cue_color_popup
            .as_ref()
            .is_some_and(|popup| popup.field == field)
        {
            self.cue_color_popup = None;
            cx.notify();
            return;
        }
        if self.anchor_id.is_none() {
            return;
        }

        let range = self.cue_translation_editor.read(cx).selected_range();
        let color = self
            .override_state_including_caret(range.start, cx)
            .color(field);
        let hex = cx.new(|cx| TextInput::new(color.to_ass(), window, cx).framed(false));
        let hex_events = cx.subscribe(&hex, move |this, _, _: &TextChanged, cx| {
            this.on_color_hex_changed(field, cx);
        });
        let alpha = cx.new(|cx| NumberInput::new(color.a as i32, 0, 255, 1, window, cx));
        let alpha_events = cx.subscribe(&alpha, move |this, _, change: &NumberChanged, cx| {
            if let Some(value) = change.value {
                this.on_color_alpha_changed(field, value, cx);
            }
        });

        self.cue_color_popup = Some(CueColorPopup {
            field,
            color,
            valid: true,
            range,
            hex,
            alpha,
            _hex_events: hex_events,
            _alpha_events: alpha_events,
        });
        cx.notify();
    }

    fn on_color_hex_changed(&mut self, field: usize, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.cue_color_popup else {
            return;
        };
        if popup.field != field {
            return;
        }
        let text = popup.hex.read(cx).value().to_string();
        match AssColor::parse(&text) {
            Some(mut color) => {
                // A six-digit value leaves the current alpha alone, so editing
                // RGB does not silently reset a non-opaque colour.
                if !hex_includes_alpha(&text) {
                    color.a = popup.color.a;
                }
                popup.color = color;
                popup.valid = true;
                let alpha = popup.alpha.clone();
                alpha.update(cx, |input, cx| input.set_value(color.a as i32, cx));
            }
            None => popup.valid = false,
        }
        cx.notify();
    }

    fn on_color_alpha_changed(&mut self, field: usize, value: i32, cx: &mut Context<Self>) {
        let Some(popup) = &mut self.cue_color_popup else {
            return;
        };
        if popup.field != field {
            return;
        }
        popup.color.a = value.clamp(0, 255) as u8;
        popup.valid = true;
        let hex = popup.hex.clone();
        let text = popup.color.to_ass();
        hex.update(cx, |input, cx| input.set_value(text, cx));
        cx.notify();
    }

    fn apply_inline_color(
        &mut self,
        field: usize,
        color: AssColor,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(popup) = self.cue_color_popup.take() else {
            return;
        };
        let base = self.override_state_at(popup.range.start, cx).color(field);
        let text = self.cue_translation_editor.read(cx).value().to_string();
        let Some((new_text, new_range)) =
            apply_color_override(&text, popup.range.clone(), field, color, base)
        else {
            cx.notify();
            return;
        };
        trace!(
            "format: colour {} {} at {}..{}",
            field + 1,
            color.to_ass(),
            popup.range.start,
            popup.range.end
        );
        self.apply_editor_text(new_text, new_range, window, cx);
    }

    pub(super) fn on_cue_style_changed(
        &mut self,
        change: &DropdownChanged,
        cx: &mut Context<Self>,
    ) {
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

        let mut changed = false;
        for cue in &mut self.cues {
            if ids.contains(&cue.id) && cue.style != name {
                cue.style = name.clone();
                changed = true;
            }
        }
        if changed {
            trace!("style: set {} cue(s) to \"{}\"", ids.len(), name);
            self.refresh_ass_after_edit();
            cx.notify();
        }
    }

    pub(super) fn on_edit_cue_style(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        match open_style_editor(owner, target, style, styles.format.clone(), window, cx) {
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
    pub(super) fn commit_current_style(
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
    pub(super) fn style_usage(&self, name: &str) -> usize {
        cues_style_usage(&self.cues, name)
    }

    fn current_styles(&self) -> Option<AssStyleSet> {
        self.ass_builder.as_ref().map(|builder| builder.styles())
    }

    fn anchor_style(&self) -> Option<AssStyle> {
        let cue = self.anchor_cue()?;
        let styles = self.current_styles()?;
        let index = styles.find(&cue.style)?;
        Some(styles.styles[index].clone())
    }

    fn override_state(&self, cx: &App) -> OverrideState {
        let offset = self.cue_translation_editor.read(cx).selected_range().start;
        self.override_state_including_caret(offset, cx)
    }

    /// The state the toolbar and colour popup show: every block before the
    /// offset plus the one the cursor is inside.
    fn override_state_including_caret(&self, offset: usize, cx: &App) -> OverrideState {
        let mut state = OverrideState::new(self.anchor_style().as_ref());
        let text = self.cue_translation_editor.read(cx).value();
        state.apply_through(&text, offset);
        state
    }

    /// The state just before `offset`, ignoring a block the offset is inside.
    /// Used as the colour to restore after an edit.
    fn override_state_at(&self, offset: usize, cx: &App) -> OverrideState {
        let mut state = OverrideState::new(self.anchor_style().as_ref());
        let text = self.cue_translation_editor.read(cx).value();
        state.apply_before(&text, offset);
        state
    }

    /// Replaces the editor text without emitting a change event, then commits it
    /// to the anchor cue. Emitting here would re-enter the leased `Editor`.
    fn apply_editor_text(
        &mut self,
        text: String,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor_text = text.clone();
        self.cue_translation_editor.update(cx, |state, cx| {
            state.set_value(editor_text, window, cx);
            state.set_selected_range(range, cx);
            state.focus(window, cx);
        });
        self.commit_cue_text(text);
        cx.notify();
    }

    fn commit_cue_text(&mut self, text: String) {
        let Some(anchor) = self.anchor_id else {
            return;
        };
        let field = CueField::Translation;
        let changed = {
            let Some(cue) = self.cues.iter_mut().find(|cue| cue.id == anchor) else {
                return;
            };
            if cue.editor_text(field) == text {
                false
            } else {
                cue.set_editor_text(field, text);
                true
            }
        };
        if changed {
            self.refresh_ass_after_edit();
        }
    }

    /// Keeps the dropdown in step with the script's styles and the anchor cue.
    pub(super) fn sync_cue_style_dropdown(&mut self, cx: &mut Context<Self>) {
        let styles = self.current_styles();
        let names: Vec<String> = styles
            .as_ref()
            .map(|set| set.names().into_iter().map(str::to_string).collect())
            .unwrap_or_default();
        let selected = self
            .anchor_cue()
            .and_then(|cue| styles.as_ref()?.find(&cue.style));
        let enabled =
            self.anchor_id.is_some() && styles.as_ref().is_some_and(|set| !set.styles.is_empty());
        let changed = names != self.cue_style_names;

        if changed {
            self.cue_style_names = names;
            let options = std::sync::Arc::new(
                self.cue_style_names
                    .iter()
                    .map(|name| SharedString::from(name.clone()))
                    .collect::<Vec<_>>(),
            );
            self.cue_style_dropdown.update(cx, |dropdown, cx| {
                dropdown.set_options(options, selected, cx)
            });
        } else {
            self.cue_style_dropdown
                .update(cx, |dropdown, cx| dropdown.set_selected(selected, cx));
        }
        self.cue_style_dropdown
            .update(cx, |dropdown, cx| dropdown.set_enabled(enabled, cx));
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
    }

    #[test]
    fn colour_tags_restore_the_previous_colour() {
        let base = AssColor::WHITE;
        let color = AssColor {
            r: 0,
            g: 255,
            b: 0,
            a: 0x80,
        };
        let (open, close) = color_override_tags(2, color, base);
        assert_eq!(open, "{\\3c&H00FF00&\\3a&H80&}");
        assert_eq!(close, "{\\3c&HFFFFFF&\\3a&H00&}");

        let (text, range) = insert_tags("Hi", 0..2, &open, &close);
        assert_eq!(text, "{\\3c&H00FF00&\\3a&H80&}Hi{\\3c&HFFFFFF&\\3a&H00&}");
        assert_eq!(range, open.len()..open.len() + 2);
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
    fn finds_the_block_around_an_offset() {
        let text = "aaaa{\\1c&HFFFF00&}bbbb{\\1c&H0000FF&}ccc";
        // Inside the first tag's value, and just before its `}`.
        assert_eq!(override_block_at(text, 12), Some(4..18));
        assert_eq!(override_block_at(text, 17), Some(4..18));
        // On the opening brace and right after the block are outside it.
        assert_eq!(override_block_at(text, 4), None);
        assert_eq!(override_block_at(text, 18), None);
        assert_eq!(override_block_at(text, 30), Some(22..36));
        assert_eq!(override_block_at(text, 39), None);
        assert_eq!(override_block_at("plain text", 5), None);
    }

    #[test]
    fn colour_edit_rewrites_the_block_under_the_cursor() {
        let text = "aaaa{\\1c&HFFFF00&}bbbb{\\1c&H0000FF&}ccc{\\1c&HC0C0C0&}ddd";
        let offset = text.find("&HFFFF00&").unwrap() + 5;
        let orange = AssColor {
            r: 255,
            g: 128,
            b: 192,
            a: 0,
        };
        let (new_text, range) =
            apply_color_override(text, offset..offset, 0, orange, AssColor::WHITE).unwrap();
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
    fn colour_edit_outside_a_block_wraps_the_selection() {
        let (text, range) = apply_color_override("Hi", 0..2, 0, red(), AssColor::WHITE).unwrap();
        assert_eq!(text, "{\\1c&H0000FF&}Hi{\\1c&HFFFFFF&}");
        assert_eq!(range, 14..16);

        // Nothing to do when the colour already matches.
        assert!(apply_color_override("Hi", 1..1, 0, AssColor::WHITE, AssColor::WHITE).is_none());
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
        before.apply_through(text, 4);
        assert_eq!(before.color(0), AssColor::WHITE);

        let mut just_before_close = OverrideState::new(None);
        just_before_close.apply_through(text, 17);
        assert_eq!(just_before_close.color(0), cyan);

        let mut after = OverrideState::new(None);
        after.apply_through(text, 18);
        assert_eq!(after.color(0), cyan);
    }
}
