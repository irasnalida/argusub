//! ASS override-tag syntax highlighting for the cue editors.
//!
//! The base editor only knows a language name and a style resolver; this module
//! supplies both. The lexer itself lives in [`crate::ass::override_tags`].

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui_kit::{
    Context, FontStyle, FontWeight, HighlightStyle, SharedString, Window,
    base::input::{
        EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
        InputHighlighterFactory, Rope, SharedHighlightStyleResolver,
    },
    rgb,
};

use crate::{
    ass::override_tags::{self, TagToken},
    theme::*,
};

const LANGUAGE: &str = "ass";

/// Installs the ASS highlighter on one cue editor.
pub(in crate::editor) fn install(state: &mut EditorState, cx: &mut Context<EditorState>) {
    let factory: InputHighlighterFactory = Rc::new(|language| {
        language
            .eq_ignore_ascii_case(LANGUAGE)
            .then(|| Box::new(AssHighlighter::default()) as Box<dyn InputHighlighter>)
    });
    state.set_highlighter_factory(factory, cx);
    state.set_highlighter(LANGUAGE, cx);
}

/// The colours the editor resolves [`TagToken`] runs through.
pub(in crate::editor) fn resolver() -> SharedHighlightStyleResolver {
    Arc::new(AssHighlightStyles)
}

struct AssHighlightStyles;

impl HighlightStyleResolver for AssHighlightStyles {
    fn style(&self, name: &str) -> Option<HighlightStyle> {
        let (color, weight, font_style) = match name {
            "ass.tag" => (
                ASS_TAG_NAME,
                Some(FontWeight::SEMIBOLD),
                Some(FontStyle::Italic),
            ),
            "ass.param" => (ASS_TAG_PARAM, None, None),
            "ass.color" => (ASS_TAG_COLOR, None, None),
            "ass.punct" => (ASS_TAG_PUNCT, None, None),
            "ass.escape" => (ASS_TAG_ESCAPE, Some(FontWeight::SEMIBOLD), None),
            "ass.error" => (
                ASS_TAG_ERROR,
                Some(FontWeight::BOLD),
                Some(FontStyle::Italic),
            ),
            _ => return None,
        };
        Some(HighlightStyle {
            color: Some(rgb(color).into()),
            font_weight: weight,
            font_style,
            ..Default::default()
        })
    }
}

#[derive(Default)]
struct AssHighlighter {
    spans: Vec<(Range<usize>, TagToken)>,
    len: usize,
}

impl InputHighlighter for AssHighlighter {
    fn language(&self) -> SharedString {
        LANGUAGE.into()
    }

    fn update(
        &mut self,
        _edit: Option<InputEdit>,
        text: &Rope,
        _folding: bool,
        _window: &mut Window,
        _cx: &mut Context<EditorState>,
    ) {
        // Cue text is a few hundred bytes, so re-lexing it beats incremental
        // bookkeeping; the editor asks for these spans once per visible frame.
        let text = text.to_string();
        self.len = text.len();
        self.spans = override_tags::tokens(&text);
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        resolve_styles(&self.spans, self.len, range, resolver)
    }

