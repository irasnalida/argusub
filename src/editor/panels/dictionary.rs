//! The dictionary panel beside the cue table: tokens and their CC-CEDICT meanings.

use std::time::Instant;

use gpui_kit::{AnyElement, Context, IntoElement, div, prelude::*, px, rgb};

use crate::{
    dictionary::{self, Dictionary, Token, is_han},
    subtitles::Cue,
    theme::*,
    trace::trace,
};

use super::Editor;

/// Tokens for the selected cue, kept until the selection or its text changes.
pub(in crate::editor) struct DictionaryCache {
    cue_id: u64,
    text: String,
    tokens: Vec<Token>,
}

impl Editor {
    /// Load CC-CEDICT in the background when the editor starts.
    pub(in crate::editor) fn ensure_dictionary(&mut self, cx: &mut Context<Self>) {
        if self.dictionary.is_some() || self.dictionary_error.is_some() || self.dictionary_loading {
            return;
        }

        self.dictionary_loading = true;
        let path = dictionary::default_path();
        cx.spawn(async move |this, cx| {
            let started = Instant::now();
            let loaded = cx
                .background_executor()
                .spawn(async move { Dictionary::load(&path) })
                .await;
            let _ = this.update(cx, |editor, cx| {
                editor.dictionary_loading = false;
                match loaded {
                    Ok(dictionary) => {
                        trace!(
                            "dictionary: {} entries in {}ms",
                            dictionary.len(),
                            started.elapsed().as_millis()
                        );
                        editor.dictionary = Some(std::sync::Arc::new(dictionary));
                        editor.dictionary_cache = None;
                    }
                    Err(error) => {
                        trace!("dictionary: {error}");
                        editor.dictionary_error = Some(error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::editor) fn dictionary_panel(&mut self) -> AnyElement {
        if let Some(error) = &self.dictionary_error {
            return message(format!("Could not load CC-CEDICT:\n{error}"), true);
        }

        let Some(dictionary) = self.dictionary.clone() else {
            let label = if self.dictionary_loading {
                "Loading CC-CEDICT…"
            } else {
                "Select this tab again to load CC-CEDICT."
            };
            return message(label.to_string(), false);
        };

        // Only the manually selected cue is looked up. The active cue under
        // the playhead changes on its own, and tokenizing it there made the
        // dictionary re-run on almost every playback frame.
        let Some((cue_id, text)) = self
            .dictionary_cue()
            .map(|cue| (cue.id, dictionary_text(cue).to_owned()))
        else {
            return message("Select a cue to see its words.".to_string(), false);
        };
        if text.trim().is_empty() {
            return message("This cue has no Chinese text.".to_string(), false);
        }

        let tokens = self.cached_dictionary_tokens(cue_id, &text, &dictionary);
        let mut list = div()
            .id("dictionary-tokens")
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let mut rows = 0;

        for token in tokens {
            if token.entries.is_empty() {
                if token.text.chars().any(is_han) {
                    list = list.child(unknown_row(&token.text));
                    rows += 1;
                }
                continue;
            }
            list = list.child(token_row(&token.text, dictionary.as_ref(), &token.entries));
            rows += 1;
        }

        if rows == 0 {
            return message("No dictionary words in this cue.".to_string(), false);
        }

        list.into_any_element()
    }

    fn cached_dictionary_tokens(
        &mut self,
        cue_id: u64,
        text: &str,
        dictionary: &Dictionary,
    ) -> &[Token] {
        let stale = self
            .dictionary_cache
            .as_ref()
            .is_none_or(|cache| cache.cue_id != cue_id || cache.text != text);
        if stale {
            let _bench = crate::bench::timer(crate::bench::Stat::DictionaryTokenizeTime);
            crate::bench::count(crate::bench::Stat::DictionaryTokenize);
            let tokens = dictionary.tokenize(text);
            crate::bench::add(crate::bench::Stat::DictionaryTokens, tokens.len() as u64);
            self.dictionary_cache = Some(DictionaryCache {
                cue_id,
                text: text.to_owned(),
                tokens,
            });
        }
        &self
            .dictionary_cache
            .as_ref()
            .expect("dictionary cache was just filled")
            .tokens
    }

    fn dictionary_cue(&self) -> Option<&Cue> {
        self.selected_ids
            .iter()
            .next()
            .and_then(|id| self.cues.iter().find(|cue| cue.id == *id))
    }
}

fn dictionary_text(cue: &Cue) -> &str {
    let source = cue.source_text();
    if source.chars().any(is_han) {
        source
    } else if cue.translation.chars().any(is_han) {
        &cue.translation
    } else {
        source
    }
}

fn token_row(word: &str, dictionary: &Dictionary, ids: &[u32]) -> AnyElement {
    let mut row = div()
        .flex_none()
        .flex()
        .flex_col()
        .gap_1()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .text_size(px(22.))
                .text_color(rgb(TEXT))
                .child(word.to_string()),
        );

    for entry in dictionary.entries(ids) {
        row = row.child(
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .text_sm()
                        .text_color(rgb(ACCENT_TEXT))
                        .child(entry.pinyin_display.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.))
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .child(entry.definitions_text()),
                ),
        );
    }

    row.into_any_element()
}

fn unknown_row(word: &str) -> AnyElement {
    div()
        .flex_none()
        .flex()
        .items_start()
        .gap_2()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(rgb(BORDER))
        .child(
            div()
                .text_size(px(16.))
                .text_color(rgb(TEXT))
                .child(word.to_string()),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(TEXT_DIM))
                .child("no CC-CEDICT entry"),
        )
        .into_any_element()
}

fn message(text: String, error: bool) -> AnyElement {
    div()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .px_4()
        .text_xs()
        .text_color(rgb(if error { 0xef4444 } else { TEXT_DIM }))
        .child(text)
        .into_any_element()
}
