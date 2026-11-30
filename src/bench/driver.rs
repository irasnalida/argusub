//! Runs one benchmark scenario and prints a JSON report.
//!
//! The harness lives in the application binary because the interesting work is
//! `Editor::render`; a standalone criterion benchmark would not have a window,
//! a video surface, or the real event loop. The scenarios are:
//!
//! - `idle`: draw frames with no state changes. This is the floor: layout and
//!   paint only.
//! - `notify`: notify `Editor` before every draw, measuring a full editor
//!   invalidation on every frame (cue-boundary / edit storm).
//! - `playhead`: advance the `Playhead` clock before every draw, measuring the
//!   steady-state playback ticker path without waiting on real-time decode.
//! - `hover`: move the pointer over the video and draw. This is the
//!   pointer-rate path over the video overlay.
//! - `edit`: mutate the anchor cue and notify `Editor` before every draw,
//!   measuring the interactive edit / drag path on the cue table and ASS script.
//! - `playback`: play the video and wait for the application's own frame loop,
//!   so the ticker, subtitle overlay, and real decode cadence are included.
//!
//! `Window::layout_stats` comes from gpui-fast's test-support API, which the
//! `bench` feature enables. Counters come from [`super`].

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow, bail};
use gpui_kit::{
    AnyWindowHandle, App, AsyncApp, LayoutStats, Modifiers, MouseMoveEvent, PlatformInput, Point,
    WindowHandle, px,
};
use serde_json::{Value, json};

use super::{Stat, count, counters_json, reset};
use crate::workspace::WorkspaceView;

/// Which workload to measure.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scenario {
    /// Draw without changing anything.
    #[default]
    Idle,
    /// Notify the editor before every draw.
    Notify,
    /// Advance the playback clock before every draw.
    Playhead,
    /// Move the pointer over the video before every draw.
    Hover,
    /// Edit the anchor cue before every draw (typing / visual drag storm).
    Edit,
    /// Play the video and let the real frame loop drive the draws.
    Playback,
}

impl Scenario {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Notify => "notify",
            Self::Playhead => "playhead",
            Self::Hover => "hover",
            Self::Edit => "edit",
            Self::Playback => "playback",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "idle" | "frame" | "frames" => Some(Self::Idle),
            "notify" | "root" | "notify-root" => Some(Self::Notify),
            "playhead" | "tick" | "clock" => Some(Self::Playhead),
            "hover" | "mouse" | "pointer" => Some(Self::Hover),
            "edit" | "drag" => Some(Self::Edit),
            "playback" | "play" => Some(Self::Playback),
            _ => None,
        }
    }
}

/// Resolved benchmark settings.
#[derive(Clone, Debug)]
pub struct Options {
    pub scenario: Scenario,
    pub frames: usize,
    pub warmup: usize,
    pub settle_ms: u64,
    pub timeout_ms: u64,
    pub output: Option<PathBuf>,
}

/// Command-line accumulator for the benchmark flags.
#[derive(Clone, Debug)]
pub struct Cli {
    pub enabled: bool,
    scenario: Option<Scenario>,
    frames: usize,
    warmup: usize,
    settle_ms: u64,
    timeout_ms: u64,
    output: Option<PathBuf>,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            enabled: false,
            scenario: None,
            frames: 120,
            warmup: 10,
            settle_ms: 1_000,
            timeout_ms: 120_000,
            output: None,
        }
    }
}

impl Cli {
    /// Consumes `arg` and, for flags that take one, the following argument.
    ///
    /// Returns `true` when the argument belonged to the benchmark, `false`
    /// when the caller should handle it. Errors are user-facing strings.
    pub fn parse(
        &mut self,
        arg: &str,
        next: &mut impl Iterator<Item = std::ffi::OsString>,
    ) -> Result<bool, String> {
        let (name, inline) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (arg, None),
        };

