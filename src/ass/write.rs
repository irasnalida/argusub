//! Subtitle writers used by Save and Export.
//!
//! ASS/SSA keep the original script skeleton; SRT and TXT are generated from
//! the cue model. The text written is chosen with [`TextChoice`]: Save writes
//! both fields joined by `<tr>` so a project round-trips, while Export can
//! write just one of them.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use encoding_rs::{
    BIG5, EUC_JP, EUC_KR, GB18030, SHIFT_JIS, UTF_8, UTF_16BE, UTF_16LE, WINDOWS_874, WINDOWS_1250,
    WINDOWS_1251, WINDOWS_1252, WINDOWS_1253, WINDOWS_1254, WINDOWS_1255, WINDOWS_1256,
    WINDOWS_1257, WINDOWS_1258,
};

use super::AssScript;
use crate::subtitles::{Cue, DEFAULT_STYLE_NAME, TextChoice, format_ts};

/// A subtitle format that can be written by the save/export paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubtitleFormat {
    Ass,
    Ssa,
    Srt,
    Txt,
}

impl SubtitleFormat {
    /// Formats offered by the Export dialog. SSA is only used when saving an
    /// SSA script back to its own format.
    pub const ALL: [Self; 3] = [Self::Ass, Self::Srt, Self::Txt];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ass => "ASS Subtitles (*.ass)",
            Self::Ssa => "SSA Subtitles (*.ssa)",
            Self::Srt => "SubRip Subtitles (*.srt)",
            Self::Txt => "Plain Text (*.txt)",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Ass => "ass",
            Self::Ssa => "ssa",
            Self::Srt => "srt",
            Self::Txt => "txt",
        }
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "ass" => Some(Self::Ass),
            "ssa" => Some(Self::Ssa),
            "srt" => Some(Self::Srt),
            "txt" => Some(Self::Txt),
            _ => None,
        }
    }

    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|extension| extension.to_str())
            .and_then(Self::from_extension)
    }
}

/// Text encodings offered by Export. The first entry is the default and, like
/// Aegisub, writes a BOM where the target encoding can represent one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Windows1252,
    Windows1250,
    Windows1251,
    Windows1253,
    Windows1254,
    Windows1255,
    Windows1256,
    Windows1257,
    Windows1258,
    Windows874,
    ShiftJis,
    EucJp,
    Gb18030,
    Big5,
    EucKr,
}

impl TextEncoding {
    pub const ALL: [Self; 18] = [
        Self::Utf8,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Windows1252,
        Self::Windows1250,
        Self::Windows1251,
        Self::Windows1253,
        Self::Windows1254,
        Self::Windows1255,
        Self::Windows1256,
        Self::Windows1257,
        Self::Windows1258,
        Self::Windows874,
        Self::ShiftJis,
        Self::EucJp,
        Self::Gb18030,
        Self::Big5,
        Self::EucKr,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "Unicode (UTF-8)",
            Self::Utf16Le => "Unicode (UTF-16LE)",
            Self::Utf16Be => "Unicode (UTF-16BE)",
            Self::Windows1252 => "Western (Windows-1252)",
            Self::Windows1250 => "Central European (Windows-1250)",
            Self::Windows1251 => "Cyrillic (Windows-1251)",
            Self::Windows1253 => "Greek (Windows-1253)",
            Self::Windows1254 => "Turkish (Windows-1254)",
            Self::Windows1255 => "Hebrew (Windows-1255)",
            Self::Windows1256 => "Arabic (Windows-1256)",
            Self::Windows1257 => "Baltic (Windows-1257)",
            Self::Windows1258 => "Vietnamese (Windows-1258)",
            Self::Windows874 => "Thai (Windows-874)",
            Self::ShiftJis => "Japanese (Shift_JIS)",
            Self::EucJp => "Japanese (EUC-JP)",
            Self::Gb18030 => "Chinese Simplified (GB18030)",
            Self::Big5 => "Chinese Traditional (Big5)",
            Self::EucKr => "Korean (EUC-KR)",
        }
    }

    fn encoding(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::Utf8 => UTF_8,
            Self::Utf16Le => UTF_16LE,
            Self::Utf16Be => UTF_16BE,
            Self::Windows1252 => WINDOWS_1252,
            Self::Windows1250 => WINDOWS_1250,
            Self::Windows1251 => WINDOWS_1251,
            Self::Windows1253 => WINDOWS_1253,
            Self::Windows1254 => WINDOWS_1254,
            Self::Windows1255 => WINDOWS_1255,
            Self::Windows1256 => WINDOWS_1256,
            Self::Windows1257 => WINDOWS_1257,
            Self::Windows1258 => WINDOWS_1258,
            Self::Windows874 => WINDOWS_874,
            Self::ShiftJis => SHIFT_JIS,
            Self::EucJp => EUC_JP,
            Self::Gb18030 => GB18030,
            Self::Big5 => BIG5,
            Self::EucKr => EUC_KR,
        }
    }

    /// Encodes `text` with CRLF line endings, optionally prefixed by a BOM.
    /// The flag reports whether any character had to be replaced.
    pub fn encode(self, text: &str) -> (Vec<u8>, bool) {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = normalized.replace('\n', "\r\n");
        match self {
            Self::Utf8 => {
                let mut bytes = Vec::with_capacity(3 + text.len());
                bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
                bytes.extend_from_slice(text.as_bytes());
                (bytes, false)
            }
            // encoding_rs has no UTF-16 encoders (their output encoding is
            // UTF-8), so the two schemes are written directly.
            Self::Utf16Le => (encode_utf16(&text, true), false),
            Self::Utf16Be => (encode_utf16(&text, false), false),
            _ => {
                let (body, _, had_errors) = self.encoding().encode(&text);
                (body.into_owned(), had_errors)
            }
        }
    }
}

