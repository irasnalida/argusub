//! Lexer for ASS override tags.
//!
//! The cue editors paint syntax highlighting from these byte ranges: tag names,
//! their parameters, colour literals, escapes and the delimiters around them.
//! Plain text is left out of the result so the caller can fill the gaps with a
//! default style.

use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TagToken {
    /// A known override tag, such as `\b`, `\bord` or `\1c`.
    Tag,
    /// Everything between one tag and the next.
    Param,
    /// An `&H...&` colour literal.
    Color,
    /// `{`, `}`, `(` or `,`.
    Punct,
    /// `\N`, `\n` or `\h`.
    Escape,
    /// A backslash followed by a name no ASS tag starts with.
    UnknownTag,
}

/// Tags libass understands, used for longest-prefix matching.
///
/// Longest match is what separates `\b` from `\blur`, `\fs` from `\fscx`, and
/// `\i` from `\iclip`; the value after the name is a parameter.
const KNOWN_TAGS: &[&str] = &[
    "1a", "1c", "2a", "2c", "3a", "3c", "4a", "4c", "a", "alpha", "an", "b", "be", "blur", "bord",
    "c", "clip", "fad", "fade", "fax", "fay", "fe", "fn", "fr", "frx", "fry", "frz", "fs", "fscx",
    "fscy", "fsp", "i", "iclip", "k", "kf", "ko", "kt", "move", "org", "p", "pbo", "pos", "q", "r",
    "s", "shad", "t", "u", "xbord", "xshad", "ybord", "yshad",
];

/// Styled ranges in `text`. Ranges are byte offsets and never split a char.
pub fn tokens(text: &str) -> Vec<(Range<usize>, TagToken)> {
    let mut spans = Vec::new();
    let mut index = 0;

    while index < text.len() {
        match text.as_bytes()[index] {
            b'{' => {
                spans.push((index..index + 1, TagToken::Punct));
                index = scan_block(text, index + 1, &mut spans);
            }
            b'\\' => {
                if let Some(len) = escape_len(&text[index..]) {
                    spans.push((index..index + len, TagToken::Escape));
                    index += len;
                } else {
                    index += 1;
                }
            }
            _ => index += char_len(text, index),
        }
    }

    spans
}

/// Scans one `{...}` block, returning the offset just past its `}`.
fn scan_block(text: &str, mut index: usize, spans: &mut Vec<(Range<usize>, TagToken)>) -> usize {
    while index < text.len() {
        match text.as_bytes()[index] {
            b'}' => {
                spans.push((index..index + 1, TagToken::Punct));
                return index + 1;
            }
            b'{' => {
                spans.push((index..index + 1, TagToken::Punct));
                index += 1;
            }
            b'\\' => {
                let tag_start = index;
                let rest = &text[index + 1..];
                if let Some(len) = escape_len(&text[index..]) {
                    spans.push((index..index + len, TagToken::Escape));
                    index += len;
                    continue;
                }

                let name_len = rest
                    .find(|ch: char| !ch.is_ascii_alphanumeric())
                    .unwrap_or(rest.len());
                if name_len == 0 {
                    // A lone backslash is punctuation, not a tag.
                    spans.push((index..index + 1, TagToken::Punct));
                    index += 1;
                    continue;
                }

                let lower = rest[..name_len].to_ascii_lowercase();
                if let Some(tag) = KNOWN_TAGS
                    .iter()
                    .filter(|tag| lower.starts_with(**tag))
                    .max_by_key(|tag| tag.len())
                {
                    index = tag_start + 1 + tag.len();
                    spans.push((tag_start..index, TagToken::Tag));
                } else {
                    // Keep digits that follow an unknown name as its parameter,
                    // matching how known tags are split.
                    index = tag_start + 1 + unknown_name_len(rest);
                    spans.push((tag_start..index, TagToken::UnknownTag));
                }
            }
            b'(' | b')' | b',' => {
                spans.push((index..index + 1, TagToken::Punct));
                index += 1;
            }
            b'&' => {
                if let Some(len) = color_len(&text[index..]) {
                    spans.push((index..index + len, TagToken::Color));
                    index += len;
                } else {
                    index = scan_param_run(text, index, spans);
                }
            }
            _ => index = scan_param_run(text, index, spans),
        }
    }

    index
}

/// Groups a run of otherwise unstyled parameter text into one `Param` span.
fn scan_param_run(
    text: &str,
    mut index: usize,
    spans: &mut Vec<(Range<usize>, TagToken)>,
) -> usize {
    let start = index;
    while index < text.len() {
        let byte = text.as_bytes()[index];
        if matches!(byte, b'\\' | b'{' | b'}' | b'(' | b')' | b',') {
            break;
        }
        if byte == b'&' && color_len(&text[index..]).is_some() {
            break;
        }
        index += char_len(text, index);
    }
    if index > start {
        spans.push((start..index, TagToken::Param));
    }
    index
}

/// Name length for a tag no known name starts with.
fn unknown_name_len(rest: &str) -> usize {
    let bytes = rest.as_bytes();
    let mut len = 0;
    if bytes.first().is_some_and(|byte| byte.is_ascii_alphabetic()) {
        while len < bytes.len() && bytes[len].is_ascii_alphabetic() {
            len += 1;
        }
    } else {
        while len < bytes.len() && bytes[len].is_ascii_digit() {
            len += 1;
        }
        while len < bytes.len() && bytes[len].is_ascii_alphabetic() {
            len += 1;
        }
    }
    len
}