        match name {
            "--bench" => {
                self.enabled = true;
                Ok(true)
            }
            "--bench-scenario" => {
                let value = value_of(name, inline, next)?;
                self.scenario = Some(parse_scenario(&value)?);
                self.enabled = true;
                Ok(true)
            }
            "--bench-frames" => {
                let value = value_of(name, inline, next)?;
                self.frames = parse_number(name, &value)?;
                self.enabled = true;
                Ok(true)
            }
            "--bench-warmup" => {
                let value = value_of(name, inline, next)?;
                self.warmup = parse_number(name, &value)?;
                self.enabled = true;
                Ok(true)
            }
            "--bench-settle-ms" => {
                let value = value_of(name, inline, next)?;
                self.settle_ms = parse_number(name, &value)?;
                self.enabled = true;
                Ok(true)
            }
            "--bench-timeout-ms" => {
                let value = value_of(name, inline, next)?;
                self.timeout_ms = parse_number(name, &value)?;
                self.enabled = true;
                Ok(true)
            }
            "--bench-out" => {
                let value = value_of(name, inline, next)?;
                self.output = Some(PathBuf::from(value));
                self.enabled = true;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Resolves defaults once the positional arguments are known.
    pub fn into_options(self, has_video: bool) -> Result<Options, String> {
        if !self.enabled {
            return Err("benchmark mode was not requested".into());
        }
        if self.frames == 0 {
            return Err("--bench-frames must be greater than zero".into());
        }
        let scenario = self.scenario.unwrap_or(if has_video {
            Scenario::Playback
        } else {
            Scenario::Notify
        });
        if matches!(scenario, Scenario::Playback | Scenario::Hover) && !has_video {
            return Err(format!(
                "--bench-scenario {} needs a video file argument",
                scenario.as_str()
            ));
        }
        Ok(Options {
            scenario,
            frames: self.frames,
            warmup: self.warmup,
            settle_ms: self.settle_ms,
            timeout_ms: self.timeout_ms,
            output: self.output,
        })
    }
}

fn value_of(
    name: &str,
    inline: Option<String>,
    next: &mut impl Iterator<Item = std::ffi::OsString>,
) -> Result<String, String> {
    inline
        .or_else(|| {
            next.next()
                .map(|value| value.to_string_lossy().into_owned())
        })
        .ok_or_else(|| format!("{name} needs a value"))
}

fn parse_number<T: std::str::FromStr>(name: &str, value: &str) -> Result<T, String> {
    value
        .parse()
        .map_err(|_| format!("{name}: {value:?} is not a valid number"))
}

fn parse_scenario(value: &str) -> Result<Scenario, String> {
    Scenario::parse(value).ok_or_else(|| {
        format!(
            "--bench-scenario: {value:?} is not one of idle, notify, playhead, hover, edit, playback"
        )
    })
}

/// Starts the benchmark on `window` and exits the application when it ends.
pub fn start(window: WindowHandle<WorkspaceView>, options: Options, cx: &mut App) {
    cx.spawn(async move |cx| {
        let result = run(window, &options, cx).await;
        match result {
            Ok((report, timed_out)) => {
                let text = serde_json::to_string_pretty(&report)
                    .unwrap_or_else(|error| format!("{{\"error\": {error:?}}}"));
                if let Some(path) = &options.output {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if let Err(error) = std::fs::write(path, &text) {
                        eprintln!("bench: writing {}: {error}", path.display());
                    }
                }
                print_summary(&report);
                println!("{text}");
                use std::io::Write as _;
                let _ = std::io::stdout().flush();
                if timed_out {
                    eprintln!("bench: frame loop timed out before the requested frames");
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("bench: {error:#}");
                std::process::exit(1);
            }
        }
        cx.update(|cx| cx.quit());
    })
    .detach();
}

async fn run(
    window: WindowHandle<WorkspaceView>,
    options: &Options,
    cx: &mut AsyncApp,
) -> Result<(Value, bool)> {
    // Let the window lay out, the video open, and the first frames settle.
    cx.background_executor()
        .timer(Duration::from_millis(options.settle_ms))
        .await;

    let expect_video = matches!(options.scenario, Scenario::Playback | Scenario::Hover)
        || window.update(cx, |root, _, cx| root.editor().read(cx).bench_has_video())?;
    wait_until_ready(window, expect_video, cx).await?;

    // Drawing must go through an untyped handle: a typed `update` already
    // leases the root view, and `Window::draw` renders that root again.
    let draw_window: AnyWindowHandle = window.into();

    let run_started;
    let mut timed_out = false;

    match options.scenario {
        Scenario::Idle => {
            prepare_synthetic(window, draw_window, cx)?;
            for _ in 0..options.warmup {
                draw(draw_window, cx)?;
            }
            reset_counters(window, cx)?;
            run_started = Instant::now();
            for _ in 0..options.frames {
                draw(draw_window, cx)?;
            }
        }
        Scenario::Notify => {
            prepare_synthetic(window, draw_window, cx)?;
            for _ in 0..options.warmup {
                notify_root_and_draw(draw_window, cx)?;
            }
            reset_counters(window, cx)?;
            run_started = Instant::now();
            for _ in 0..options.frames {
                notify_root_and_draw(draw_window, cx)?;
            }
        }
        Scenario::Playhead => {
            prepare_synthetic(window, draw_window, cx)?;
            for step in 0..options.warmup {
                step_playhead_and_draw(draw_window, step + 1, cx)?;
            }
            reset_counters(window, cx)?;
            run_started = Instant::now();
            for frame in 0..options.frames {
                step_playhead_and_draw(draw_window, options.warmup + frame + 1, cx)?;
            }
        }
        Scenario::Hover => {
            prepare_synthetic(window, draw_window, cx)?;
            let bounds = window
                .update(cx, |root, _, cx| {
                    let editor = root.editor();
                    editor.read(cx).bench_video_bounds()
                })?
                .ok_or_else(|| anyhow!("no video bounds; open a video for the hover benchmark"))?;
            if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
                bail!("the video box has no size; the window may not have drawn yet");
            }
            let center = bounds.center();
            for step in 0..options.warmup {
                hover_and_draw(draw_window, center, step, cx)?;
            }
            reset_counters(window, cx)?;
            run_started = Instant::now();
            for frame in 0..options.frames {
                hover_and_draw(draw_window, center, options.warmup + frame, cx)?;
            }
        }
        Scenario::Edit => {
            prepare_synthetic(window, draw_window, cx)?;
            for step in 0..options.warmup {
                edit_and_draw(draw_window, step + 1, cx)?;
            }
            reset_counters(window, cx)?;
            run_started = Instant::now();
            for frame in 0..options.frames {
                edit_and_draw(draw_window, options.warmup + frame + 1, cx)?;
            }
        }
        Scenario::Playback => {
            let started_playing = window.update(cx, |root, _, cx| {
                let editor = root.editor();
                editor.update(cx, |editor, _| editor.bench_play())
            })?;
            if !started_playing {
                bail!("the video did not become ready to play");
            }

            let deadline = Instant::now() + Duration::from_millis(options.timeout_ms);
            if options.warmup > 0 {
                reset_counters(window, cx)?;
                loop {
                    let frames = fetch_playback_frames(window, cx)?;
                    if frames >= options.warmup as u64 {
                        break;
                    }
                    if Instant::now() >= deadline {
                        timed_out = true;
                        break;
                    }
                    cx.background_executor()
                        .timer(Duration::from_millis(8))
                        .await;
                }
            } else {
                // Let the decoder and the ticker start advancing before the
                // measured window begins.
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
            }

            reset_counters(window, cx)?;
            run_started = Instant::now();

            while !timed_out {
                let frames = fetch_playback_frames(window, cx)?;
                if frames >= options.frames as u64 {
                    break;
                }
                if Instant::now() >= deadline {
                    timed_out = true;
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
            }
        }
    }

    let elapsed = run_started.elapsed();
    let stats = window.update(cx, |_, window, _| window.layout_stats())?;
    let config = window.update(cx, |root, window, cx| {
        let editor = root.editor();
        editor.read(cx).bench_config(window)
    })?;

    let report = json!({
        "scenario": options.scenario.as_str(),
        "requested_frames": options.frames,
        "warmup_frames": options.warmup,
        "settle_ms": options.settle_ms,
        "timeout_ms": options.timeout_ms,
        "elapsed_ms": elapsed.as_secs_f64() * 1_000.0,
        "frames_drawn": stats.frames,
        "completed": !timed_out && stats.frames >= options.frames as u64,
        "layout": layout_json(&stats),
        "counters": counters_json(),
        "config": config,
    });
    Ok((report, timed_out))
}

fn prepare_synthetic(
    window: WindowHandle<WorkspaceView>,
    draw_window: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Result<()> {
    window.update(cx, |root, _, cx| {
        let editor = root.editor();
        editor.update(cx, |editor, cx| editor.bench_prepare_synthetic(cx));
    })?;
    draw(draw_window, cx)?;
    Ok(())
}

fn draw(window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, window, cx| {
        window.draw(cx).clear(cx);
    })?;
    Ok(())
}

fn notify_root_and_draw(window: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |root, _, cx| {
        let Ok(root) = root.downcast::<WorkspaceView>() else {
            return;
        };
        let editor = root.read(cx).editor();
        editor.update(cx, |_, cx| {
            count(Stat::HarnessNotify);
            cx.notify();
        });
    })?;
    draw(window, cx)?;
    Ok(())
}

fn step_playhead_and_draw(window: AnyWindowHandle, step: usize, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |root, _, cx| {
        let Ok(root) = root.downcast::<WorkspaceView>() else {
            return;
        };
        let editor = root.read(cx).editor();
        editor.update(cx, |editor, cx| editor.bench_step_playhead(step, cx));
    })?;
    draw(window, cx)?;
    Ok(())
}

fn edit_and_draw(window: AnyWindowHandle, step: usize, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |root, _, cx| {
        let Ok(root) = root.downcast::<WorkspaceView>() else {
            return;
        };
        let editor = root.read(cx).editor();
        editor.update(cx, |editor, cx| editor.bench_step_edit(step, cx));
    })?;
    draw(window, cx)?;
    Ok(())
}

