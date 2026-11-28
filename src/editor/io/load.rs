//! Loading subtitle files into the cue model and ASS script.

use std::path::Path;
use std::sync::Arc;

use anyhow::Context as _;

use crate::ass;
use crate::subtitles::{Cue, parse_srt};
/// A subtitle file plus the ASS script libass should draw for it.
pub(in crate::editor) struct LoadedSubtitles {
    /// The first script handed to libass, built from the cue model so the
    /// overlay and the table agree from the first frame.
    pub(in crate::editor) script: Arc<String>,
    /// Header and event format used to regenerate the script after edits.
    pub(in crate::editor) builder: ass::AssScript,
    pub(in crate::editor) cues: Vec<Cue>,
    /// The script was generated from the cues, so its PlayRes must follow the video size.
    pub(in crate::editor) generated: bool,
}

/// Builds the ASS script libass draws from a subtitle file: SRT cues are
/// converted to a generated script, while ASS/SSA files keep their own header,
/// event fields and tail so edits can be regenerated losslessly.
pub(in crate::editor) fn load_subtitles(
    path: &Path,
    video_size: (u32, u32),
) -> anyhow::Result<LoadedSubtitles> {
    let (width, height) = if video_size.0 > 0 && video_size.1 > 0 {
        video_size
    } else {
        (1920, 1080)
    };
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "srt" => {
            let bytes = std::fs::read(path)
                .with_context(|| format!("reading subtitle file {}", path.display()))?;
            let cues = parse_srt(&String::from_utf8_lossy(&bytes));
            let builder = ass::AssScript::default_for(width, height);
            let script = builder.render(&cues, false);
            Ok(LoadedSubtitles {
                script: Arc::new(script),
                builder,
                cues,
                generated: true,
            })
        }
        "ass" | "ssa" => {
            let text = ass::read_text(path)?;
            let (builder, cues) = ass::AssScript::parse(&text)?;
            // Start from the cue model so bilingual `<tr>` projects draw the
            // translation immediately. The tail keeps `[Fonts]`/`[Graphics]`
            // for libass's embedded-font extraction.
            let script = builder.render(&cues, true);
            Ok(LoadedSubtitles {
                script: Arc::new(script),
                builder,
                cues,
                generated: false,
            })
        }
        other => anyhow::bail!("unsupported subtitle format: {other}"),
    }
}
