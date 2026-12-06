//! Subtitle model plus SRT parsing helpers.

use std::borrow::Cow;

pub const DEFAULT_STYLE_NAME: &str = "Default";

/// Separates the source text from its translation in bilingual files.
///
/// SRT files use it as an in-band convention; ASS files written by argusub use
/// the same marker so a saved project round-trips both texts.
pub const BILINGUAL_SEPARATOR: &str = "<tr>";

/// Which text field of a cue the editor panel edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CueField {
    Source,
    Translation,
}

impl CueField {
    /// The name shown in the editor's header.
    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::Translation => "Translation",
        }
    }
}

/// Which text a writer should put into a subtitle file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextChoice {
    Source,
    Translation,
    Both,
}

impl TextChoice {
    pub fn label(self) -> &'static str {
        match self {
            Self::Source => "Source",
            Self::Translation => "Translation",
            Self::Both => "Both (source <tr> translation)",
        }
    }
}

/// Event data kept from an ASS file so a regenerated script can round-trip the
/// non-text fields and the style.
#[derive(Clone, Debug)]
pub struct AssCueMeta {
    /// Every `Dialogue` field in `Format:` order, including the original text.
    pub fields: Vec<String>,
    /// Text after the override blocks, as it appeared in the file.
    pub body: String,
    /// Whether `Cue::text` was edited and should replace `body`.
    pub source_dirty: bool,
}

#[derive(Clone, Debug)]
pub struct Cue {
    pub id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
    /// Plain source text, without ASS override blocks.
    pub text: String,
    /// Displayed translation, including its own leading `{...}` blocks.
    pub translation: String,
    pub style: String,
    /// Leading `{...}` override blocks for the source text.
    pub prefix: String,
    /// ASS event data; `None` for cues parsed from SRT.
    pub ass: Option<AssCueMeta>,
}

impl Cue {
    /// A generated cue, used by OCR and other tools.
    pub fn new(id: u64, start_ms: u64, end_ms: u64, text: impl Into<String>) -> Self {
        Self {
            id,
            start_ms,
            end_ms,
            text: text.into(),
            translation: String::new(),
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: String::new(),
            ass: None,
        }
    }

    /// Text the cue editor shows for `field`: the source field includes the
    /// leading override blocks, so visual tools' tags are visible and editable.
    pub fn editor_text(&self, field: CueField) -> String {
        match field {
            CueField::Source => format!("{}{}", self.prefix, self.source_text()),
            CueField::Translation => self.translation.clone(),
        }
    }

    /// Replaces the editor text, moving leading override blocks into `prefix`.
    pub fn set_editor_text(&mut self, field: CueField, text: String) {
        match field {
            CueField::Source => {
                let (prefix, body) = split_ass_prefix(&text);
                self.prefix = prefix;
                self.text = body;
                if let Some(meta) = &mut self.ass {
                    meta.source_dirty = true;
                }
            }
            CueField::Translation => self.translation = text,
        }
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }

    pub fn cps(&self) -> Option<u64> {
        let duration_ms = self.duration_ms();
        if duration_ms == 0 {
            return None;
        }
        let chars = strip_ass_text(self.render_text()).chars().count() as u64;
        Some((chars.saturating_mul(1_000) + duration_ms / 2) / duration_ms)
    }

    /// Text the source field renders, before inline overrides: the original
    /// file body when untouched, else the editor text.
    pub fn source_text(&self) -> &str {
        match &self.ass {
            Some(meta) if !meta.source_dirty => &meta.body,
            _ => &self.text,
        }
    }

    /// Text the table shows: the translation when there is one, else the source.
    /// For an untouched ASS cue this is the original body, tags included, so a
    /// regenerated script still renders the file's inline styling.
    pub fn render_text(&self) -> &str {
        if !self.translation.is_empty() {
            return &self.translation;
        }
        self.source_text()
    }

