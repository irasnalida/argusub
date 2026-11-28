//! Classification for files dropped on the editor window.

use std::path::{Path, PathBuf};

/// What a dropped file can be opened as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::editor) enum FileKind {
    Video,
    Subtitles,
    Unsupported,
}

/// Containers the video surface is expected to demux. The decoder reports its
/// own error when one of these is not actually playable.
const VIDEO_EXTENSIONS: &[&str] = &[
    "3g2", "3gp", "asf", "avi", "divx", "dv", "f4v", "flv", "gxf", "m2t", "m2ts", "m2v", "m4v",
    "mkv", "mov", "mp4", "mpe", "mpeg", "mpg", "mts", "mxf", "ogm", "ogv", "rm", "rmvb", "ts",
    "vob", "webm", "wmv",
];

/// Subtitle formats `load_subtitles` can read.
const SUBTITLE_EXTENSIONS: &[&str] = &["ass", "ssa", "srt"];

pub(in crate::editor) fn classify(path: &Path) -> FileKind {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            extension
                .trim()
                .trim_start_matches('.')
                .to_ascii_lowercase()
        })
        .unwrap_or_default();
    if SUBTITLE_EXTENSIONS.contains(&extension.as_str()) {
        FileKind::Subtitles
    } else if VIDEO_EXTENSIONS.contains(&extension.as_str()) {
        FileKind::Video
    } else {
        FileKind::Unsupported
    }
}

/// The first regular file in drop order that the editor can open.
///
/// A multi-file drop still opens only one file, matching the single-document
/// window.
pub(in crate::editor) fn first_supported(paths: &[PathBuf]) -> Option<(PathBuf, FileKind)> {
    paths.iter().find_map(|path| {
        if !path.is_file() {
            return None;
        }
        match classify(path) {
            FileKind::Unsupported => None,
            kind => Some((path.clone(), kind)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> PathBuf {
        PathBuf::from(name)
    }

    #[test]
    fn classifies_subtitles_case_insensitively() {
        assert_eq!(classify(&path("episode.ass")), FileKind::Subtitles);
        assert_eq!(classify(&path("episode.SSA")), FileKind::Subtitles);
        assert_eq!(classify(&path("episode.srt")), FileKind::Subtitles);
    }

    #[test]
    fn classifies_video_containers() {
        assert_eq!(classify(&path("episode.mkv")), FileKind::Video);
        assert_eq!(classify(&path("episode.MP4")), FileKind::Video);
        assert_eq!(classify(&path("episode.webm")), FileKind::Video);
        assert_eq!(classify(&path("episode.m2ts")), FileKind::Video);
    }

    #[test]
    fn rejects_other_files() {
        assert_eq!(classify(&path("notes.txt")), FileKind::Unsupported);
        assert_eq!(classify(&path("image.png")), FileKind::Unsupported);
        assert_eq!(classify(&path("README")), FileKind::Unsupported);
    }

    #[test]
    fn picks_the_first_supported_file() {
        let dir = tempfile::tempdir().unwrap();
        let unsupported = dir.path().join("notes.txt");
        let subtitle = dir.path().join("episode.SRT");
        let video = dir.path().join("episode.mkv");
        std::fs::write(&unsupported, "").unwrap();
        std::fs::write(&subtitle, "").unwrap();
        std::fs::write(&video, "").unwrap();

        assert_eq!(
            first_supported(&[unsupported.clone(), subtitle.clone(), video.clone()]),
            Some((subtitle.clone(), FileKind::Subtitles))
        );
        assert_eq!(
            first_supported(&[video, subtitle, unsupported]),
            Some((dir.path().join("episode.mkv"), FileKind::Video))
        );
    }

    #[test]
    fn ignores_directories_and_missing_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("episode.ass");
        std::fs::create_dir(&folder).unwrap();

        assert_eq!(first_supported(&[folder]), None);
        assert_eq!(first_supported(&[dir.path().join("missing.srt")]), None);
    }
}