    fn fold_ranges(&self, _text: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

fn style_name(token: TagToken) -> &'static str {
    match token {
        TagToken::Tag => "ass.tag",
        TagToken::Param => "ass.param",
        TagToken::Color => "ass.color",
        TagToken::Punct => "ass.punct",
        TagToken::Escape => "ass.escape",
        TagToken::UnknownTag => "ass.error",
    }
}

/// Clips the lexer's spans to `range` and fills the gaps with an unstyled run.
///
/// The editor expects ordered, non-overlapping runs that cover the range
/// exactly; a missing gap would shift every later run in the shaped line.
fn resolve_styles(
    spans: &[(Range<usize>, TagToken)],
    len: usize,
    range: &Range<usize>,
    resolver: &dyn HighlightStyleResolver,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let start = range.start.min(len);
    let end = range.end.min(len);
    if start >= end {
        return Vec::new();
    }

    let first = spans.partition_point(|(span, _)| span.end <= start);
    let mut runs: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut cursor = start;

    for (span, token) in &spans[first..] {
        if span.start >= end {
            break;
        }
        let span_start = span.start.max(start);
        let span_end = span.end.min(end);
        if span_start >= span_end || span_end <= cursor {
            continue;
        }
        if cursor < span_start {
            push_run(&mut runs, cursor..span_start, HighlightStyle::default());
        }
        let style = resolver.style(style_name(*token)).unwrap_or_default();
        push_run(&mut runs, span_start..span_end, style);
        cursor = span_end;
    }

    if cursor < end {
        push_run(&mut runs, cursor..end, HighlightStyle::default());
    }
    runs
}

/// Appends a non-empty run, merging it into the previous one when they touch
/// and carry the same style.
fn push_run(
    runs: &mut Vec<(Range<usize>, HighlightStyle)>,
    range: Range<usize>,
    style: HighlightStyle,
) {
    if range.is_empty() {
        return;
    }
    if let Some((last, last_style)) = runs.last_mut()
        && *last_style == style
        && last.end == range.start
    {
        last.end = range.end;
        return;
    }
    runs.push((range, style));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_names_are_weighted_but_parameters_are_not() {
        let styles = AssHighlightStyles;
        assert_eq!(
            styles.style("ass.tag").unwrap().font_weight,
            Some(FontWeight::SEMIBOLD)
        );
        assert_eq!(
            styles.style("ass.tag").unwrap().font_style,
            Some(FontStyle::Italic)
        );
        assert_eq!(
            styles.style("ass.escape").unwrap().font_weight,
            Some(FontWeight::SEMIBOLD)
        );
        assert_eq!(styles.style("ass.escape").unwrap().font_style, None);
        assert_eq!(
            styles.style("ass.error").unwrap().font_weight,
            Some(FontWeight::BOLD)
        );
        assert_eq!(
            styles.style("ass.error").unwrap().font_style,
            Some(FontStyle::Italic)
        );
        assert_eq!(styles.style("ass.param").unwrap().font_weight, None);
        assert_eq!(styles.style("ass.param").unwrap().font_style, None);
        assert_eq!(styles.style("ass.color").unwrap().font_weight, None);
        assert_eq!(styles.style("ass.punct").unwrap().font_weight, None);
    }

    struct TestStyles;

    impl HighlightStyleResolver for TestStyles {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            (name == "ass.tag").then(|| HighlightStyle {
                fade_out: Some(0.5),
                ..Default::default()
            })
        }
    }

    fn ranges(text: &str) -> Vec<Range<usize>> {
        resolve_styles(
            &override_tags::tokens(text),
            text.len(),
            &(0..text.len()),
            &TestStyles,
        )
        .into_iter()
        .map(|(range, _)| range)
        .collect()
    }

    #[test]
    fn runs_cover_the_whole_requested_range() {
        let text = r"{\i1}Hi";
        let runs = ranges(text);
        assert_eq!(runs.first().unwrap().start, 0);
        assert_eq!(runs.last().unwrap().end, text.len());
        for pair in runs.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
    }

    #[test]
    fn clipping_keeps_runs_inside_the_requested_range() {
        let text = r"{\i1}Hi";
        let runs = resolve_styles(
            &override_tags::tokens(text),
            text.len(),
            &(2..6),
            &TestStyles,
        );
        assert_eq!(runs.first().unwrap().0.start, 2);
        assert_eq!(runs.last().unwrap().0.end, 6);
        for (range, _) in &runs {
            assert!(range.start >= 2 && range.end <= 6);
        }
    }

    #[test]
    fn a_range_past_the_text_is_clamped() {
        let text = r"{\i1}";
        let runs = resolve_styles(
            &override_tags::tokens(text),
            text.len(),
            &(0..100),
            &TestStyles,
        );
        assert_eq!(runs.last().unwrap().0.end, text.len());
    }

    #[test]
    fn adjacent_runs_with_the_same_style_are_merged() {
        let spans = [
            (0..1, TagToken::Tag),
            (1..2, TagToken::Tag),
            (2..3, TagToken::Param),
            (3..4, TagToken::Tag),
        ];
        let runs = resolve_styles(&spans, 4, &(0..4), &TestStyles);
        assert_eq!(runs[0].0, 0..2);
        assert_eq!(runs[1].0, 2..3);
        assert_eq!(runs[2].0, 3..4);
    }
}
