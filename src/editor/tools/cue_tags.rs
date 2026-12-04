//! Override-tag text edits shared by the cue toolbar and the cue editor menu.
//!
//! The edit helpers work on the cue editor's full field text and return the new
//! text plus the range the editor should select afterwards.

use std::ops::Range;

/// Inserts `open` at the start of `range` and `close` at its end, returning the
/// new text and the range covering the original selection.
pub(in crate::editor) fn insert_tags(
    text: &str,
    range: Range<usize>,
    open: &str,
    close: &str,
) -> (String, Range<usize>) {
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

/// The `{...}` block containing `offset` (from `{` through `}` inclusive),
/// braces included.
///
/// A cursor right on the opening brace `{` belongs to the block so edits at
/// the start of a block update it in place; a cursor right after `}` is
/// outside the block.
pub(in crate::editor) fn override_block_at(text: &str, offset: usize) -> Option<Range<usize>> {
    let mut position = 0;
    while let Some(relative) = text[position..].find('{') {
        let open = position + relative;
        let relative_close = text[open + 1..].find('}')?;
        let close = open + 1 + relative_close;
        if offset >= open && offset <= close {
            return Some(open..close + 1);
        }
        if offset < open {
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
pub(in crate::editor) fn tag_spans(block: &str) -> Vec<Range<usize>> {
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
pub(in crate::editor) fn tag_name(token: &str) -> &str {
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

/// Rebuilds `text` with the block at `block` replaced by `inner`, returning the
/// new text and a collapsed caret just after the rebuilt block.
pub(in crate::editor) fn replace_block(
    text: &str,
    block: Range<usize>,
    inner: &str,
) -> (String, Range<usize>) {
    let caret = block.start + 1 + inner.len() + 1;
    let mut out = String::with_capacity(text.len() + inner.len());
    out.push_str(&text[..block.start]);
    out.push('{');
    out.push_str(inner);
    out.push('}');
    out.push_str(&text[block.end..]);
    (out, caret..caret)
}

/// A tag the cue editor menu can insert.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::editor) struct TagTemplate {
    /// Complete tag text, without a surrounding `{...}` block.
    pub(in crate::editor) text: String,
    /// Select the value after the name (or inside the parentheses) when the
    /// tag is inserted, so typing replaces the defaults.
    pub(in crate::editor) select: bool,
}

impl TagTemplate {
    /// A tag whose parameters should be selected for editing.
    pub(in crate::editor) fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            select: true,
        }
    }

    /// A tag with no editable value; the caret lands after it.
    pub(in crate::editor) fn caret(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            select: false,
        }
    }
}

/// Inserts `template` based on the caret position.
///
/// Inside an override block the tag joins that block: at the caret when it sits
/// between tags, or after the tag that contains the caret so a tag is never
/// split. Outside a block a new `{...}` block is created at the caret.
pub(in crate::editor) fn apply_at_caret(
    text: &str,
    caret: usize,
    template: &TagTemplate,
) -> (String, Range<usize>) {
    let caret = caret.min(text.len());
    let block = override_block_at(text, caret);
    let insert_at = block
        .as_ref()
        .map_or(caret, |block| tag_insert_offset(text, block.clone(), caret));
    let tag_start = if block.is_some() {
        insert_at
    } else {
        insert_at + 1
    };
    let tag_end = tag_start + template.text.len();

    let selection = template
        .select
        .then(|| template_selection(&template.text))
        .flatten()
        .map_or_else(
            || {
                let caret = if block.is_some() {
                    tag_end
                } else {
                    tag_end + 1
                };
                caret..caret
            },
            |range| tag_start + range.start..tag_start + range.end,
        );

    let mut out = String::with_capacity(text.len() + template.text.len() + 2);
    out.push_str(&text[..insert_at]);
    if block.is_none() {
        out.push('{');
    }
    out.push_str(&template.text);
    if block.is_none() {
        out.push('}');
    }
    out.push_str(&text[insert_at..]);
    (out, selection)
}

/// Where a tag goes inside `block` when the caret is at `caret`.
fn tag_insert_offset(text: &str, block: Range<usize>, caret: usize) -> usize {
    let inner_start = block.start + 1;
    let inner_end = block.end.saturating_sub(1);
    let caret = caret.clamp(inner_start, inner_end);
    let inner = &text[inner_start..inner_end];

    for span in tag_spans(inner) {
        let start = inner_start + span.start;
        let end = inner_start + span.end;
        if caret > start && caret < end {
            return end;
        }
        if caret <= start {
            return caret;
        }
    }
    caret
}

/// The part of a tag a user usually wants to replace: everything inside the
/// parentheses, or the value after the tag name when there are none.
fn template_selection(text: &str) -> Option<Range<usize>> {
    if let Some(open) = text.find('(')
        && let Some(close) = text.rfind(')')
        && close > open + 1
    {
        return Some(open + 1..close);
    }

    let start = 1 + tag_name(text).len();
    (start < text.len()).then_some(start..text.len())
}

/// The last `\an` or `\a` alignment in `text`, converted to the ASS numpad
/// scheme. Later tags win, matching how the renderer applies repeated tags.
pub(in crate::editor) fn last_alignment(text: &str) -> Option<i32> {
    let mut alignment = None;
    for block in override_blocks(text) {
        let inner = &text[block.start + 1..block.end - 1];
        for span in tag_spans(inner) {
            let token = &inner[span];
            let name = tag_name(token);
            let value = token[1 + name.len()..].trim();
            if name.eq_ignore_ascii_case("an") {
                if let Ok(value) = value.parse::<i32>()
                    && (1..=9).contains(&value)
                {
                    alignment = Some(value);
                }
            } else if name.eq_ignore_ascii_case("a")
                && let Ok(value) = value.parse::<i32>()
            {
                alignment = Some(ssa_to_ass(value));
            }
        }
    }
    alignment
}

fn override_blocks(text: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut position = 0;
    while let Some(relative) = text[position..].find('{') {
        let open = position + relative;
        let Some(relative_close) = text[open + 1..].find('}') else {
            break;
        };
        let close = open + 1 + relative_close;
        ranges.push(open..close + 1);
        position = close + 1;
    }
    ranges
}

/// SSA alignment values to the ASS (numpad) scheme.
pub(in crate::editor) fn ssa_to_ass(value: i32) -> i32 {
    match value {
        1..=3 => value,
        5 => 7,
        6 => 8,
        7 => 9,
        9 => 4,
        10 => 5,
        11 => 6,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_block_around_an_offset() {
        let text = "aaaa{\\1c&HFFFF00&}bbbb{\\1c&H0000FF&}ccc";
        // On the opening `{`, inside the tag's value, and just before its `}`.
        assert_eq!(override_block_at(text, 4), Some(4..18));
        assert_eq!(override_block_at(text, 12), Some(4..18));
        assert_eq!(override_block_at(text, 17), Some(4..18));
        // Just before `{` and right after `}` are outside the block.
        assert_eq!(override_block_at(text, 3), None);
        assert_eq!(override_block_at(text, 18), None);
        assert_eq!(override_block_at(text, 30), Some(22..36));
        assert_eq!(override_block_at(text, 39), None);
        assert_eq!(override_block_at("plain text", 5), None);
        // Between adjacent blocks, the boundary is the second block's `{`.
        assert_eq!(override_block_at("{\\b1}{\\i1}Hi", 5), Some(5..10));
    }

    #[test]
    fn outside_a_block_a_new_block_is_inserted_at_the_caret() {
        let (text, range) = apply_at_caret("Hello", 2, &TagTemplate::new(r"\fad(500,500)"));
        assert_eq!(text, "He{\\fad(500,500)}llo");
        assert_eq!(range, 8..15);
    }

    #[test]
    fn inside_a_block_the_tag_joins_the_block_at_the_caret() {
        let (text, range) = apply_at_caret("{\\i1}Hi", 2, &TagTemplate::new(r"\fad(500,500)"));
        assert_eq!(text, "{\\i1\\fad(500,500)}Hi");
        assert_eq!(range, 9..16);

        let (text, range) = apply_at_caret("{\\i1}Hi", 0, &TagTemplate::caret(r"\an8"));
        assert_eq!(text, "{\\an8\\i1}Hi");
        assert_eq!(range, 5..5);
    }

    #[test]
    fn a_caret_inside_a_tag_inserts_after_it() {
        let text = "{\\pos(10,20)}Hi";
        let (new_text, range) = apply_at_caret(text, 5, &TagTemplate::new(r"\bord2"));
        assert_eq!(new_text, "{\\pos(10,20)\\bord2}Hi");
        assert_eq!(&new_text[range], "2");
    }

    #[test]
    fn tags_without_values_leave_the_caret_after_them() {
        let (text, range) = apply_at_caret("Hi", 1, &TagTemplate::caret(r"\an8"));
        assert_eq!(text, "H{\\an8}i");
        assert_eq!(range, 7..7);

        let (text, range) = apply_at_caret("{\\i1}Hi", 2, &TagTemplate::caret(r"\an8"));
        assert_eq!(text, "{\\i1\\an8}Hi");
        assert_eq!(range, 8..8);
    }

    #[test]
    fn argument_values_are_selected_inside_parentheses() {
        let (_, range) = apply_at_caret("Hi", 0, &TagTemplate::new(r"\move(1,2,3,4)"));
        let selection = &"{\\move(1,2,3,4)}Hi"[range];
        assert_eq!(selection, "1,2,3,4");
    }

    #[test]
    fn simple_values_after_the_name_are_selected() {
        let (_, range) = apply_at_caret("Hi", 0, &TagTemplate::new(r"\fs48"));
        assert_eq!(&"{\\fs48}Hi"[range], "48");
    }

    #[test]
    fn a_caret_after_the_last_tag_stays_at_the_end_of_the_block() {
        let text = "{\\i1}Hi";
        let (new_text, _) = apply_at_caret(text, 3, &TagTemplate::caret(r"\b1"));
        assert_eq!(new_text, "{\\i1\\b1}Hi");
    }

    #[test]
    fn byte_ranges_stay_on_char_boundaries() {
        let text = "{\\i1}Привет";
        let (new_text, range) = apply_at_caret(text, 5, &TagTemplate::new(r"\fs48"));
        assert!(new_text.is_char_boundary(range.start));
        assert!(new_text.is_char_boundary(range.end));
    }

    #[test]
    fn the_last_alignment_wins() {
        assert_eq!(last_alignment("{\\an7}Hi{\\an9}"), Some(9));
        assert_eq!(last_alignment("{\\a6}Hi"), Some(8));
        assert_eq!(last_alignment("plain"), None);
    }
}
