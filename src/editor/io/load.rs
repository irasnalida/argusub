//! Loading subtitle files into the cue model and ASS script.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use anyhow::Context as _;

use crate::ass;
use crate::subtitles::{Cue, CueField, parse_srt};

/// How a translation file's cues are matched to the timing source's cues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum AlignMode {
    CueOrder,
    StartTime,
}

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

/// Counts cues in a subtitle file without applying it.
pub(in crate::editor) fn count_subtitles(path: &Path) -> anyhow::Result<usize> {
    Ok(load_subtitles(path, (0, 0))?.cues.len())
}

/// Loads one or two subtitle files and combines them into one document.
///
/// The source file owns timing, styles and ASS metadata. The translation file
/// only supplies translation text; when it is the only file, its cues become
/// translation-only cues.
pub(in crate::editor) fn load_subtitle_pair(
    source: Option<&Path>,
    translation: Option<&Path>,
    align: AlignMode,
    video_size: (u32, u32),
) -> anyhow::Result<LoadedSubtitles> {
    let source_loaded = source
        .map(|path| load_subtitles(path, video_size))
        .transpose()?;
    let translation_loaded = translation
        .map(|path| load_subtitles(path, video_size))
        .transpose()?;

    let mut loaded = match (source_loaded, translation_loaded) {
        (Some(source), translation) => {
            let mut cues = source.cues;
            if let Some(translation) = translation {
                import_translation_cues(&mut cues, &translation.cues, align);
            }
            LoadedSubtitles {
                script: source.script,
                builder: source.builder,
                cues,
                generated: source.generated,
            }
        }
        (None, Some(translation)) => {
            let mut cues = translation.cues;
            make_translation_only(&mut cues);
            LoadedSubtitles {
                script: translation.script,
                builder: translation.builder,
                cues,
                generated: translation.generated,
            }
        }
        (None, None) => anyhow::bail!("select at least one subtitle file"),
    };

    loaded.script = Arc::new(loaded.builder.render(&loaded.cues, !loaded.generated));
    Ok(loaded)
}

/// Picks the text a translation file contributes for one cue.
fn translation_text(cue: &Cue) -> String {
    if cue.translation.trim().is_empty() {
        cue.editor_text(CueField::Source)
    } else {
        cue.translation.clone()
    }
}

fn import_translations(target: &mut [Cue], translation: &[Cue], align: AlignMode) {
    match align {
        AlignMode::CueOrder => {
            for (cue, imported) in target.iter_mut().zip(translation) {
                cue.translation = translation_text(imported);
            }
        }
        AlignMode::StartTime => {
            let mut by_start = HashMap::with_capacity(translation.len());
            for imported in translation {
                by_start.entry(imported.start_ms).or_insert(imported);
            }
            for cue in target {
                if let Some(imported) = by_start.get(&cue.start_ms) {
                    cue.translation = translation_text(imported);
                }
            }
        }
    }
}

/// Replaces only the translation column of `target`, aligning imported cues.
pub(in crate::editor) fn import_translation_cues(
    target: &mut [Cue],
    translation: &[Cue],
    align: AlignMode,
) {
    for cue in target.iter_mut() {
        cue.translation.clear();
    }
    import_translations(target, translation, align);
}

/// Replaces only the source column of `target`, keeping timing and translation.
pub(in crate::editor) fn import_source_cues(target: &mut [Cue], source: &[Cue], align: AlignMode) {
    for cue in target.iter_mut() {
        cue.set_editor_text(CueField::Source, String::new());
    }
    match align {
        AlignMode::CueOrder => {
            for (cue, imported) in target.iter_mut().zip(source) {
                cue.set_editor_text(CueField::Source, imported.editor_text(CueField::Source));
            }
        }
        AlignMode::StartTime => {
            let mut by_start = HashMap::with_capacity(source.len());
            for imported in source {
                by_start.entry(imported.start_ms).or_insert(imported);
            }
            for cue in target {
                if let Some(imported) = by_start.get(&cue.start_ms) {
                    cue.set_editor_text(CueField::Source, imported.editor_text(CueField::Source));
                }
            }
        }
    }
}