    /// Text to put in an ASS event for `choice`, including each field's leading
    /// override blocks.
    ///
    /// The source prefix is only used when the source is written. A translation
    /// carries its own leading overrides, which is where the visual tools and
    /// inline formatting write.
    pub fn event_text(&self, choice: TextChoice) -> Cow<'_, str> {
        let source = || format!("{}{}", self.prefix, self.source_text());
        match choice {
            TextChoice::Source => Cow::Owned(source()),
            TextChoice::Translation => {
                if self.translation.is_empty() {
                    Cow::Owned(source())
                } else {
                    Cow::Borrowed(&self.translation)
                }
            }
            TextChoice::Both => {
                let source = source();
                if self.translation.is_empty() {
                    Cow::Owned(source)
                } else if source.is_empty() {
                    // A translation-only document should not save with a
                    // leading separator.
                    Cow::Borrowed(&self.translation)
                } else {
                    Cow::Owned(format!(
                        "{}{}{}",
                        source, BILINGUAL_SEPARATOR, self.translation
                    ))
                }
            }
        }
    }
}

/// `HH:MM:SS,mmm` (SRT style).
pub fn format_ts(ms: u64) -> String {
    let h = ms / 3_600_000;
    let m = (ms / 60_000) % 60;
    let s = (ms / 1000) % 60;
    let r = ms % 1000;
    format!("{h:02}:{m:02}:{s:02},{r:03}")
}

/// Parses `HH:MM:SS,mmm` and the ASS `H:MM:SS.cc` form.
pub(crate) fn parse_srt_time(raw: &str) -> Option<u64> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (hms, frac) = if let Some((a, b)) = raw.rsplit_once(',') {
        (a, b)
    } else if let Some((a, b)) = raw.rsplit_once('.') {
        (a, b)
    } else {
        (raw, "0")
    };
    let parts = hms
        .split(':')
        .map(|p| p.trim().parse::<u64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let (h, m, s) = match parts.as_slice() {
        [h, m, s] => (*h, *m, *s),
        [m, s] => (0, *m, *s),
        [s] => (0, 0, *s),
        _ => return None,
    };
    let mut frac_digits: String = frac.chars().filter(|c| c.is_ascii_digit()).collect();
    if frac_digits.is_empty() {
        frac_digits.push('0');
    }
    frac_digits.truncate(3);
    while frac_digits.len() < 3 {
        frac_digits.push('0');
    }
    let ms = frac_digits.parse::<u64>().ok()?;
    Some(h * 3_600_000 + m * 60_000 + s * 1000 + ms)
}

/// Splits `source<tr>translation` at the first separator, preserving the text.
pub(crate) fn split_translation(text: &str) -> (String, String) {
    let lower = text.to_ascii_lowercase();
    match lower.find(BILINGUAL_SEPARATOR) {
        Some(index) => (
            text[..index].to_string(),
            text[index + BILINGUAL_SEPARATOR.len()..].to_string(),
        ),
        None => (text.to_string(), String::new()),
    }
}