fn encode_utf16(text: &str, little_endian: bool) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(if little_endian {
        &[0xFF, 0xFE]
    } else {
        &[0xFE, 0xFF]
    });
    for unit in text.encode_utf16() {
        let pair = if little_endian {
            unit.to_le_bytes()
        } else {
            unit.to_be_bytes()
        };
        bytes.extend_from_slice(&pair);
    }
    bytes
}

/// How a file is produced: Save keeps project data, Export leaves it behind.
#[derive(Clone, Copy, Debug)]
pub struct WriteOptions {
    pub format: SubtitleFormat,
    pub encoding: TextEncoding,
    pub text: TextChoice,
    pub fix_styles: bool,
    /// Export mode filters project-only sections from ASS tails.
    pub export: bool,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self {
            format: SubtitleFormat::Ass,
            encoding: TextEncoding::Utf8,
            text: TextChoice::Both,
            fix_styles: false,
            export: false,
        }
    }
}

/// Result of a write, so the status bar can mention a lossy encoding.
#[derive(Clone, Copy, Debug, Default)]
pub struct WriteReport {
    pub had_encoding_errors: bool,
}

/// Writes `cues` to `path` using the requested format and encoding.
pub fn write_subtitles(
    path: &Path,
    builder: &AssScript,
    cues: &[Cue],
    options: &WriteOptions,
) -> Result<WriteReport> {
    let fixed;
    let cues = if options.fix_styles {
        fixed = apply_fix_styles(cues, builder);
        fixed.as_slice()
    } else {
        cues
    };

    let text = match options.format {
        SubtitleFormat::Ass => render_ass(builder, cues, options),
        SubtitleFormat::Ssa => {
            if !is_ssa(builder) {
                bail!(
                    "Saving an ASS script as SSA is not supported yet; choose .ass \
                     or save the original .ssa file"
                );
            }
            render_ass(builder, cues, options)
        }
        SubtitleFormat::Srt => render_srt(cues, options.text),
        SubtitleFormat::Txt => render_txt(cues, builder, options.text),
    };

    let (bytes, had_encoding_errors) = options.encoding.encode(&text);
    write_file(path, &bytes)?;
    Ok(WriteReport {
        had_encoding_errors,
    })
}

