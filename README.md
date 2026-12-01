# Argusub

A subtitle editor for Windows, inspired by Aegisub. It plays video through
FFmpeg and DirectComposition, renders subtitles with libass, and edits ASS/SSA
and SRT files with a cue table, source/translation editors, styles, visual
typesetting tools, and a CC-CEDICT word panel.

Argusub is early in development. The UI and file layout still change between
branches, and it is not yet a drop-in Aegisub replacement.

## Features

- **Video playback** through FFmpeg with D3D11VA hardware decode, presented in a
  DirectComposition surface (`crates/gpui_video`).
- **ASS/SSA and SRT** loading, editing, saving, and export, including SRT to ASS
  conversion, encoding selection, and style catalogs. Videos and subtitles can
  be dragged from Explorer onto the window to open them.
- **Cue table** with source and translation columns, CPS, active-cue tracking,
  multi-selection, and row shortcuts.
- **Two-pane cue editor**: source on top, translation below. Inline formatting
  and the visual typesetting tools target the translation.
- **Visual typesetting**: drag, rotate, scale, rectangular clip, vector clip,
  and a drawing tool for ASS `\p` shapes with presets and a faint guide box
  showing the shape's original placement.
- **Style Manager / Style Editor**, resample-resolution dialog, and an unsaved
  changes prompt.
- **CC-CEDICT dictionary** beside the cue table. The selected cue is segmented
  with forward maximum matching over the dictionary headwords and shown with
  tone-marked pinyin and definitions.
- **OCR** through Gemini for subtitle crops. The API key is stored in Windows
  Credential Manager, not in a config file.
- **Debug automation harness** for driving the UI and capturing screenshots
  without `SendInput` (see below).

## Status

- Windows 10/11 x64 only.
- The application code does not yet declare a license.
- The dictionary panel is optional; without the data file it reports the missing
  path.
- The tokenizer is deliberately simple forward maximum matching. Ambiguous
  strings can be segmented differently than a frequency-based segmenter would.

## Requirements

- Windows 10 or 11, x64.
- Rust 1.85 or newer (the workspace uses edition 2024) with the
  `x86_64-pc-windows-msvc` toolchain.
- Visual Studio Build Tools with the C++ workload, plus a Windows SDK.
- FFmpeg 9.x development libraries (headers, import libraries, DLLs) and LLVM's
  `libclang` for `ffmpeg-next`/bindgen.
- libass development libraries.
- The FFmpeg and libass DLLs on `PATH` when running.

The easiest way to get FFmpeg and libass is vcpkg:

```powershell
$env:VCPKG_ROOT = "C:\path\to\vcpkg"
& "$env:VCPKG_ROOT\vcpkg.exe" install ffmpeg:x64-windows libass:x64-windows
$env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"
$env:PATH = "$env:VCPKG_ROOT\installed\x64-windows\bin;$env:PATH"
```

Alternatively, point the build at existing builds:

- `FFMPEG_DIR` — a shared FFmpeg build with `include/` and `lib/`.
- `LIBASS_DIR` — a folder containing `lib/ass.lib` (used by
  `crates/libass_render/build.rs`).

If your FFmpeg is not 9.x, adjust the `ffmpeg-next` version in
`crates/gpui_video/Cargo.toml` to match.

## Build and run

```powershell
cargo build
cargo run
```

Open a video with `Ctrl+Shift+O`, or pass a file on the command line:

```powershell
cargo run -- "D:\clips\episode.mkv"
cargo run -- "D:\clips\episode.ass"
```

The debug build is a console binary: tracing goes to stderr. Release builds
compile the trace calls out.

Useful checks:

```powershell
cargo test
cargo test -p gpui-automation
cargo clippy --all-targets
cargo fmt -- --check
```

## Render benchmarks

`--features bench` exposes GPUI Fast's `Window::layout_stats` API and compiles
in counters around the render path. It is a test-support build: use it for
relative comparisons, not for shipping.

```powershell
# Real playback: event-driven updates, subtitle overlay and decoder cadence included.
cargo run --release --features bench -- .\episode.mkv `
    --bench-scenario playback --bench-frames 240
