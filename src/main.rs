mod actions;
mod ass;
mod bench;
mod dictionary;
mod editor;
mod ocr;
mod secrets;
mod subtitles;
mod theme;
mod trace;
mod ui;
mod workspace;

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext, Bounds, Focusable, KeyBinding, NoAction, Point, Size, TitlebarOptions,
    WindowBounds, WindowKind, WindowOptions, px,
};

use actions::*;
use editor::Editor;

const WIDTH: f32 = 1280.;
const HEIGHT: f32 = 820.;

fn main() {
    let mut path = None;
    let mut automation = false;
    #[cfg(feature = "bench")]
    let mut bench_cli = bench::Cli::default();

    let mut args = std::env::args_os().skip(1);
    // `bench_cli.parse(&text, &mut args)` borrows `args` mutably when `--features bench`
    // is enabled, so `for arg in args` does not compile.
    #[allow(clippy::while_let_on_iterator)]
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();

        #[cfg(feature = "bench")]
        match bench_cli.parse(&text, &mut args) {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => {
                eprintln!("argusub: {error}");
                std::process::exit(2);
            }
        }

        if text == "--automation" {
            automation = true;
        } else if text.starts_with("--bench") {
            eprintln!("argusub: benchmark flags require a build with --features bench");
            std::process::exit(2);
        } else if text.starts_with("--") {
            eprintln!("argusub: unknown option {text:?}");
            std::process::exit(2);
        } else if path.is_none() {
            path = Some(PathBuf::from(&arg));
        } else {
            eprintln!("argusub: only one file may be opened from the command line");
            std::process::exit(2);
        }
    }

    // The flag is inert unless the debug harness was compiled in.
    let automation = cfg!(all(feature = "automation", debug_assertions))
        && (automation || std::env::var_os("ARGUSUB_AUTOMATION").is_some());

    #[cfg(feature = "bench")]
    let bench_options = if bench_cli.enabled {
        let has_video = path
            .as_deref()
            .is_some_and(|path| !Editor::is_subtitle_path(path));
        match bench_cli.into_options(has_video) {
            Ok(options) => Some(options),
            Err(error) => {
                eprintln!("argusub: {error}");
                std::process::exit(2);
            }
        }
    } else {
        None
    };
    #[cfg(feature = "bench")]
    let bench_enabled = bench_options.is_some();
    #[cfg(not(feature = "bench"))]
    let bench_enabled = false;
    let bounds_override = std::env::var("ARGUSUB_WINDOW_BOUNDS").ok().and_then(|raw| {
        let values: Vec<f32> = raw
            .split(',')
            .map(str::trim)
            .map(str::parse::<f32>)
            .collect::<Result<_, _>>()
            .ok()?;
        (values.len() == 4).then(|| Bounds {
            origin: Point {
                x: px(values[0]),
                y: px(values[1]),
            },
            size: Size {
                width: px(values[2]),
                height: px(values[3]),
            },
        })
    });
    trace::trace!("argusub {} (debug trace on)", env!("CARGO_PKG_VERSION"));

    gpui_kit::application().run(move |cx: &mut App| {
        // Binds the base editor's editing keys (backspace, enter, arrows, undo),
        // so it has to run before the app's own bindings.
        gpui_kit::init(cx);
        cx.bind_keys([
            KeyBinding::new("right", StepForward, Some("SubtitleEditor")),
            KeyBinding::new("left", StepBack, Some("SubtitleEditor")),
            KeyBinding::new("shift-right", StepForward10, Some("SubtitleEditor")),
            KeyBinding::new("shift-left", StepBack10, Some("SubtitleEditor")),
            KeyBinding::new("space", TogglePlay, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-3", SetStartTime, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-4", SetEndTime, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-i", ShiftTimes, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-n", NewSubtitles, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-o", OpenSubtitles, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-shift-o", OpenFile, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-s", SaveSubtitles, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-shift-s", SaveSubtitlesAs, Some("SubtitleEditor")),
            KeyBinding::new("ctrl-,", OpenSettings, Some("SubtitleEditor")),
            // The cue editor has its own key context; file commands must still
            // work while the caret is in it.
            KeyBinding::new("ctrl-n", NewSubtitles, Some("SubtitleEditor > Input")),
            KeyBinding::new("ctrl-s", SaveSubtitles, Some("SubtitleEditor > Input")),
            KeyBinding::new(
                "ctrl-shift-s",
                SaveSubtitlesAs,
                Some("SubtitleEditor > Input"),
            ),
            // Timing shortcuts should still work with the caret in the cue editor.
            KeyBinding::new("ctrl-3", SetStartTime, Some("SubtitleEditor > Input")),
            KeyBinding::new("ctrl-4", SetEndTime, Some("SubtitleEditor > Input")),
            KeyBinding::new("ctrl-i", ShiftTimes, Some("SubtitleEditor > Input")),
            // Row shortcuts are scoped to the cue table, so the cue editor
            // keeps its own copy/paste/delete/undo bindings.
            KeyBinding::new("delete", DeleteLines, Some("CueTable")),
            KeyBinding::new("ctrl-delete", DeleteLines, Some("CueTable")),
            KeyBinding::new("alt-up", MoveLinesUp, Some("CueTable")),
            KeyBinding::new("alt-down", MoveLinesDown, Some("CueTable")),
            KeyBinding::new("ctrl-c", CopyLines, Some("CueTable")),
            KeyBinding::new("ctrl-x", CutLines, Some("CueTable")),
            KeyBinding::new("ctrl-v", PasteLines, Some("CueTable")),
            KeyBinding::new("ctrl-shift-v", PasteOver, Some("CueTable")),
            KeyBinding::new("ctrl-a", SelectAllCues, Some("CueTable")),
            KeyBinding::new("up", SelectPreviousRow, Some("CueTable")),
            KeyBinding::new("down", SelectNextRow, Some("CueTable")),
            KeyBinding::new("shift-up", SelectPreviousRow, Some("CueTable")),
            KeyBinding::new("shift-down", SelectNextRow, Some("CueTable")),
            KeyBinding::new("ctrl-3", SetStartTime, Some("CueTable")),
            KeyBinding::new("ctrl-4", SetEndTime, Some("CueTable")),
            KeyBinding::new("ctrl-i", ShiftTimes, Some("CueTable")),
            KeyBinding::new("escape", DismissRowMenu, Some("CueTable")),
            // Typing a space in the cue editor must not toggle playback.
            KeyBinding::new("space", NoAction, Some("Input")),
        ]);

        let bounds = bounds_override.unwrap_or_else(|| {
            let mut width = WIDTH;
            let mut height = HEIGHT;
            let mut origin = Point {
                x: px(0.),
                y: px(0.),
            };
            if let Some(display) = cx.primary_display() {
                let visible = display.visible_bounds();
                let available_width = (f32::from(visible.size.width) - 8.0).max(900.0);
                let available_height = (f32::from(visible.size.height) - 8.0).max(560.0);
                width = width.min(available_width);
                height = height.min(available_height);
                origin = Point {
                    x: visible.origin.x + px((f32::from(visible.size.width) - width) / 2.0),
                    y: visible.origin.y + px((f32::from(visible.size.height) - height) / 2.0),
                };
            }
            Bounds {
                origin,
                size: Size {
                    width: px(width),
                    height: px(height),
                },
            }
        });
        let focus = std::env::var("ARGUSUB_WINDOW_FOCUS")
            .ok()
            .map(|value| !(value == "0" || value.eq_ignore_ascii_case("false")))
            .unwrap_or(!automation && !bench_enabled);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("argusub".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            show: true,
            focus,
            is_resizable: true,
            window_min_size: Some(Size {
                width: px(900.),
                height: px(560.),
            }),
            kind: WindowKind::Normal,
            ..Default::default()
        };

        let editor_window = cx
            .open_window(options, move |window, cx| {
                let editor = cx.new(|cx| Editor::new(window, cx));
                if let Some(path) = path.clone() {
                    editor.update(cx, |editor, cx| editor.open(path, window, cx));
                }
                let handle = editor.read(cx).focus_handle(cx);
                window.focus(&handle, cx);
                cx.new(|cx| workspace::WorkspaceView::new(editor, cx))
            })
            .expect("opening the editor window");
        #[cfg(feature = "bench")]
        if let Some(options) = bench_options {
            bench::start(editor_window, options, cx);
        }
        #[cfg(all(feature = "automation", debug_assertions))]
        if automation && !bench_enabled {
            editor::automation_hooks::start(editor_window.into(), cx);
        }
        #[cfg(not(all(feature = "automation", debug_assertions)))]
        let _ = editor_window;
        if !automation && !bench_enabled {
            cx.activate(true);
        }
    });
}