/// Converts the SRT HTML subset written by the exporter back into ASS overrides.
fn srt_html_to_ass(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(end) = after.find('>') else {
            out.push_str(after);
            return out;
        };
        let tag = &after[1..end];
        let lower = tag.to_ascii_lowercase();
        let (name, closing) = match lower.strip_prefix('/') {
            Some(name) => (name.trim(), true),
            None => (lower.as_str(), false),
        };
        match name {
            "b" | "i" | "u" | "s" => {
                out.push('{');
                out.push('\\');
                out.push_str(name);
                out.push(if closing { '0' } else { '1' });
                out.push('}');
            }
            _ => out.push_str(&after[..=end]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Parses SRT, including the `source<tr>translation` convention.
pub fn parse_srt(input: &str) -> Vec<Cue> {
    let input = input
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut cues = Vec::new();
    for block in input.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        let mut lines = block.lines();
        let first = lines.next().unwrap_or("").trim();
        let time_line = if first.contains("-->") {
            first
        } else {
            match lines.next() {
                Some(line) => line.trim(),
                None => continue,
            }
        };
        let (start_raw, end_raw) = match time_line.split_once("-->") {
            Some(pair) => pair,
            None => continue,
        };
        let end_token = end_raw.split_whitespace().next().unwrap_or("");
        let (Some(start_ms), Some(end_ms)) = (parse_srt_time(start_raw), parse_srt_time(end_token))
        else {
            continue;
        };
        let raw_text = lines.collect::<Vec<_>>().join("\n");
        let (text, translation) = split_translation(raw_text.trim());
        let text = srt_html_to_ass(text.trim());
        let translation = srt_html_to_ass(translation.trim());
        let id = cues.len() as u64 + 1;
        cues.push(Cue {
            id,
            start_ms,
            end_ms: end_ms.max(start_ms),
            text,
            translation,
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: String::new(),
            ass: None,
        });
    }
    cues
}

/// Index of the cue that contains `ms`, if any.
#[cfg(test)]
pub fn active_cue(cues: &[Cue], ms: u64) -> Option<usize> {
    let found = cues.iter().position(|c| ms >= c.start_ms && ms < c.end_ms);
    let scanned = found.map_or(cues.len(), |index| index + 1);
    crate::bench::add(crate::bench::Stat::CuesScanned, scanned as u64);
    found
}

/// Splits leading `{...}` override blocks from the remaining ASS event text.
pub(crate) fn split_ass_prefix(text: &str) -> (String, String) {
    let mut rest = text;
    let mut prefix = String::new();
    loop {
        let trimmed = rest.trim_start_matches([' ', '\t']);
        if !trimmed.starts_with('{') {
            break;
        }
        let Some(end) = trimmed.find('}') else {
            break;
        };
        prefix.push_str(&trimmed[..=end]);
        rest = &trimmed[end + 1..];
    }
    (prefix, rest.to_string())
}

/// Plain text for the cue table: drops `{...}` override blocks and vector drawings, and turns
/// `\N` / `\n` / `\h` into spaces.
pub fn strip_ass_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut drawing = false;
    while let Some(c) = chars.next() {
        match c {
            '{' => {
                let mut block = String::new();
                for b in chars.by_ref() {
                    if b == '}' {
                        break;
                    }
                    block.push(b);
                }
                // `\p1`..`\p9` starts a vector drawing, `\p0` ends it.
                if let Some(pos) = block.rfind("\\p") {
                    let digits: String = block[pos + 2..]
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect();
                    if let Ok(level) = digits.parse::<u32>() {
                        drawing = level > 0;
                    }
                }
            }
            '\\' => match chars.peek() {
                Some('N' | 'n' | 'h') => {
                    chars.next();
                    if !drawing && !out.ends_with(' ') {
                        out.push(' ');
                    }
                }
                _ => {
                    if !drawing {
                        out.push('\\');
                    }
                }
            },
            _ if drawing => {}
            _ => out.push(c),
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt_with_translation() {
        let input = "\u{feff}1\r\n00:00:01,000 --> 00:00:03,500\r\nHello<tr>Hola\r\n\r\n2\r\n00:00:04,000 --> 00:00:05,000\r\nWorld\r\n";
        let cues = parse_srt(input);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].text, "Hello");
        assert_eq!(cues[0].translation, "Hola");
        assert_eq!(cues[1].translation, "");
        assert_eq!(cues[1].start_ms, 4_000);
    }

    #[test]
    fn parses_srt_html_tags_into_ass_overrides() {
        let input = "1\n00:00:01,000 --> 00:00:02,000\n<i>Hello</i> <b>world</b>\n";
        let cues = parse_srt(input);
        assert_eq!(cues[0].text, "{\\i1}Hello{\\i0} {\\b1}world{\\b0}");
        assert_eq!(strip_ass_text(&cues[0].text), "Hello world");
    }

    #[test]
    fn cps_uses_rendered_text_and_rounds() {
        let mut cue = Cue {
            id: 1,
            start_ms: 0,
            end_ms: 2_000,
            text: "{\\i1}Hello".to_string(),
            translation: String::new(),
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: String::new(),
            ass: None,
        };
        assert_eq!(cue.cps(), Some(3));

        cue.translation = "Hola".into();
        assert_eq!(cue.cps(), Some(2));

        cue.end_ms = cue.start_ms;
        assert_eq!(cue.cps(), None);
    }

    #[test]
    fn cue_field_reads_and_writes_both_texts() {
        let mut cue = Cue {
            id: 1,
            start_ms: 0,
            end_ms: 1_000,
            text: "Hello".to_string(),
            translation: String::new(),
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: String::new(),
            ass: None,
        };
        assert_eq!(cue.editor_text(CueField::Source), "Hello");
        assert_eq!(cue.editor_text(CueField::Translation), "");

        cue.set_editor_text(CueField::Translation, "Hola".to_string());
        assert_eq!(cue.translation, "Hola");
        assert_eq!(cue.render_text(), "Hola");

        cue.set_editor_text(CueField::Source, "{\\pos(1,2)}Hello!".to_string());
        assert_eq!(cue.prefix, "{\\pos(1,2)}");
        assert_eq!(cue.text, "Hello!");
        assert_eq!(cue.editor_text(CueField::Source), "{\\pos(1,2)}Hello!");
    }

    #[test]
    fn preserves_input_cue_order() {
        let input =
            "1\n00:00:04,000 --> 00:00:05,000\nSecond\n\n2\n00:00:01,000 --> 00:00:02,000\nFirst\n";
        let cues = parse_srt(input);
        assert_eq!(cues[0].text, "Second");
        assert_eq!(cues[1].text, "First");
    }

    #[test]
    fn active_cue_is_end_exclusive() {
        let cues = parse_srt("1\n00:00:01,000 --> 00:00:02,000\nHello\n");
        assert_eq!(active_cue(&cues, 999), None);
        assert_eq!(active_cue(&cues, 1_000), Some(0));
        assert_eq!(active_cue(&cues, 1_999), Some(0));
        assert_eq!(active_cue(&cues, 2_000), None);
    }

    #[test]
    fn ass_cue_renders_original_body_until_edited() {
        let mut cue = Cue {
            id: 1,
            start_ms: 0,
            end_ms: 1_000,
            text: "Hello".to_string(),
            translation: String::new(),
            style: DEFAULT_STYLE_NAME.to_string(),
            prefix: "{\\i1}".to_string(),
            ass: Some(AssCueMeta {
                fields: Vec::new(),
                body: "Hello {\\b1}world".to_string(),
                source_dirty: false,
            }),
        };
        assert_eq!(cue.render_text(), "Hello {\\b1}world");

        cue.text = "Edited".to_string();
        if let Some(meta) = &mut cue.ass {
            meta.source_dirty = true;
        }
        assert_eq!(cue.render_text(), "Edited");

        cue.translation = "Hola".to_string();
        assert_eq!(cue.render_text(), "Hola");
    }

    #[test]
    fn ass_text_drops_overrides_and_drawings() {
        assert_eq!(strip_ass_text("{\\i1}Hello\\Nworld"), "Hello world");
        assert_eq!(strip_ass_text("{\\p1}m 0 0 l 10 0{\\p0}"), "");
    }

    #[test]
    fn event_text_picks_source_translation_or_both() {
        let mut cue = Cue::new(1, 0, 1_000, "Hello");
        cue.translation = "Hola".to_string();

        assert_eq!(cue.event_text(TextChoice::Source), "Hello");
        assert_eq!(cue.event_text(TextChoice::Translation), "Hola");
        assert_eq!(cue.event_text(TextChoice::Both), "Hello<tr>Hola");

        cue.translation.clear();
        assert_eq!(cue.event_text(TextChoice::Translation), "Hello");
        assert_eq!(cue.event_text(TextChoice::Both), "Hello");

        // Translation-only cues save the translation without a leading `<tr>`.
        cue.text.clear();
        cue.prefix.clear();
        cue.translation = "Hola".to_string();
        assert_eq!(cue.event_text(TextChoice::Both), "Hola");
    }
}