fn hover_and_draw(
    window: AnyWindowHandle,
    center: Point<gpui_kit::Pixels>,
    step: usize,
    cx: &mut AsyncApp,
) -> Result<()> {
    // A one-pixel wobble makes every move change the hover position;
    // otherwise the second and later moves are deduplicated.
    let offset = px(if step.is_multiple_of(2) { 0.0 } else { 1.0 });
    let position = Point {
        x: center.x + offset,
        y: center.y + offset,
    };
    window.update(cx, |_, window, cx| {
        window.dispatch_event(
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: None,
                modifiers: Modifiers::default(),
            }),
            cx,
        );
        window.draw(cx).clear(cx);
    })?;
    Ok(())
}

fn fetch_playback_frames(window: WindowHandle<WorkspaceView>, cx: &mut AsyncApp) -> Result<u64> {
    let result = window.update(cx, |root, window, cx| {
        let editor = root.editor();
        editor
            .read(cx)
            .bench_keep_playing()
            .map(|()| window.layout_stats().frames)
    })?;
    result.map_err(|error| anyhow!(error))
}

fn reset_counters(window: WindowHandle<WorkspaceView>, cx: &mut AsyncApp) -> Result<()> {
    window.update(cx, |_, window, _| {
        reset();
        window.reset_layout_stats();
    })?;
    Ok(())
}