/// Appends `fallback`'s extension when the chosen path has none, and resolves
/// the writer from the final extension.
pub fn resolve_path(path: PathBuf, fallback: SubtitleFormat) -> Result<(PathBuf, SubtitleFormat)> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if extension.is_empty() {
        return Ok((path.with_extension(fallback.extension()), fallback));
    }
    match SubtitleFormat::from_extension(extension) {
        Some(format) => Ok((path, format)),
        None => bail!("unsupported subtitle format: .{extension}"),
    }
}

/// `stem.ext`, defaulting an empty stem to `Untitled`.
pub fn suggested_name(stem: &str, format: SubtitleFormat) -> String {
    let stem = stem.trim();
    let stem = if stem.is_empty() { "Untitled" } else { stem };
    format!("{stem}.{}", format.extension())
}

/// Whether the current file can be saved in `format` without losing data.
///
/// The SRT check mirrors Aegisub: no attachments, every cue on `Default`, and
/// only bold/italic/underline/strikeout overrides.
pub fn can_save(format: SubtitleFormat, builder: &AssScript, cues: &[Cue]) -> bool {
    match format {
        SubtitleFormat::Ass | SubtitleFormat::Ssa | SubtitleFormat::Txt => true,
        SubtitleFormat::Srt => !has_attachments(builder) && cues.iter().all(srt_compatible),
    }
}

fn render_ass(builder: &AssScript, cues: &[Cue], options: &WriteOptions) -> String {
    if options.export {
        builder.render_export(cues, options.text)
    } else {
        builder.render_with(cues, true, options.text)
    }
}

fn apply_fix_styles(cues: &[Cue], builder: &AssScript) -> Vec<Cue> {
    let known: Vec<String> = builder
        .styles()
        .styles
        .iter()
        .map(|style| style.name().to_ascii_lowercase())
        .collect();
    let mut cues = cues.to_vec();
    for cue in &mut cues {
        if cue.style.is_empty() {
            continue;
        }
        if !known
            .iter()
            .any(|style| style.eq_ignore_ascii_case(&cue.style))
        {
            cue.style = DEFAULT_STYLE_NAME.to_string();
        }
    }
    cues
}

fn is_ssa(builder: &AssScript) -> bool {
    builder
        .script_info("ScriptType")
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("v4.00"))
        || builder
            .styles()
            .format
            .iter()
            .any(|field| field.eq_ignore_ascii_case("TertiaryColour"))
}

fn has_attachments(builder: &AssScript) -> bool {
    let mut section = "";
    for line in builder.tail.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed;
            continue;
        }
        if !trimmed.is_empty()
            && !trimmed.starts_with(';')
            && (section.eq_ignore_ascii_case("[Fonts]")
                || section.eq_ignore_ascii_case("[Graphics]"))
        {
            return true;
        }
    }
    false
}

fn srt_compatible(cue: &Cue) -> bool {
    if !cue.style.is_empty() && !cue.style.eq_ignore_ascii_case(DEFAULT_STYLE_NAME) {
        return false;
    }
    let text = format!("{}{}", cue.prefix, cue.text_for(TextChoice::Both));
    overrides_supported(&text)
}

fn overrides_supported(text: &str) -> bool {
    let mut rest = text;
    while let Some(start) = rest.find('{') {
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            return true;
        };
        for (name, _) in tags(&after[..end]) {
            if !matches!(name.as_str(), "b" | "i" | "u" | "s") {
                return false;
            }
        }
        rest = &after[end + 1..];
    }
    true
}

/// A timed line in the form the SRT writer expects: ASS text, not yet converted.
#[derive(Clone, Debug)]
struct ExportCue {
    start_ms: u64,
    end_ms: u64,
    text: String,
}

fn render_srt(cues: &[Cue], choice: TextChoice) -> String {
    let mut events: Vec<ExportCue> = cues
        .iter()
        .filter(|cue| cue.end_ms > cue.start_ms)
        .map(|cue| ExportCue {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            text: format!("{}{}", cue.prefix, cue.text_for(choice)),
        })
        .collect();
    events.sort_by_key(|event| event.start_ms);
    recombine_overlaps(&mut events);
    merge_identical(&mut events);

    let rendered: Vec<(u64, u64, String)> = events
        .into_iter()
        .map(|event| (event.start_ms, event.end_ms, ass_to_srt(&event.text)))
        .filter(|(_, _, text)| !text.trim().is_empty())
        .collect();

    let mut out = String::new();
    for (index, (start, end, text)) in rendered.iter().enumerate() {
        out.push_str(&format!("{}\n", index + 1));
        out.push_str(&format!("{} --> {}\n", format_ts(*start), format_ts(*end)));
        out.push_str(text.trim_end_matches('\n'));
        out.push_str("\n\n");
    }
    out
}

