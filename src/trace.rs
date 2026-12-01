//! Stderr tracing for the debug build.
//!
//! argusub is a console-subsystem binary, so these lines appear in the terminal
//! it was started from (and in `cargo run`). Release builds compile them out.
//!
//! A typical session looks like:
//!
//! ```text
//! [argusub] open video: D:\clips\a.mkv
//! [argusub] open subtitles: D:\clips\a.ass (343 cues, parsed, 1920x1080)
//! [argusub] libass: full @0ms (343 events)
//! [argusub] edit: cue 12 Source "Hello ther"
//! [argusub] libass: visible @31200ms (2 events)
//! [argusub] seek: cue 12 @ 31200ms (frame 748)
//! [argusub] libass: full @31200ms (343 events)
//! ```

#[cfg(debug_assertions)]
macro_rules! trace {
    ($($arg:tt)*) => {
        eprintln!("[argusub] {}", format_args!($($arg)*))
    };
}

/// Silent in release builds.
#[cfg(not(debug_assertions))]
macro_rules! trace {
    ($($arg:tt)*) => {
        if false {
            let _ = format_args!($($arg)*);
        }
    };
}

pub(crate) use trace;

/// Shortens free-form text so a whole edit fits on one log line.
pub(crate) fn excerpt(text: &str) -> String {
    const LIMIT: usize = 48;
    let mut out = String::with_capacity(LIMIT + 3);
    let mut taken = 0;
    for ch in text.chars() {
        if taken == LIMIT {
            out.push('…');
            break;
        }
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => continue,
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
        taken += 1;
    }
    out
}