/// Length of a leading `\N`, `\n` or `\h`, if there is one.
fn escape_len(text: &str) -> Option<usize> {
    const ESCAPES: [&str; 3] = [r"\N", r"\n", r"\h"];
    ESCAPES
        .iter()
        .find(|escape| text.starts_with(**escape))
        .map(|escape| escape.len())
}

/// Length of a leading `&H...&` colour literal, if there is one.
fn color_len(text: &str) -> Option<usize> {
    let rest = text
        .strip_prefix("&H")
        .or_else(|| text.strip_prefix("&h"))?;
    let digits = rest
        .find(|ch: char| !ch.is_ascii_hexdigit())
        .unwrap_or(rest.len());
    if digits == 0 {
        return None;
    }
    let mut len = 2 + digits;
    if text[len..].starts_with('&') {
        len += 1;
    }
    Some(len)
}

fn char_len(text: &str, index: usize) -> usize {
    text[index..].chars().next().map_or(1, char::len_utf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(text: &str) -> Vec<(&str, TagToken)> {
        tokens(text)
            .into_iter()
            .map(|(range, token)| (&text[range], token))
            .collect()
    }

    #[test]
    fn plain_text_is_unstyled() {
        assert!(tokens("Hello, world").is_empty());
    }

    #[test]
    fn tags_parameters_and_delimiters_are_separate() {
        assert_eq!(
            styled(r"{\i1}Hello{\i0}"),
            vec![
                ("{", TagToken::Punct),
                (r"\i", TagToken::Tag),
                ("1", TagToken::Param),
                ("}", TagToken::Punct),
                ("{", TagToken::Punct),
                (r"\i", TagToken::Tag),
                ("0", TagToken::Param),
                ("}", TagToken::Punct),
            ]
        );
    }

    #[test]
    fn longest_tag_name_wins() {
        assert_eq!(
            styled(r"{\bord2\blur1\be0}"),
            vec![
                ("{", TagToken::Punct),
                (r"\bord", TagToken::Tag),
                ("2", TagToken::Param),
                (r"\blur", TagToken::Tag),
                ("1", TagToken::Param),
                (r"\be", TagToken::Tag),
                ("0", TagToken::Param),
                ("}", TagToken::Punct),
            ]
        );
        assert_eq!(
            styled(r"{\pbo4\p1}"),
            vec![
                ("{", TagToken::Punct),
                (r"\pbo", TagToken::Tag),
                ("4", TagToken::Param),
                (r"\p", TagToken::Tag),
                ("1", TagToken::Param),
                ("}", TagToken::Punct),
            ]
        );
    }

    #[test]
    fn font_names_stay_parameters() {
        assert_eq!(
            styled(r"{\fnArial}"),
            vec![
                ("{", TagToken::Punct),
                (r"\fn", TagToken::Tag),
                ("Arial", TagToken::Param),
                ("}", TagToken::Punct),
            ]
        );
    }

    #[test]
    fn nested_transform_tags_are_highlighted() {
        assert_eq!(
            styled(r"{\t(0,500,\i1)}"),
            vec![
                ("{", TagToken::Punct),
                (r"\t", TagToken::Tag),
                ("(", TagToken::Punct),
                ("0", TagToken::Param),
                (",", TagToken::Punct),
                ("500", TagToken::Param),
                (",", TagToken::Punct),
                (r"\i", TagToken::Tag),
                ("1", TagToken::Param),
                (")", TagToken::Punct),
                ("}", TagToken::Punct),
            ]
        );
    }

    #[test]
    fn escapes_are_highlighted_outside_blocks() {
        assert_eq!(
            styled(r"Hello\Nworld\n\h"),
            vec![
                (r"\N", TagToken::Escape),
                (r"\n", TagToken::Escape),
                (r"\h", TagToken::Escape),
            ]
        );
    }

    #[test]
    fn colour_literals_are_one_token() {
        assert_eq!(
            styled(r"{\1c&HFF0000&}"),
            vec![
                ("{", TagToken::Punct),
                (r"\1c", TagToken::Tag),
                ("&HFF0000&", TagToken::Color),
                ("}", TagToken::Punct),
            ]
        );
    }

    #[test]
    fn unknown_tags_are_flagged() {
        assert_eq!(
            styled(r"{\zz1}"),
            vec![
                ("{", TagToken::Punct),
                (r"\zz", TagToken::UnknownTag),
                ("1", TagToken::Param),
                ("}", TagToken::Punct),
            ]
        );
    }

    #[test]
    fn unterminated_blocks_are_still_scanned() {
        assert_eq!(
            styled(r"{\i1"),
            vec![
                ("{", TagToken::Punct),
                (r"\i", TagToken::Tag),
                ("1", TagToken::Param),
            ]
        );
    }

    #[test]
    fn byte_ranges_stay_on_char_boundaries() {
        let text = r"{\i1}Привет";
        for (range, _) in tokens(text) {
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
        }
    }
}