/// Splits and merges overlapping lines the way Aegisub's `RecombineOverlaps` does.
fn recombine_overlaps(events: &mut Vec<ExportCue>) {
    let mut index = 0;
    let mut steps = 0usize;
    while index + 1 < events.len() && steps < 1_000_000 {
        steps += 1;
        if events[index].end_ms <= events[index + 1].start_ms {
            index += 1;
            continue;
        }

        let prev = events[index].clone();
        let next = events[index + 1].clone();
        let mut replacement = Vec::with_capacity(4);

        if next.start_ms > prev.start_ms {
            replacement.push(ExportCue {
                start_ms: prev.start_ms,
                end_ms: next.start_ms,
                text: prev.text.clone(),
            });
        }
        let overlap_end = prev.end_ms.min(next.end_ms);
        if overlap_end > next.start_ms {
            replacement.push(ExportCue {
                start_ms: next.start_ms,
                end_ms: overlap_end,
                text: format!("{}\\N{}", next.text, prev.text),
            });
        }
        if prev.end_ms > next.end_ms {
            replacement.push(ExportCue {
                start_ms: next.end_ms,
                end_ms: prev.end_ms,
                text: prev.text.clone(),
            });
        }
        if next.end_ms > prev.end_ms {
            replacement.push(ExportCue {
                start_ms: prev.end_ms,
                end_ms: next.end_ms,
                text: next.text.clone(),
            });
        }
        events.splice(index..index + 2, replacement);
        index = index.saturating_sub(1);
    }
}

fn merge_identical(events: &mut Vec<ExportCue>) {
    let mut index = 0;
    while index + 1 < events.len() {
        if events[index].end_ms == events[index + 1].start_ms
            && events[index].text == events[index + 1].text
        {
            events[index + 1].start_ms = events[index + 1].start_ms.min(events[index].start_ms);
            events[index + 1].end_ms = events[index + 1].end_ms.max(events[index].end_ms);
            events.remove(index);
        } else {
            index += 1;
        }
    }
}

/// Parses the tags in one `{...}` block. Nested tags (`\t(\i1)`) stay part of
/// their parent so they are ignored as a whole, matching Aegisub.
fn tags(block: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let mut rest = block;
    while let Some(pos) = rest.find('\\') {
        rest = &rest[pos + 1..];

        // A tag name is alphabetic (`\bord`, `\pos`), except for the numeric
        // colour/alpha families (`\1c`), which we keep whole so they are ignored.
        let name_len = if rest.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
            rest.find(|ch: char| !ch.is_ascii_alphabetic())
                .unwrap_or(rest.len())
        } else {
            rest.find(|ch: char| !ch.is_ascii_alphanumeric())
                .unwrap_or(rest.len())
        };
        let name = rest[..name_len].to_ascii_lowercase();
        rest = &rest[name_len..];

        let mut depth = 0i32;
        let mut end = rest.len();
        for (offset, ch) in rest.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => depth -= 1,
                '\\' if depth <= 0 => {
                    end = offset;
                    break;
                }
                _ => {}
            }
        }
        result.push((name, rest[..end].to_string()));
        rest = if end == 0 {
            rest.get(1..).unwrap_or("")
        } else {
            &rest[end..]
        };
    }
    result
}