```

Or use the wrapper, which saves the report under `bench\runs\` and refreshes
the dashboard data:

```powershell
.\scripts\bench.ps1 -Video .\episode.mkv -Scenario playback -Frames 240
```

The whole `bench\` folder is ignored by Git: reports, fixtures, `data.js`, and
the dashboard itself are local artifacts. Open `bench\index.html` directly in a
browser after a run. The page reads `bench\data.js`, so no web server is needed.

`bench.ps1` calls `scripts\bench-report.ps1` at the end. Run that script
manually after invoking the binary yourself:

```powershell
.\scripts\bench-report.ps1
```

If PowerShell blocks local scripts, run them with
`powershell -ExecutionPolicy Bypass -File .\scripts\bench.ps1 ...`.

Scenarios:

- `idle`: draw frames with no state changes. The layout/paint floor.
- `notify`: notify `Editor` before every draw, measuring a full editor
  invalidation on every frame.
- `playhead`: advance the playback clock before every draw, measuring the
  steady-state playback notification path without waiting on real-time video decode.
- `hover`: move the pointer over the video before every draw.
- `edit`: mutate the anchor cue and notify `Editor` before every draw,
  measuring the interactive edit / drag path on the cue table and ASS script.
- `playback`: play the video and wait for the application's own frame loop.
  Requires a video; `playback` is the default when one is given, `notify`
  otherwise.

`playback` waits up to `--bench-timeout-ms` (120 s by default, `-TimeoutMs` in
the wrapper) for the requested frames. Increase it for long clips or high
frame counts.

The report is JSON on stdout and in `--bench-out <path>`. The fields to compare
between branches:

- `layout.views_built_per_frame` / `views_reused_per_frame`: how much of the
  view tree was rebuilt. A playhead-only change should build only the views
  that read the playhead.
- `layout.lines_shaped`, `layout.nodes_created`, `layout.style_writes`:
  inline element work and layout churn, including `uniform_list` rows.
- `layout.build_ms_per_frame`, `prepaint_ms_per_frame`, `paint_ms_per_frame`:
  where the frame went.
- `counters.editor_renders`: how often the root view ran.
- `counters.style_header_parses`, `counters.dictionary_tokenizations`,
  `counters.cues_scanned`, `counters.rows_rendered`: work that should happen
  on change, not per frame.
- `counters.timings_ms`: wall time spent in the render-time syncs and in the
  derived-work paths.

Use the same video, window size, subtitle file and scenario when comparing
runs. Warm-up is excluded from the report counters, but the first frames after
opening a video still differ from steady playback, so run each scenario a few
times.

## CC-CEDICT dictionary

The dictionary data is not bundled. Download CC-CEDICT from
<https://www.mdbg.net/chinese/dictionary?page=cc-cedict> or
<https://cc-cedict.org/>, then copy `cedict_ts.u8` to:

```text
%LOCALAPPDATA%\Argusub\cedict_ts.u8
```

Or set `ARGUSUB_CEDICT` to a different path. The panel loads the file in the
background when the editor opens. It indexes both simplified and traditional
headwords, keeps separate readings, and shows tone-marked pinyin.

**License:** CC-CEDICT is licensed under
[CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). If you
redistribute the dictionary or derived data with Argusub, keep the attribution
and share the dictionary data under the same license.

## Keyboard shortcuts

The same reference is available in **File > Settings... > Shortcuts**.

| Shortcut | Action |
| --- | --- |
| `Ctrl+N` | New subtitles |
| `Ctrl+O` | Open subtitles |
| `Ctrl+Shift+O` | Open video |
| `Ctrl+S` | Save subtitles |
| `Ctrl+Shift+S` | Save subtitles as |
| `Ctrl+,` | Open settings |
| `Space` | Play / pause (outside the cue editor) |
| `Left` / `Right` | Step one frame |
| `Shift+Left` / `Shift+Right` | Step ten frames |
| `Ctrl+3` | Set the selected cue start to the playhead |
| `Ctrl+4` | Set the selected cue end to the playhead |
| `Ctrl+I` | Shift Times dialog |

Cue table:

| Shortcut | Action |
| --- | --- |
| `Up` / `Down` | Select previous / next row |
| `Shift+Up` / `Shift+Down` | Extend the selection |
| `Delete` / `Ctrl+Delete` | Delete selected rows |
| `Alt+Up` / `Alt+Down` | Move selected rows |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Copy / cut / paste rows |
| `Ctrl+Shift+V` | Paste Lines Over dialog |
| `Ctrl+A` | Select all rows |
| `Escape` | Dismiss the row menu |

## Automation harness

For local UI testing, Argusub can expose a line-delimited JSON channel on
stdin/stdout. The bridge lives in
[`crates/gpui-automation`](crates/gpui-automation/README.md) and can be reused
by other GPUI Fast apps; Argusub supplies its state and action names through a
small `Hooks` implementation. It is debug-only and requires the `automation`
feature:

```powershell
cargo build --features automation
```

Then either launch the binary with `--automation` and drive its stdin/stdout, or
use the PowerShell helper:

```powershell
Set-ExecutionPolicy -Scope Process -ExecutionPolicy Bypass -Force
. .\scripts\automation.ps1

