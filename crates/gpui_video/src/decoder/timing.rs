//! Timing helpers: timestamp conversions, seeking, and the audio-clock paced
//! waits that keep video frames in step with sound.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

use anyhow::Result;
use ffmpeg::{Rational, frame::Video as VideoFrame};
use ffmpeg_next as ffmpeg;

use super::{Command, Control, Shared};
use crate::audio::AudioPlayer;

pub fn frame_pts_us(frame: &VideoFrame, time_base: Rational) -> Option<i64> {
    let pts = frame.pts()?;
    if pts == ffmpeg::ffi::AV_NOPTS_VALUE {
        return None;
    }
    Some(
        (i128::from(pts) * i128::from(time_base.numerator()) * 1_000_000
            / i128::from(time_base.denominator().max(1))) as i64,
    )
}

pub fn pts_us_to_frame(pts_us: i64, fps: f64) -> usize {
    ((pts_us as f64 * fps) / 1_000_000.0).round().max(0.0) as usize
}

pub fn frame_to_pts_us(frame: usize, fps: f64) -> i64 {
    ((frame as f64 * 1_000_000.0) / fps).round() as i64
}

/// Fits `source` inside `box` keeping the aspect ratio, never upscaling, with
/// even dimensions. A zero box means "no limit".
pub fn compute_scaled_size(source_w: u32, source_h: u32, box_w: u32, box_h: u32) -> (u32, u32) {
    let even = |value: f64| ((value.round() as u32).max(2)) & !1;
    if box_w == 0 || box_h == 0 {
        return (even(source_w as f64), even(source_h as f64));
    }
    let scale = (box_w as f64 / source_w as f64)
        .min(box_h as f64 / source_h as f64)
        .min(1.0);
    (even(source_w as f64 * scale), even(source_h as f64 * scale))
}

pub fn seek_input(input: &mut ffmpeg::format::context::Input, target_us: i64) -> Result<()> {
    let timestamp =
        (i128::from(target_us.max(0)) * i128::from(ffmpeg::ffi::AV_TIME_BASE) / 1_000_000) as i64;
    // SAFETY: `input` is a valid, uniquely borrowed `AVFormatContext`.
    unsafe {
        let status = ffmpeg::ffi::avformat_seek_file(
            input.as_mut_ptr(),
            -1,
            i64::MIN,
            timestamp,
            timestamp,
            ffmpeg::ffi::AVSEEK_FLAG_BACKWARD,
        );
        if status < 0 {
            ffmpeg::ffi::av_seek_frame(
                input.as_mut_ptr(),
                -1,
                timestamp,
                ffmpeg::ffi::AVSEEK_FLAG_BACKWARD,
            );
        }
    }
    Ok(())
}

pub enum Wait {
    Ready,
    Late,
    Interrupted,
}

/// How much decoded audio must be queued before playback starts.
const PREROLL_MS: u64 = 100;

/// Holds the first video frame of a play/seek until the audio side is ready
/// (seek finished and `PREROLL_MS` buffered), so picture and sound start
/// together. The paused picture stays on screen meanwhile. Returns
/// `Interrupted` if the user paused or sought while waiting.
pub fn wait_audio_preroll(
    audio: &Option<AudioPlayer>,
    commands: &Receiver<Command>,
    control: &mut Control,
    shared: &Shared,
    fps: f64,
    frame_count: usize,
) -> Wait {
    let Some(audio) = audio else {
        return Wait::Ready;
    };
    let started = Instant::now();
    loop {
        if audio.is_prerolled(PREROLL_MS) {
            return Wait::Ready;
        }
        if started.elapsed() > Duration::from_millis(500) {
            return Wait::Ready;
        }
        match commands.recv_timeout(Duration::from_millis(2)) {
            Ok(command) => {
                control.apply(command, shared, fps, frame_count);
                // Harmless commands (display box, looping) don't cancel the start.
                if !control.playing || control.hw_needs_sync || control.stop {
                    return Wait::Interrupted;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                control.stop = true;
                return Wait::Interrupted;
            }
        }
    }
}

pub fn wait_for_frame(
    anchor: &mut Option<(Instant, i64)>,
    video_pts_us: i64,
    audio: &Option<AudioPlayer>,
    commands: &Receiver<Command>,
    control: &mut Control,
    shared: &Shared,
    fps: f64,
    frame_count: usize,
) -> Wait {
    // 1. Audio is the master clock. Re-read it while waiting because it advances
    //    as the sound card consumes samples.
    if let Some(audio) = audio {
        let started = Instant::now();
        loop {
            let difference_us = video_pts_us - audio.clock_us();
            if difference_us < -40_000 {
                return Wait::Late;
            }
            if difference_us <= 4_000 {
                return Wait::Ready;
            }
            // The clock can stall (no audio data buffered yet); never wait on it
            // forever.
            if started.elapsed() > Duration::from_millis(250) {
                return Wait::Ready;
            }
            let wait = Duration::from_micros((difference_us - 2_000).clamp(1_000, 20_000) as u64);
            match commands.recv_timeout(wait) {
                Ok(command) => {
                    control.apply(command, shared, fps, frame_count);
                    return Wait::Interrupted;
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    control.stop = true;
                    return Wait::Interrupted;
                }
            }
        }
    }

    // 2. Monotonic fallback (file without audio, or no audio device).
    let now = Instant::now();
    let (start, base) = *anchor.get_or_insert((now, video_pts_us));
    let due = start + Duration::from_micros((video_pts_us - base).max(0) as u64);

    if due <= now {
        let behind = now - due;
        return if behind > Duration::from_millis(40) {
            Wait::Late
        } else {
            Wait::Ready
        };
    }

    let remaining = due.saturating_duration_since(Instant::now());
    if remaining > Duration::from_millis(2) {
        match commands.recv_timeout(remaining - Duration::from_millis(2)) {
            Ok(command) => {
                control.apply(command, shared, fps, frame_count);
                return Wait::Interrupted;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                control.stop = true;
                return Wait::Interrupted;
            }
        }
    }

    while Instant::now() < due {
        std::hint::spin_loop();
    }

    Wait::Ready
}