async fn wait_until_ready(
    window: WindowHandle<WorkspaceView>,
    expect_video: bool,
    cx: &mut AsyncApp,
) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let ready = window.update(cx, |root, _, cx| {
            let editor = root.editor();
            editor.read(cx).bench_ready(expect_video)
        })?;
        if ready {
            return Ok(());
        }
        if Instant::now() >= deadline {
            if expect_video {
                bail!("the video or dictionary did not become ready within 10s");
            } else {
                bail!("the dictionary did not finish loading within 10s");
            }
        }
        cx.background_executor()
            .timer(Duration::from_millis(50))
            .await;
    }
}

fn layout_json(stats: &LayoutStats) -> Value {
    let frames = stats.frames.max(1);
    let ms = |duration: Duration| duration.as_secs_f64() * 1_000.0;
    let per_frame = |total: f64| total / frames as f64;

    let build_ms = ms(stats.build_time);
    let prepaint_ms = ms(stats.prepaint_time);
    let paint_ms = ms(stats.paint_time);
    let measure_ms = ms(stats.measure_time);
    let shape_ms = ms(stats.shape_time);
    let compute_layout_ms = ms(stats.compute_layout_time);

    json!({
        "frames": stats.frames,
        "build_ms_total": build_ms,
        "build_ms_per_frame": per_frame(build_ms),
        "prepaint_ms_total": prepaint_ms,
        "prepaint_ms_per_frame": per_frame(prepaint_ms),
        "paint_ms_total": paint_ms,
        "paint_ms_per_frame": per_frame(paint_ms),
        "nodes_created": stats.nodes_created,
        "nodes_reused": stats.nodes_reused,
        "nodes_freed": stats.nodes_freed,
        "style_compares": stats.style_compares,
        "style_writes": stats.style_writes,
        "children_writes": stats.children_writes,
        "measure_rebinds": stats.measure_rebinds,
        "measurements_kept": stats.measurements_kept,
        "measurements_replayed": stats.measurements_replayed,
        "measure_calls": stats.measure_calls,
        "measure_ms_total": measure_ms,
        "measure_ms_per_frame": per_frame(measure_ms),
        "compute_layout_calls": stats.compute_layout_calls,
        "compute_layout_ms_total": compute_layout_ms,
        "compute_layout_ms_per_frame": per_frame(compute_layout_ms),
        "lines_shaped": stats.lines_shaped,
        "shape_ms_total": shape_ms,
        "shape_ms_per_frame": per_frame(shape_ms),
        "views_built": stats.views_built,
        "views_reused": stats.views_reused,
        "views_built_per_frame": stats.views_built as f64 / frames as f64,
        "views_reused_per_frame": stats.views_reused as f64 / frames as f64,
        "layer_frames_composited": stats.layer_frames_composited,
        "layer_frames_repainted": stats.layer_frames_repainted,
        "tiles_dirtied": stats.tiles_dirtied,
        "layer_rebuilds_for_input": stats.layer_rebuilds_for_input,
        "layers_demoted": stats.layers_demoted,
    })
}

