use gpui_kit::actions;

actions!(
    subtitle_editor,
    [
        StepForward,
        StepBack,
        StepForward10,
        StepBack10,
        TogglePlay,
        PlayCurrentLine,
        OpenFile,
        OpenSubtitles,
        OpenSettings,
        SaveSubtitles,
        SaveSubtitlesAs,
        ExportSubtitles,
        ToggleCueField
    ]
);
