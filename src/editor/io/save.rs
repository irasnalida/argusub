//! Save, Save As and Export plumbing.
//!
//! Save writes the project file in place when the current format can represent
//! it losslessly and falls back to Save As otherwise, mirroring Aegisub. Export
//! writes a copy with the chosen format/text/encoding and never touches the
//! project path or its modified state.

use std::path::{Path, PathBuf};

use gpui_kit::{Context, Window};

use crate::{
    actions::{ExportSubtitles, SaveSubtitles, SaveSubtitlesAs},
    ass::{
        SubtitleFormat, TextEncoding, WriteOptions,
        write::{self, can_save, resolve_path, suggested_name},
    },
    subtitles::TextChoice,
    trace::trace,
};

use super::{Editor, unsaved::PendingAction};

impl Editor {
    /// Format Save As offers: SSA scripts stay SSA, everything else defaults to
    /// ASS like Aegisub.
    fn default_save_format(&self) -> SubtitleFormat {
        if self.subtitle_format == SubtitleFormat::Ssa {
            SubtitleFormat::Ssa
        } else {
            SubtitleFormat::Ass
        }
    }

    fn project_options(&self, format: SubtitleFormat) -> WriteOptions {
        WriteOptions {
            format,
            encoding: TextEncoding::Utf8,
            text: TextChoice::Both,
            fix_styles: false,
            export: false,
        }
    }

    fn suggested_stem(&self) -> String {
        self.subtitle_path
            .as_deref()
            .or(self.video_path.as_deref())
            .and_then(Path::file_stem)
            .and_then(|stem| stem.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    fn dialog_directory(&self) -> PathBuf {
        self.subtitle_path
            .as_deref()
            .and_then(Path::parent)
            .or_else(|| self.video_path.as_deref().and_then(Path::parent))
            .map(Path::to_path_buf)
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default())
    }

    pub(in crate::editor) fn save_current(&mut self, cx: &mut Context<Self>) {
        self.save_current_then(None, cx);
    }

    /// Save for the current document, then run `pending` if the write succeeds.
    pub(in crate::editor) fn save_current_then(
        &mut self,
        pending: Option<PendingAction>,
        cx: &mut Context<Self>,
    ) {
        if self.ass_builder.is_none() {
            self.status = "Open subtitles before saving".into();
            cx.notify();
            return;
        }
        let writable = match self.ass_builder.as_ref() {
            Some(builder) => can_save(self.subtitle_format, builder, &self.cues),
            None => false,
        };
        if writable && let Some(path) = self.subtitle_path.clone() {
            let options = self.project_options(self.subtitle_format);
            self.write_project(path, options, pending, cx);
            return;
        }
        self.save_as_then(pending, self.default_save_format(), cx);
    }

    pub(in crate::editor) fn save_as(&mut self, cx: &mut Context<Self>) {
        if self.ass_builder.is_none() {
            self.status = "Open subtitles before saving".into();
            cx.notify();
            return;
        }
        self.save_as_then(None, self.default_save_format(), cx);
    }

    fn save_as_then(
        &mut self,
        pending: Option<PendingAction>,
        format: SubtitleFormat,
        cx: &mut Context<Self>,
    ) {
        let options = self.project_options(format);
        let stem = self.suggested_stem();
        self.prompt_destination(options, stem, pending, cx);
    }

    /// Writes an exported copy after the Export dialog has chosen its options.
    pub(in crate::editor) fn export_to_file(
        &mut self,
        options: WriteOptions,
        cx: &mut Context<Self>,
    ) {
        if self.ass_builder.is_none() {
            self.status = "Open subtitles before exporting".into();
            cx.notify();
            return;
        }
        self.export_encoding = options.encoding;
        let stem = self.suggested_stem();
        self.prompt_destination(options, stem, None, cx);
    }

    fn prompt_destination(
        &mut self,
        options: WriteOptions,
        stem: String,
        pending: Option<PendingAction>,
        cx: &mut Context<Self>,
    ) {
        self.activate_main_window(cx);
        let directory = self.dialog_directory();
        let name = suggested_name(&stem, options.format);
        let rx = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = rx.await {
                let _ = this.update(cx, |editor, cx| {
                    editor.finish_write(path, options, pending, cx);
                });
            }
        })
        .detach();
    }

    fn finish_write(
        &mut self,
        path: PathBuf,
        options: WriteOptions,
        pending: Option<PendingAction>,
        cx: &mut Context<Self>,
    ) {
        let (path, format) = match resolve_path(path, options.format) {
            Ok(resolved) => resolved,
            Err(error) => {
                self.status = format!("Save failed: {error:#}").into();
                cx.notify();
                return;
            }
        };
        let mut options = options;
        options.format = format;
        self.write_project(path, options, pending, cx);
    }

    fn write_project(
        &mut self,
        path: PathBuf,
        options: WriteOptions,
        pending: Option<PendingAction>,
        cx: &mut Context<Self>,
    ) {
        let Some(builder) = self.ass_builder.as_ref() else {
            self.status = "Open subtitles before saving".into();
            cx.notify();
            return;
        };
        let report = match write::write_subtitles(&path, builder, &self.cues, &options) {
            Ok(report) => report,
            Err(error) => {
                trace!("save failed: {error:#}");
                self.status = format!("Save failed: {error:#}").into();
                cx.notify();
                return;
            }
        };
        let lossy = if report.had_encoding_errors {
            " (some characters were replaced)"
        } else {
            ""
        };

        if options.export {
            // Close the Export dialog once this update has unwound; updating
            // it from inside its own handler would re-enter the entity.
            if let Some(handle) = self.export_window.take() {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                });
            }
            trace!("export: {}", path.display());
            self.status = format!("Exported: {}{lossy}", path.display()).into();
        } else {
            trace!("save: {}", path.display());
            self.subtitle_path = Some(path.clone());
            self.subtitle_format = options.format;
            self.modified = false;
            self.status = format!("Saved: {}{lossy}", path.display()).into();
        }

        if let Some(pending) = pending {
            self.run_action(pending, cx);
        }
        cx.notify();
    }

    pub(in crate::editor) fn on_save_subtitles(
        &mut self,
        _: &SaveSubtitles,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_current(cx);
    }

    pub(in crate::editor) fn on_save_subtitles_as(
        &mut self,
        _: &SaveSubtitlesAs,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_as(cx);
    }

    pub(in crate::editor) fn on_export_subtitles(
        &mut self,
        _: &ExportSubtitles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_export(window, cx);
    }
}
