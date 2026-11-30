//! Frame-work benchmarks for the render path.
//!
//! Build with `--features bench`. That feature turns on gpui-fast's
//! `test-support` API, which exposes `Window::layout_stats`, and compiles in
//! the counters below around the hot render paths. Without the feature every
//! counter is an empty inline function, so a normal build pays nothing.
//!
//! Run a scenario after opening a video:
//!
//! ```text
//! cargo run --release --features bench -- \
//!     --bench-scenario playback --bench-frames 240 path\to\video.mkv
//! ```
//!
//! The report is JSON on stdout and, with `--bench-out`, in a file. See
//! [`driver`] for the scenarios and the fields they report.

#[cfg(feature = "bench")]
pub mod driver;

#[cfg(feature = "bench")]
pub use driver::{Cli, start};

#[cfg(feature = "bench")]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "bench")]
use std::time::Instant;

/// A counted or timed piece of render work.
///
/// The `Time` variants are written by [`timer`]; the others by [`count`] and
/// [`add`]. Both share the same index space so a report can name them
/// consistently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Stat {
    // Render passes.
    WorkspaceRender,
    WorkspaceRenderTime,
    EditorRender,
    EditorRenderTime,
    PlaybackControlsRender,
    PlaybackControlsRenderTime,
    StatusRender,
    StatusRenderTime,
    CueTableRender,
    CueTableRenderTime,
    CueTableRowsTime,
    CueTableSyncTime,
    CueTableRowsFormatted,
    VisualLinesTime,
    CuesScanned,
    RowsRendered,

    // Derived work that should not run every frame.
    StyleHeaderParse,
    StyleHeaderParseTime,
    DictionaryTokenize,
    DictionaryTokenizeTime,
    DictionaryTokens,

    // Render-time side effects.
    SyncAssTime,
    SyncVectorShapeTime,
    SyncCueStyleTime,
    SyncVideoZoomTime,
    AssPublish,

    // Invalidation sources.
    PlaybackNotify,
    ActiveCueNotify,
    HoverNotify,
    #[allow(dead_code)]
    HarnessNotify,

    /// Not a real counter; gives the arrays their length.
    Count,
}

impl Stat {
    /// Number of variants, used for the counter arrays.
    #[allow(dead_code)]
    pub const COUNT: usize = Stat::Count as usize;
}

#[cfg(feature = "bench")]
static COUNTS: [AtomicU64; Stat::COUNT] = [const { AtomicU64::new(0) }; Stat::COUNT];
#[cfg(feature = "bench")]
static NANOS: [AtomicU64; Stat::COUNT] = [const { AtomicU64::new(0) }; Stat::COUNT];

/// Count one occurrence of `stat`.
#[cfg(feature = "bench")]
#[inline(always)]
pub fn count(stat: Stat) {
    COUNTS[stat as usize].fetch_add(1, Ordering::Relaxed);
}

/// Count `n` occurrences of `stat`.
#[cfg(feature = "bench")]
#[inline(always)]
pub fn add(stat: Stat, n: u64) {
    if n != 0 {
        COUNTS[stat as usize].fetch_add(n, Ordering::Relaxed);
    }
}

/// Count one occurrence of `stat`. No-op without the `bench` feature.
#[cfg(not(feature = "bench"))]
#[inline(always)]
pub fn count(_stat: Stat) {}

/// Count `n` occurrences of `stat`. No-op without the `bench` feature.
#[cfg(not(feature = "bench"))]
#[inline(always)]
pub fn add(_stat: Stat, _n: u64) {}

/// Measures the time until it is dropped and adds it to `stat`'s timing.
#[cfg(feature = "bench")]
pub struct Timer {
    start: Instant,
    stat: Stat,
}

#[cfg(feature = "bench")]
impl Drop for Timer {
    fn drop(&mut self) {
        let nanos = self.start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        NANOS[self.stat as usize].fetch_add(nanos, Ordering::Relaxed);
    }
}

/// Starts a timer for `stat`.
#[cfg(feature = "bench")]
#[inline(always)]
pub fn timer(stat: Stat) -> Timer {
    Timer {
        start: Instant::now(),
        stat,
    }
}

/// A no-op timer without the `bench` feature.
#[cfg(not(feature = "bench"))]
pub struct Timer;

/// Starts a no-op timer without the `bench` feature.
#[cfg(not(feature = "bench"))]
#[inline(always)]
pub fn timer(_stat: Stat) -> Timer {
    Timer
}

#[cfg(feature = "bench")]
pub fn reset() {
    for counter in &COUNTS {
        counter.store(0, Ordering::Relaxed);
    }
    for nanos in &NANOS {
        nanos.store(0, Ordering::Relaxed);
    }
}

#[cfg(feature = "bench")]
fn count_of(stat: Stat) -> u64 {
    COUNTS[stat as usize].load(Ordering::Relaxed)
}

#[cfg(feature = "bench")]
fn millis_of(stat: Stat) -> f64 {
    NANOS[stat as usize].load(Ordering::Relaxed) as f64 / 1_000_000.0
}

/// The app-level counters as JSON.
#[cfg(feature = "bench")]
pub fn counters_json() -> serde_json::Value {
    use serde_json::json;

    json!({
        "workspace_renders": count_of(Stat::WorkspaceRender),
        "editor_renders": count_of(Stat::EditorRender),
        "playback_controls_renders": count_of(Stat::PlaybackControlsRender),
        "status_renders": count_of(Stat::StatusRender),
        "cue_table_renders": count_of(Stat::CueTableRender),
        "cue_table_rows_formatted": count_of(Stat::CueTableRowsFormatted),
        "rows_rendered": count_of(Stat::RowsRendered),
        "style_header_parses": count_of(Stat::StyleHeaderParse),
        "dictionary_tokenizations": count_of(Stat::DictionaryTokenize),
        "dictionary_tokens": count_of(Stat::DictionaryTokens),
        "cues_scanned": count_of(Stat::CuesScanned),
        "ass_publishes": count_of(Stat::AssPublish),
        "notifies": {
            "playback": count_of(Stat::PlaybackNotify),
            "active_cue": count_of(Stat::ActiveCueNotify),
            "hover": count_of(Stat::HoverNotify),
            "harness": count_of(Stat::HarnessNotify),
        },
        "timings_ms": {
            "workspace_render": millis_of(Stat::WorkspaceRenderTime),
            "editor_render": millis_of(Stat::EditorRenderTime),
            "playback_controls_render": millis_of(Stat::PlaybackControlsRenderTime),
            "status_render": millis_of(Stat::StatusRenderTime),
            "cue_table_render": millis_of(Stat::CueTableRenderTime),
            "cue_table_rows": millis_of(Stat::CueTableRowsTime),
            "cue_table_sync": millis_of(Stat::CueTableSyncTime),
            "visual_lines": millis_of(Stat::VisualLinesTime),
            "style_header_parse": millis_of(Stat::StyleHeaderParseTime),
            "dictionary_tokenize": millis_of(Stat::DictionaryTokenizeTime),
            "sync_ass": millis_of(Stat::SyncAssTime),
            "sync_vector_shape": millis_of(Stat::SyncVectorShapeTime),
            "sync_cue_style": millis_of(Stat::SyncCueStyleTime),
            "sync_video_zoom": millis_of(Stat::SyncVideoZoomTime),
        },
    })
}
