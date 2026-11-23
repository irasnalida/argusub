//! CC-CEDICT loading, pinyin display, and dictionary-based tokenization.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

/// The CC-CEDICT file, copied to `%LOCALAPPDATA%\Argusub\cedict_ts.u8`.
pub fn default_path() -> PathBuf {
    if let Some(path) = std::env::var_os("ARGUSUB_CEDICT") {
        return PathBuf::from(path);
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Argusub")
        .join("cedict_ts.u8")
}

/// One CC-CEDICT line. Readings stay separate; the same headword can have
/// several entries with different pinyin and meanings.
pub struct Entry {
    pub traditional: Box<str>,
    pub simplified: Box<str>,
    /// Numeric pinyin from CC-CEDICT, kept for search.
    #[allow(dead_code)]
    pub pinyin: Box<str>,
    /// Tone-marked pinyin for display.
    pub pinyin_display: Box<str>,
    pub definitions: Vec<Box<str>>,
}

impl Entry {
    pub fn definitions_text(&self) -> String {
        self.definitions
            .iter()
            .map(|definition| definition.as_ref())
            .collect::<Vec<_>>()
            .join("; ")
    }
}

/// A token with the CC-CEDICT entries that match its word.
pub struct Token {
    pub text: String,
    /// Unicode character range in the source text, for future highlighting.
    #[allow(dead_code)]
    pub start: usize,
    #[allow(dead_code)]
    pub end: usize,
    pub entries: Vec<u32>,
}

pub struct Dictionary {
    entries: Vec<Entry>,
    /// Simplified and traditional headwords both point at the same entries.
    index: HashMap<Box<str>, Vec<u32>>,
    /// Longest headword, in characters; bounds the tokenizer lookahead.
    max_headword_chars: usize,
}

impl Dictionary {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|error| format!("reading {}: {error}", path.display()))?;
        let entries = parse_entries(&text)?;

        let mut index: HashMap<Box<str>, Vec<u32>> = HashMap::new();
        for (id, entry) in entries.iter().enumerate() {
            let id = id as u32;
            push_headword(&mut index, &entry.simplified, id);
            if entry.traditional != entry.simplified {
                push_headword(&mut index, &entry.traditional, id);
            }
        }

        let max_headword_chars = entries
            .iter()
            .map(|entry| {
                entry
                    .simplified
                    .chars()
                    .count()
                    .max(entry.traditional.chars().count())
            })
            .max()
            .unwrap_or(0);

        Ok(Self {
            entries,
            index,
            max_headword_chars,
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn entries(&self, ids: &[u32]) -> impl Iterator<Item = &Entry> {
        ids.iter().map(|id| &self.entries[*id as usize])
    }

    pub fn lookup(&self, word: &str) -> &[u32] {
        self.index.get(word).map(Vec::as_slice).unwrap_or_default()
    }

    /// Forward maximum matching over CC-CEDICT headwords. Unknown characters
    /// become single-character tokens, so the whole sentence is preserved.
    pub fn tokenize(&self, text: &str) -> Vec<Token> {
        let mut tokens = Vec::new();
        self.longest_match(text, 0, &mut tokens);
        tokens
    }

    fn longest_match(&self, word: &str, base_start: usize, tokens: &mut Vec<Token>) {
        let characters: Vec<char> = word.chars().collect();
        let mut index = 0;

        while index < characters.len() {
            let max_len = self
                .max_headword_chars
                .min(characters.len().saturating_sub(index));
            let mut matched = None;

            for len in (1..=max_len).rev() {
                let candidate: String = characters[index..index + len].iter().collect();
                let entries = self.lookup(&candidate);
                if !entries.is_empty() {
                    matched = Some((len, candidate, entries.to_vec()));
                    break;
                }
            }

            if let Some((len, text, entries)) = matched {
                tokens.push(Token {
                    text,
                    start: base_start + index,
                    end: base_start + index + len,
                    entries,
                });
                index += len;
            } else {
                tokens.push(Token {
                    text: characters[index].to_string(),
                    start: base_start + index,
                    end: base_start + index + 1,
                    entries: Vec::new(),
                });
                index += 1;
            }
        }
    }
}

fn push_headword(index: &mut HashMap<Box<str>, Vec<u32>>, headword: &str, id: u32) {
    let ids = index.entry(headword.into()).or_default();
    if ids.last().copied() != Some(id) {
        ids.push(id);
    }
}

fn parse_entries(text: &str) -> Result<Vec<Entry>, String> {
    let mut entries = Vec::with_capacity(125_000);

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        // traditional simplified [pin1 yin1] /definition/definition/
        let Some((head, rest)) = line.split_once('/') else {
            continue;
        };
        let Some((characters, pinyin)) = head.split_once('[') else {
            continue;
        };
        let mut words = characters.split_whitespace();
        let (Some(traditional), Some(simplified)) = (words.next(), words.next()) else {
            continue;
        };
        let pinyin = pinyin.trim();
        let pinyin = pinyin.strip_suffix(']').unwrap_or(pinyin).trim();
        if pinyin.is_empty() {
            continue;
        }
        let definitions: Vec<Box<str>> = rest
            .split('/')
            .filter(|definition| !definition.is_empty())
            .map(Box::from)
            .collect();
        if definitions.is_empty() {
            continue;
        }

        entries.push(Entry {
            traditional: traditional.into(),
            simplified: simplified.into(),
            pinyin: pinyin.into(),
            pinyin_display: pinyin_display(pinyin).into(),
            definitions,
        });
    }

    if entries.is_empty() {
        return Err("no CC-CEDICT entries found".to_string());
    }
    Ok(entries)
}

/// True for CJK unified ideographs, including the common extensions.
pub fn is_han(character: char) -> bool {
    matches!(
        character,
        '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{f900}'..='\u{faff}'
            | '\u{20000}'..='\u{2fa1f}'
    )
}

fn pinyin_display(pinyin: &str) -> String {
    pinyin
        .split_whitespace()
        .map(display_syllable)
        .collect::<Vec<_>>()
        .join(" ")
}

fn display_syllable(syllable: &str) -> String {
    let normalized = syllable.replace("u:", "ü").replace('v', "ü");
    let mut characters: Vec<char> = normalized.chars().collect();
    let tone = characters
        .last()
        .and_then(|character| character.to_digit(10));
    if tone.is_some() {
        characters.pop();
    }
    let tone = tone.unwrap_or(5);

    if (1..=4).contains(&tone)
        && let Some(index) = tone_vowel(&characters)
        && let Some(marked) = tone_mark(characters[index], tone)
    {
        characters[index] = marked;
    }

    characters.into_iter().collect()
}

/// The vowel that takes the tone mark: a, then e, then o, then the last of i/u/ü.
fn tone_vowel(characters: &[char]) -> Option<usize> {
    characters
        .iter()
        .position(|character| matches!(character, 'a' | 'A'))
        .or_else(|| {
            characters
                .iter()
                .position(|character| matches!(character, 'e' | 'E'))
        })
        .or_else(|| {
            characters
                .iter()
                .position(|character| matches!(character, 'o' | 'O'))
        })
        .or_else(|| {
            characters
                .iter()
                .rposition(|character| matches!(character, 'i' | 'I' | 'u' | 'U' | 'ü' | 'Ü'))
        })
}

fn tone_mark(vowel: char, tone: u32) -> Option<char> {
    Some(match (vowel, tone) {
        ('a', 1) => 'ā',
        ('a', 2) => 'á',
        ('a', 3) => 'ǎ',
        ('a', 4) => 'à',
        ('e', 1) => 'ē',
        ('e', 2) => 'é',
        ('e', 3) => 'ě',
        ('e', 4) => 'è',
        ('i', 1) => 'ī',
        ('i', 2) => 'í',
        ('i', 3) => 'ǐ',
        ('i', 4) => 'ì',
        ('o', 1) => 'ō',
        ('o', 2) => 'ó',
        ('o', 3) => 'ǒ',
        ('o', 4) => 'ò',
        ('u', 1) => 'ū',
        ('u', 2) => 'ú',
        ('u', 3) => 'ǔ',
        ('u', 4) => 'ù',
        ('ü', 1) => 'ǖ',
        ('ü', 2) => 'ǘ',
        ('ü', 3) => 'ǚ',
        ('ü', 4) => 'ǜ',
        ('A', 1) => 'Ā',
        ('A', 2) => 'Á',
        ('A', 3) => 'Ǎ',
        ('A', 4) => 'À',
        ('E', 1) => 'Ē',
        ('E', 2) => 'É',
        ('E', 3) => 'Ě',
        ('E', 4) => 'È',
        ('I', 1) => 'Ī',
        ('I', 2) => 'Í',
        ('I', 3) => 'Ǐ',
        ('I', 4) => 'Ì',
        ('O', 1) => 'Ō',
        ('O', 2) => 'Ó',
        ('O', 3) => 'Ǒ',
        ('O', 4) => 'Ò',
        ('U', 1) => 'Ū',
        ('U', 2) => 'Ú',
        ('U', 3) => 'Ǔ',
        ('U', 4) => 'Ù',
        ('Ü', 1) => 'Ǖ',
        ('Ü', 2) => 'Ǘ',
        ('Ü', 3) => 'Ǚ',
        ('Ü', 4) => 'Ǜ',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# CC-CEDICT sample
愛 爱 [ai4] /to love/affection/to be fond of/
行 行 [xing2] /to walk/to go/
行 行 [hang2] /row/line/
好 好 [hao3] /good/well/
";

    #[test]
    fn parses_entries_and_indexes_both_scripts() {
        let entries = parse_entries(SAMPLE).unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].traditional.as_ref(), "愛");
        assert_eq!(entries[0].simplified.as_ref(), "爱");
        assert_eq!(entries[0].pinyin_display.as_ref(), "ài");
        assert_eq!(entries[0].definitions.len(), 3);

        let mut index = HashMap::new();
        for (id, entry) in entries.iter().enumerate() {
            push_headword(&mut index, &entry.simplified, id as u32);
            if entry.traditional != entry.simplified {
                push_headword(&mut index, &entry.traditional, id as u32);
            }
        }
        assert_eq!(index.get("爱").unwrap(), &[0]);
        assert_eq!(index.get("愛").unwrap(), &[0]);
        assert_eq!(index.get("行").unwrap(), &[1, 2]);
    }

    #[test]
    fn converts_pinyin_tones() {
        assert_eq!(pinyin_display("ni3 hao3"), "nǐ hǎo");
        assert_eq!(pinyin_display("lu:4"), "lǜ");
        assert_eq!(pinyin_display("nu:3"), "nǚ");
        assert_eq!(pinyin_display("ma5"), "ma");
        assert_eq!(pinyin_display("shi4"), "shì");
        assert_eq!(pinyin_display("liu2"), "liú");
        assert_eq!(pinyin_display("gui4"), "guì");
        assert_eq!(pinyin_display("er2"), "ér");
        assert_eq!(pinyin_display("A1"), "Ā");
    }

    #[test]
    fn identifies_han_characters() {
        assert!(is_han('爱'));
        assert!(!is_han('a'));
        assert!(!is_han('，'));
    }

    #[test]
    fn tokenizes_with_longest_matches() {
        let entries = parse_entries(SAMPLE).unwrap();
        let mut index = HashMap::new();
        for (id, entry) in entries.iter().enumerate() {
            push_headword(&mut index, &entry.simplified, id as u32);
            if entry.traditional != entry.simplified {
                push_headword(&mut index, &entry.traditional, id as u32);
            }
        }
        let max_headword_chars = entries
            .iter()
            .map(|entry| {
                entry
                    .simplified
                    .chars()
                    .count()
                    .max(entry.traditional.chars().count())
            })
            .max()
            .unwrap_or(0);
        let dictionary = Dictionary {
            entries,
            index,
            max_headword_chars,
        };

        let tokens = dictionary.tokenize("爱");
        assert_eq!(tokens.len(), 1);
        assert_eq!(tokens[0].text, "爱");
        assert!(!tokens[0].entries.is_empty());

        let text = "我爱你";
        let tokens = dictionary.tokenize(text);
        assert_eq!(
            tokens
                .iter()
                .map(|token| token.text.as_str())
                .collect::<String>(),
            text
        );
        assert!(
            tokens
                .iter()
                .any(|token| token.text == "爱" && !token.entries.is_empty())
        );
    }
}