/// Converts ASS override tags to the small HTML subset SRT supports.
fn ass_to_srt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut bold = false;
    let mut italic = false;
    let mut underline = false;
    let mut strikeout = false;
    let mut drawing = false;

    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                let mut block = String::new();
                for inner in chars.by_ref() {
                    if inner == '}' {
                        break;
                    }
                    block.push(inner);
                }
                for (name, params) in tags(&block) {
                    let (state, tag) = match name.as_str() {
                        "b" => (&mut bold, 'b'),
                        "i" => (&mut italic, 'i'),
                        "u" => (&mut underline, 'u'),
                        "s" => (&mut strikeout, 's'),
                        "p" => {
                            let level = leading_number(&params);
                            drawing = level > 0;
                            continue;
                        }
                        _ => continue,
                    };
                    let on = toggle_on(&params);
                    if on != *state {
                        *state = on;
                        out.push('<');
                        if !on {
                            out.push('/');
                        }
                        out.push(tag);
                        out.push('>');
                    }
                }
            }
            '\\' => match chars.peek() {
                Some('N' | 'n') => {
                    chars.next();
                    if !drawing {
                        out.push('\n');
                    }
                }
                Some('h') => {
                    chars.next();
                    if !drawing {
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
            _ => out.push(ch),
        }
    }

    for (tag, state) in [
        ('b', bold),
        ('i', italic),
        ('s', strikeout),
        ('u', underline),
    ] {
        if state {
            out.push_str("</");
            out.push(tag);
            out.push('>');
        }
    }
    out
}

fn leading_number(params: &str) -> i32 {
    let digits: String = params
        .trim_start()
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    digits.parse().unwrap_or(0)
}

fn toggle_on(params: &str) -> bool {
    let params = params.trim_start();
    if params.is_empty() {
        return false;
    }
    let digits: String = params
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return false;
    }
    digits
        .parse::<i32>()
        .map(|value| value != 0)
        .unwrap_or(true)
}

fn render_txt(cues: &[Cue], builder: &AssScript, choice: TextChoice) -> String {
    let mut lines = Vec::with_capacity(cues.len());
    let mut actors = Vec::with_capacity(cues.len());
    for cue in cues {
        let text = strip_bilingual_tags(cue, choice);
        if text.trim().is_empty() {
            continue;
        }
        actors.push(
            builder
                .event_field(cue, "Name")
                .unwrap_or_default()
                .trim()
                .to_string(),
        );
        lines.push(text);
    }

    let with_actor = actors.iter().filter(|actor| !actor.is_empty()).count();
    let write_actors = !lines.is_empty() && with_actor > lines.len() / 2;

    let mut out = format!("# Exported by argusub {}\n", env!("CARGO_PKG_VERSION"));
    for (actor, text) in actors.iter().zip(lines) {
        if write_actors && !actor.is_empty() {
            out.push_str(actor);
            out.push_str(": ");
        }
        out.push_str(&text);
        out.push('\n');
    }
    out
}