$s = Start-ArgusubAutomation -AppArguments 'D:\clips\episode.ass'
Send-ArgusubCommand -Session $s -Command @{ cmd = 'click'; x = 400; y = 570 }
Save-ArgusubScreenshot -Session $s -Path 'target\automation\shot.png'
Save-ArgusubScreenshot -Session $s -Path 'target\automation\shot-video.png' -IncludeVideo
Stop-ArgusubAutomation -Session $s
```

The channel supports `ping`, `bounds`, `state`, `tree`, `screenshot`, `move`,
`click`, `drag`, `scroll`, `key`, `type`, `action`, `custom`, and `quit`. Input
is dispatched through the same GPUI path as real input, so it does not move the
cursor or take focus. The crate ships a generic PowerShell helper under
[`crates/gpui-automation/scripts`](crates/gpui-automation/scripts/automation.ps1);
the repository script is the Argusub-specific wrapper.

The `custom` command also accepts window-targeted commands for the separate
dialog windows: `window-screenshot`, `window-click`, `window-key`,
`window-scroll`, and `window-tree`. Each takes a `target` such as `settings`,
`style-manager`, `export`, or a suffix of the window's root-type name.

`screenshot-combined` (alias `combined-screenshot`) renders the GPUI scene and
pastes the current video frame into the video pane, because the native video
surface is not part of `render_to_image`. It takes `{path, time_ms?}`, only
targets the main window, and keeps GPUI overlays such as the visual-tool
handles and OCR crop on top. The frame is video-only: libass subtitles are
composited into the native surface, not the decoded frame.
`Save-ArgusubScreenshot -IncludeVideo` sends this command; `-TimeMs` selects a
frame other than the playhead.

Two environment variables help keep the window out of the way:

- `ARGUSUB_WINDOW_BOUNDS=x,y,w,h` — window position and size in logical pixels.
- `ARGUSUB_WINDOW_FOCUS=0` — open without activating the window.

The harness is compiled out of normal builds. It is not a network service.

## Project layout

```text
src/
  main.rs              window setup, key bindings, command-line flags
  editor/              editor window, table, cue editor, tools, dialogs
  ass/                 ASS parsing, script generation, styles, export
  subtitles.rs         cue model and ASS/SRT conversion
  dictionary/          CC-CEDICT loading, pinyin, tokenization
  ocr.rs               Gemini OCR
  secrets.rs           Windows Credential Manager storage
crates/
  gpui-automation/     reusable stdin/stdout debug bridge
  gpui_video/          FFmpeg + D3D11VA video surface (see its README)
  libass_render/       minimal libass wrapper
scripts/
  automation.ps1       Argusub-specific automation helper
```

## Contributing

Run `cargo fmt`, `cargo clippy --all-targets`, and `cargo test` before sending
changes. The workspace lints deny `todo!` and `dbg!`; keep UI changes consistent
with the surrounding modules and use the automation harness for repeatable UI
checks.

## Third-party components

- [GPUI Fast](https://crates.io/crates/gpui-fast) and
  [GPUI Kit](https://crates.io/crates/gpui-kit) — UI engine and widgets.
- [FFmpeg](https://ffmpeg.org/) — video decoding.
- [libass](https://github.com/libass/libass) — subtitle rendering.
- [CC-CEDICT](https://cc-cedict.org/) — Chinese-English dictionary data
  (CC BY-SA 4.0).

`crates/gpui_video` and `crates/libass_render` declare Apache-2.0 in their
manifests. The application code does not currently declare a license.