fn make_translation_only(cues: &mut [Cue]) {
    for cue in cues {
        let text = translation_text(cue);
        cue.translation = text;
        cue.text.clear();
        cue.prefix.clear();
        if let Some(meta) = cue.ass.as_mut() {
            // `source_text` prefers the untouched ASS body, so mark it dirty to
            // make the cleared source effective.
            meta.source_dirty = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subtitles::TextChoice;

    #[test]
    fn translation_imports_by_cue_order() {
        let mut source = vec![
            Cue::new(1, 0, 1_000, "One"),
            Cue::new(2, 1_000, 2_000, "Two"),
        ];
        let translation = vec![
            Cue::new(1, 0, 1_000, "Uno"),
            Cue::new(2, 1_000, 2_000, "Dos"),
        ];

        import_translations(&mut source, &translation, AlignMode::CueOrder);

        assert_eq!(source[0].translation, "Uno");
        assert_eq!(source[1].translation, "Dos");
    }

    #[test]
    fn translation_column_import_keeps_the_source() {
        let mut target = vec![
            Cue::new(1, 0, 1_000, "One"),
            Cue::new(2, 1_000, 2_000, "Two"),
        ];
        target[0].translation = "Old".into();
        let imported = vec![Cue::new(1, 0, 1_000, "Uno")];

        import_translation_cues(&mut target, &imported, AlignMode::CueOrder);

        assert_eq!(target[0].text, "One");
        assert_eq!(target[0].translation, "Uno");
        assert_eq!(target[1].text, "Two");
        assert_eq!(target[1].translation, "");
    }

    #[test]
    fn source_column_import_keeps_the_translation() {
        let mut target = vec![
            Cue::new(1, 0, 1_000, "One"),
            Cue::new(2, 1_000, 2_000, "Two"),
        ];
        target[0].translation = "Uno".into();
        let imported = vec![Cue::new(1, 0, 1_000, "New")];

        import_source_cues(&mut target, &imported, AlignMode::CueOrder);

        assert_eq!(target[0].text, "New");
        assert_eq!(target[0].translation, "Uno");
        assert_eq!(target[1].text, "");
        assert_eq!(target[1].translation, "");
    }

    #[test]
    fn translation_imports_by_start_time() {
        let mut source = vec![
            Cue::new(1, 0, 1_000, "One"),
            Cue::new(2, 1_000, 2_000, "Two"),
        ];
        let translation = vec![
            Cue::new(9, 1_000, 2_000, "Dos"),
            Cue::new(8, 0, 1_000, "Uno"),
            Cue::new(7, 5_000, 6_000, "Extra"),
        ];

        import_translations(&mut source, &translation, AlignMode::StartTime);

        assert_eq!(source[0].translation, "Uno");
        assert_eq!(source[1].translation, "Dos");
    }

    #[test]
    fn translation_only_clears_the_source() {
        let mut cues = vec![Cue::new(1, 0, 1_000, "Hola")];

        make_translation_only(&mut cues);

        assert_eq!(cues[0].text, "");
        assert_eq!(cues[0].translation, "Hola");
        assert_eq!(cues[0].event_text(TextChoice::Both), "Hola");
    }

    #[test]
    fn pair_load_reads_both_files() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("source.srt");
        let translation = dir.path().join("translation.srt");
        std::fs::write(&source, "1\n00:00:00,000 --> 00:00:01,000\nHello\n").unwrap();
        std::fs::write(&translation, "1\n00:00:00,000 --> 00:00:01,000\nHola\n").unwrap();

        let loaded = load_subtitle_pair(
            Some(&source),
            Some(&translation),
            AlignMode::CueOrder,
            (1920, 1080),
        )
        .unwrap();

        assert_eq!(loaded.cues.len(), 1);
        assert_eq!(loaded.cues[0].text, "Hello");
        assert_eq!(loaded.cues[0].translation, "Hola");
        assert!(loaded.script.contains("Hola"));
    }

    #[test]
    fn pair_load_can_be_translation_only() {
        let dir = tempfile::tempdir().unwrap();
        let translation = dir.path().join("translation.srt");
        std::fs::write(&translation, "1\n00:00:00,000 --> 00:00:01,000\nHola\n").unwrap();

        let loaded =
            load_subtitle_pair(None, Some(&translation), AlignMode::CueOrder, (1920, 1080))
                .unwrap();

        assert_eq!(loaded.cues.len(), 1);
        assert_eq!(loaded.cues[0].text, "");
        assert_eq!(loaded.cues[0].translation, "Hola");
        assert_eq!(loaded.cues[0].event_text(TextChoice::Both), "Hola");
        assert!(loaded.script.contains("Hola"));
    }
}