/// Plain text for TXT, keeping the `<tr>` separator when both fields are used.
fn strip_bilingual_tags(cue: &Cue, choice: TextChoice) -> String {
    let source = crate::subtitles::strip_ass_text(cue.source_text());
    match choice {
        TextChoice::Source => source,
        TextChoice::Translation => {
            if cue.translation.is_empty() {
                source
            } else {
                crate::subtitles::strip_ass_text(&cue.translation)
            }
        }
        TextChoice::Both => {
            if cue.translation.is_empty() {
                source
            } else {
                format!(
                    "{}{}{}",
                    source,
                    crate::subtitles::BILINGUAL_SEPARATOR,
                    crate::subtitles::strip_ass_text(&cue.translation)
                )
            }
        }
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or("tmp");
    let temp = path.with_extension(format!("{extension}.tmp"));
    std::fs::write(&temp, bytes)
        .with_context(|| format!("writing subtitle file {}", temp.display()))?;
    if std::fs::rename(&temp, path).is_err() {
        let _ = std::fs::remove_file(&temp);
        std::fs::write(path, bytes)
            .with_context(|| format!("writing subtitle file {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitles::TextChoice;

    fn cue(id: u64, start_ms: u64, end_ms: u64, text: &str) -> Cue {
        Cue::new(id, start_ms, end_ms, text)
    }

    #[test]
    fn resolves_extensions_and_falls_back() {
        assert_eq!(
            SubtitleFormat::from_extension(".SRT"),
            Some(SubtitleFormat::Srt)
        );
        let (path, format) = resolve_path(PathBuf::from("episode"), SubtitleFormat::Ass).unwrap();
        assert_eq!(path, PathBuf::from("episode.ass"));
        assert_eq!(format, SubtitleFormat::Ass);

        assert!(resolve_path(PathBuf::from("episode.nope"), SubtitleFormat::Ass).is_err());
    }

    #[test]
    fn utf8_output_has_a_bom_and_crlf() {
        let (bytes, errors) = TextEncoding::Utf8.encode("one\ntwo");
        assert!(!errors);
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
        assert!(bytes.windows(2).any(|pair| pair == b"\r\n"));
        assert!(!bytes.windows(2).any(|pair| pair == b"\n\n"));
    }

    #[test]
    fn utf16le_output_starts_with_a_bom() {
        let (bytes, errors) = TextEncoding::Utf16Le.encode("A");
        assert!(!errors);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        assert_eq!(&bytes[2..4], &[0x41, 0x00]);

        let (bytes, errors) = TextEncoding::Utf16Be.encode("A");
        assert!(!errors);
        assert_eq!(&bytes[..2], &[0xFE, 0xFF]);
        assert_eq!(&bytes[2..4], &[0x00, 0x41]);
    }

    #[test]
    fn legacy_encoding_has_no_bom() {
        let (bytes, errors) = TextEncoding::Windows1252.encode("é");
        assert!(!errors);
        assert_eq!(bytes, vec![0xE9]);
    }

    #[test]
    fn ass_save_writes_both_texts() {
        let builder = AssScript::default_for(640, 360);
        let mut first = cue(1, 0, 1_000, "Hello");
        first.translation = "Hola".to_string();
        let options = WriteOptions {
            format: SubtitleFormat::Ass,
            text: TextChoice::Both,
            ..Default::default()
        };
        let text = render_ass(&builder, &[first], &options);
        assert!(text.contains(",,Hello<tr>Hola\n"));
    }

    #[test]
    fn srt_converts_tags_and_newlines() {
        let mut first = cue(1, 0, 1_000, "{\\i1}Hello\\Nworld{\\i0}");
        first.prefix = "{\\b1}".to_string();
        first.translation = "{\\u1}Hola".to_string();

        let text = render_srt(&[first], TextChoice::Translation);
        assert!(text.starts_with("1\n00:00:00,000 --> 00:00:01,000\n"));
        // Aegisub closes open tags in its fixed b/i/s/u order at end of line.
        assert!(text.contains("<b><u>Hola</b></u>"));
        assert!(!text.contains("Hello"));

        let both = render_srt(&[cue(1, 0, 1_000, "Hello<tr>Hola")], TextChoice::Both);
        assert!(both.contains("Hello<tr>Hola"));
    }

    #[test]
    fn srt_splits_overlaps_and_merges_identical_lines() {
        let mut events = vec![
            ExportCue {
                start_ms: 0,
                end_ms: 2_000,
                text: "A".into(),
            },
            ExportCue {
                start_ms: 1_000,
                end_ms: 3_000,
                text: "B".into(),
            },
        ];
        recombine_overlaps(&mut events);
        assert_eq!(events.len(), 3);
        assert_eq!(events[1].text, "B\\NA");

        let mut merged = vec![
            ExportCue {
                start_ms: 0,
                end_ms: 1_000,
                text: "A".into(),
            },
            ExportCue {
                start_ms: 1_000,
                end_ms: 2_000,
                text: "A".into(),
            },
        ];
        merge_identical(&mut merged);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].end_ms, 2_000);
    }

    #[test]
    fn txt_strips_tags_and_skips_empty_cues() {
        let builder = AssScript::default_for(640, 360);
        let cues = [
            cue(1, 0, 1_000, "{\\i1}Hello"),
            cue(2, 1_000, 2_000, "{\\p1}m 0 0 l 1 1{\\p0}"),
            cue(3, 2_000, 3_000, "Bye"),
        ];
        let text = render_txt(&cues, &builder, TextChoice::Translation);
        assert!(text.contains("# Exported by argusub"));
        assert!(text.contains("Hello\n"));
        assert!(text.contains("Bye\n"));
        assert!(!text.contains("m 0 0"));
    }

    #[test]
    fn fix_styles_replaces_unknown_names() {
        let builder = AssScript::default_for(640, 360);
        let mut first = cue(1, 0, 1_000, "Hello");
        first.style = "Missing".to_string();
        let fixed = apply_fix_styles(&[first], &builder);
        assert_eq!(fixed[0].style, DEFAULT_STYLE_NAME);
    }

    #[test]
    fn srt_can_save_rejects_visual_positioning() {
        let builder = AssScript::default_for(640, 360);
        let plain = [cue(1, 0, 1_000, "Hello")];
        assert!(can_save(SubtitleFormat::Srt, &builder, &plain));

        let mut positioned = cue(1, 0, 1_000, "Hello");
        positioned.prefix = "{\\pos(10,20)}".to_string();
        assert!(!can_save(SubtitleFormat::Srt, &builder, &[positioned]));

        let bordered = [cue(1, 0, 1_000, "{\\bord2}Hello")];
        assert!(!can_save(SubtitleFormat::Srt, &builder, &bordered));
    }

    #[test]
    fn srt_ignores_nested_layout_and_drawing_tags() {
        assert_eq!(ass_to_srt("{\\t(\\i1)}Hi"), "Hi");
        assert_eq!(ass_to_srt("{\\pos(1,2)}Hi"), "Hi");
        assert_eq!(ass_to_srt("{\\p1}m 0 0{\\p0}Hi"), "Hi");
        assert_eq!(ass_to_srt("{\\b1}Hi{\\b0}"), "<b>Hi</b>");
        assert_eq!(ass_to_srt("{\\bord2}Hi"), "Hi");
    }

    #[test]
    fn ass_save_round_trips_bilingual_text() {
        let builder = AssScript::default_for(640, 360);
        let mut first = cue(1, 0, 1_000, "Hello");
        first.translation = "Hola".to_string();

        let options = WriteOptions {
            text: TextChoice::Both,
            ..Default::default()
        };
        let text = render_ass(&builder, &[first], &options);
        let (_, cues) = AssScript::parse(&text).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "Hello");
        assert_eq!(cues[0].translation, "Hola");
    }

    #[test]
    fn srt_save_round_trips_bilingual_text() {
        let mut first = cue(1, 0, 1_000, "{\\i1}Hello{\\i0}");
        first.translation = "Hola".to_string();

        let text = render_srt(&[first], TextChoice::Both);
        assert!(text.contains("<i>Hello</i><tr>Hola"));
        let cues = crate::subtitles::parse_srt(&text);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "{\\i1}Hello{\\i0}");
        assert_eq!(cues[0].translation, "Hola");
    }

    #[test]
    fn ssa_saves_back_in_ssa_layout() {
        let sample = "\
[Script Info]
ScriptType: v4.00

[V4 Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, TertiaryColour, BackColour, Bold, Italic, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, AlphaLevel, Encoding
Style: Default,Arial,24,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,-1,0,1,1,0,2,10,10,10,0,1

[Events]
Format: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: Marked=0,0:00:01.00,0:00:03.50,Default,NTP,0000,0000,0000,,Hello
";
        let (builder, mut cues) = AssScript::parse(sample).unwrap();
        assert!(is_ssa(&builder));
        cues.push(cue(2, 4_000, 5_000, "New"));
        let options = WriteOptions {
            format: SubtitleFormat::Ssa,
            text: TextChoice::Both,
            ..Default::default()
        };
        let text = render_ass(&builder, &cues, &options);
        assert!(text.contains("ScriptType: v4.00"));
        assert!(text.contains("[V4 Styles]"));
        assert!(text.contains("Dialogue: Marked=0,0:00:04.00,0:00:05.00,Default,,0,0,0,,New"));
    }

    #[test]
    fn writes_a_real_file() {
        let builder = AssScript::default_for(640, 360);
        let cue = cue(1, 0, 1_000, "Hello");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subtitle.ass");
        let options = WriteOptions {
            text: TextChoice::Both,
            ..Default::default()
        };
        let report = write_subtitles(&path, &builder, &[cue], &options).unwrap();
        assert!(!report.had_encoding_errors);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..3], &[0xEF, 0xBB, 0xBF]);
    }
}