fn print_summary(report: &Value) {
    let layout = &report["layout"];
    let counters = &report["counters"];
    eprintln!(
        "bench: scenario={} frames={} views_built/frame={:.1} rows_rendered={} \
         style_header_parses={} editor_renders={} lines_shaped={} build_ms/frame={:.2}",
        report["scenario"].as_str().unwrap_or("?"),
        report["frames_drawn"].as_u64().unwrap_or(0),
        layout["views_built_per_frame"].as_f64().unwrap_or(0.0),
        counters["rows_rendered"].as_u64().unwrap_or(0),
        counters["style_header_parses"].as_u64().unwrap_or(0),
        counters["editor_renders"].as_u64().unwrap_or(0),
        layout["lines_shaped"].as_u64().unwrap_or(0),
        layout["build_ms_per_frame"].as_f64().unwrap_or(0.0),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn args(values: &[&str]) -> std::vec::IntoIter<OsString> {
        values
            .iter()
            .map(|value| OsString::from(*value))
            .collect::<Vec<_>>()
            .into_iter()
    }

    #[test]
    fn defaults_to_notify_without_a_video() {
        let cli = Cli {
            enabled: true,
            ..Cli::default()
        };
        let options = cli.into_options(false).unwrap();
        assert_eq!(options.scenario, Scenario::Notify);
        assert_eq!(options.frames, 120);
    }

    #[test]
    fn defaults_to_playback_with_a_video() {
        let cli = Cli {
            enabled: true,
            ..Cli::default()
        };
        let options = cli.into_options(true).unwrap();
        assert_eq!(options.scenario, Scenario::Playback);
    }

    #[test]
    fn parses_inline_and_separate_values() {
        let mut cli = Cli::default();
        let mut none = args(&[]);
        assert!(cli.parse("--bench", &mut none).unwrap());
        assert!(cli.parse("--bench-frames=7", &mut none).unwrap());
        assert!(cli.parse("--bench-timeout-ms=45000", &mut none).unwrap());

        let mut next = args(&["hover"]);
        assert!(cli.parse("--bench-scenario", &mut next).unwrap());
        assert_eq!(cli.frames, 7);
        assert_eq!(cli.timeout_ms, 45_000);
        assert_eq!(cli.scenario, Some(Scenario::Hover));
    }

    #[test]
    fn allows_playhead_without_a_video() {
        let mut next = args(&["playhead"]);
        let mut cli = Cli::default();
        assert!(cli.parse("--bench-scenario", &mut next).unwrap());
        let options = cli.into_options(false).unwrap();
        assert_eq!(options.scenario, Scenario::Playhead);
    }

    #[test]
    fn allows_edit_and_drag_alias_without_a_video() {
        for flag in ["edit", "drag"] {
            let mut next = args(&[flag]);
            let mut cli = Cli::default();
            assert!(cli.parse("--bench-scenario", &mut next).unwrap());
            let options = cli.into_options(false).unwrap();
            assert_eq!(options.scenario, Scenario::Edit);
        }
    }

    #[test]
    fn rejects_playback_without_a_video() {
        let mut next = args(&["playback"]);
        let mut cli = Cli::default();
        assert!(cli.parse("--bench-scenario", &mut next).unwrap());
        assert!(cli.into_options(false).is_err());
    }

    #[test]
    fn rejects_zero_frames() {
        let mut next = args(&["0"]);
        let mut cli = Cli::default();
        assert!(cli.parse("--bench-frames", &mut next).unwrap());
        assert!(cli.into_options(true).is_err());
    }
}
