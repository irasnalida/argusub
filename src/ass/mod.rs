//! ASS/SSA subtitle loading, script generation, writing and the libass renderer.
//!
//! [`parse`] reads `[Events]` dialogue lines into cues for the table; [`renderer`] draws
//! the same script over the video through libass.

pub(crate) mod override_tags;
mod resample;
mod script;
mod style;
pub mod write;

use std::path::Path;

use anyhow::{Context as _, Result};

pub use libass_render::{AssRenderer, Rendered};
pub(crate) use script::set_event_field;
pub use script::{AssScript, format_ass_ts};
pub use write::{SubtitleFormat, TextEncoding, WriteOptions};

#[allow(unused_imports)]
pub use resample::{
    AspectRatioMode, Margins, ResampleReport, ResampleSettings, YcbcrMatrix, resample,
};
#[allow(unused_imports)]
pub use style::{
    AssColor, AssStyle, AssStyleSet, ENCODINGS, STANDARD_FORMAT, StyleCatalog, StyleMove,
    catalog_dir, list_catalogs, rename_style_in_text, sanitize_catalog_name, standard_format,
    text_uses_style,
};

/// Reads an ASS/SSA file as normalized UTF-8 text, suitable for both [`parse`] and libass.
pub fn read_text(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("reading subtitle file {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes)
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n"))
}

/// Parses ASS/SSA events into cues, for tests that do not need the script skeleton.
#[cfg(test)]
pub fn parse(text: &str) -> Result<Vec<crate::subtitles::Cue>> {
    AssScript::parse(text).map(|(_, cues)| cues)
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
