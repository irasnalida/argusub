//! ASS/SSA subtitle loading, script generation and the libass renderer.
//!
//! [`parse`] reads `[Events]` dialogue lines into cues for the table; [`renderer`] draws the
//! same script over the video through libass.

mod ffi;
mod renderer;
mod script;

use std::path::Path;

use anyhow::{Context as _, Result};

use crate::subtitles::{Cue, DEFAULT_STYLE_NAME, parse_srt_time, split_ass_prefix, strip_ass_text};

pub use renderer::{AssRenderer, Rendered};
pub use script::AssScript;

/// Reads an ASS/SSA file as normalized UTF-8 text, suitable for both [`parse`] and libass.
pub fn read_text(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("reading subtitle file {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n"))
}

pub fn parse(text: &str) -> Result<Vec<Cue>> {
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let lines: Vec<&str> = text.split('\n').collect();

    let events_index = lines
        .iter()
        .position(|line| line.trim().eq_ignore_ascii_case("[Events]"))
        .ok_or_else(|| anyhow::anyhow!("missing [Events] section"))?;
    let events_end = lines
        .iter()
        .enumerate()
        .skip(events_index + 1)
        .find(|(_, line)| is_section_line(line.trim()))
        .map(|(index, _)| index)
        .unwrap_or(lines.len());

    let mut format = None;
    for (index, line) in lines
        .iter()
        .enumerate()
        .take(events_end)
        .skip(events_index + 1)
    {
        let trimmed = line.trim_start();
        if trimmed
            .get(..7)
            .is_some_and(|head| head.eq_ignore_ascii_case("format:"))
        {
            format = Some((index, trimmed));
            break;
        }
    }
    let (format_index, format_line) =
        format.ok_or_else(|| anyhow::anyhow!("missing [Events] Format: line"))?;

    let format_value = format_line
        .split_once(':')
        .map(|(_, value)| value)
        .unwrap_or_default();
    let event_format: Vec<String> = format_value
        .split(',')
        .map(|field| field.trim().to_string())
        .filter(|field| !field.is_empty())
        .collect();
    if event_format.is_empty() {
        return Err(anyhow::anyhow!("empty [Events] Format: line"));
    }

    let text_index = event_format
        .iter()
        .position(|field| field.eq_ignore_ascii_case("Text"))
        .unwrap_or(event_format.len() - 1);
    let start_index = event_format
        .iter()
        .position(|field| field.eq_ignore_ascii_case("Start"))
        .ok_or_else(|| anyhow::anyhow!("[Events] Format: is missing Start"))?;
    let end_index = event_format
        .iter()
        .position(|field| field.eq_ignore_ascii_case("End"))
        .ok_or_else(|| anyhow::anyhow!("[Events] Format: is missing End"))?;
    let style_index = event_format
        .iter()
        .position(|field| field.eq_ignore_ascii_case("Style"));

    let mut cues = Vec::new();
    for line in &lines[format_index + 1..events_end] {
        let trimmed = line.trim_start();
        let Some(rest) = strip_prefix_ci(trimmed, "Dialogue:") else {
            continue;
        };
        let mut fields: Vec<String> = rest
            .splitn(event_format.len(), ',')
            .map(str::to_string)
            .collect();
        if fields.len() != event_format.len() {
            continue;
        }
        let (Some(start_ms), Some(end_ms)) = (
            parse_srt_time(fields[start_index].trim()),
            parse_srt_time(fields[end_index].trim()),
        ) else {
            continue;
        };
        for (index, field) in fields.iter_mut().enumerate() {
            if index != text_index {
                *field = field.trim().to_string();
            }
        }
        let (_, body) = split_ass_prefix(&fields[text_index]);
        let style = style_index
            .and_then(|index| fields.get(index))
            .filter(|style| !style.is_empty())
            .cloned()
            .unwrap_or_else(|| DEFAULT_STYLE_NAME.to_string());
        let id = cues.len() as u64 + 1;
        cues.push(Cue {
            id,
            start_ms,
            end_ms: end_ms.max(start_ms),
            text: strip_ass_text(&body),
            translation: String::new(),
            style,
        });
    }
    cues.sort_by_key(|cue| (cue.start_ms, cue.id));
    Ok(cues)
}

fn is_section_line(line: &str) -> bool {
    line.starts_with('[') && line.ends_with(']')
}

fn strip_prefix_ci<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &value[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Script Info]\n\
ScriptType: v4.00+\n\
PlayResX: 640\n\
PlayResY: 360\n\
\n\
[V4+ Styles]\n\
Format: Name, Fontname, Fontsize\n\
Style: Default,Arial,24\n\
\n\
[Events]\n\
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: 0,0:00:01.00,0:00:03.50,Default,,0,0,0,,{\\i1}Hello, world\n\
Comment: 0,0:00:04.00,0:00:05.00,Default,,0,0,0,,ignored\n\
\n\
[Fonts]\n\
fontname: test.ttf\n";

    #[test]
    fn parses_ass_events() {
        let cues = parse(SAMPLE).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 1_000);
        assert_eq!(cues[0].end_ms, 3_500);
        assert_eq!(cues[0].text, "Hello, world");
        assert_eq!(cues[0].style, "Default");
    }

    #[test]
    fn parses_ssa_events() {
        let ssa = "[Script Info]\n\
ScriptType: v4.00\n\
\n\
[V4 Styles]\n\
Format: Name, Fontname, Fontsize\n\
Style: Default,Arial,20\n\
\n\
[Events]\n\
Format: Marked, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n\
Dialogue: Marked=0,0:00:02.00,0:00:04.00,*Default,NTP,0000,0000,0000,,Hello\\Nworld\n";
        let cues = parse(ssa).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 2_000);
        assert_eq!(cues[0].text, "Hello world");
        assert_eq!(cues[0].style, "*Default");
    }

    #[test]
    fn rejects_files_without_events() {
        assert!(parse("[Script Info]\nScriptType: v4.00+\n").is_err());
    }
}
