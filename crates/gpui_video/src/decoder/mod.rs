//! The hybrid playback session.
//!
//! One thread owns the demuxers, the decoders and the D3D11 device. Hardware
//! frames go straight from the decoder to the video processor. While paused,
//! seeking or stepping, a software cache decodes and scales frames to BGRA so
//! every frame can be shown instantly (the GPU side only has to upload it).
//!
//! Audio runs on its own thread and its clock paces video playback. GPUI's
//! thread only exchanges [`Command`]s and reads [`Shared`].

mod hw;
mod sw_cache;
pub(crate) mod timing;

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use ffmpeg_next::{
    self as ffmpeg,
    color::{Range, Space},
    format::Pixel,
    frame::Video,
    software::scaling,
};
use parking_lot::Mutex;

#[cfg(feature = "subtitles")]
use crate::subtitle_overlay::SubtitleOverlay;
use crate::{
    audio::AudioPlayer,
    notify::Notifier,
    overlay_gpu::OverlayFrame,
    render::{Colors, Matrix, Renderer},
};

use hw::{HwDecoder, HwStep};
pub use sw_cache::CacheStats;
use sw_cache::{CachedFrame, SwCacheEngine};
use timing::{frame_to_pts_us, pts_us_to_frame};

/// How the source's YCbCr samples are to be read.
///
/// Subtitle resampling converts ASS colours between matrices, so it needs the
/// same colour description the video processor is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorInfo {
    /// The source uses the BT.709 luma coefficients (BT.601 otherwise).
    pub bt709: bool,
    /// Luma and chroma use the full (JPEG) range instead of the studio range.
    pub full_range: bool,
}

/// A decoded frame copied out of a short-lived software decoder, used for OCR
/// snapshots.
#[derive(Clone)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
}

impl CapturedFrame {
    /// The frame as RGBA bytes in row-major order, for consumers that expect
    /// the same layout as GPUI's `render_to_image`.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut rgba = Vec::with_capacity(self.bgra.len());
        for &[b, g, r, a] in self.bgra.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        rgba
    }
}

/// Decodes the frame nearest to `at_ms` without touching the running player.
pub fn capture_frame(path: &Path, at_ms: u64) -> Result<CapturedFrame> {
    let mut engine = SwCacheEngine::new(path, (0, 0))?;
    let target_us = (at_ms as i64).saturating_mul(1_000);
    let frame_index =
        pts_us_to_frame(target_us, engine.fps).min(engine.frame_count.saturating_sub(1));
    let shared = Shared::new((0, 0), None);
    let frame = engine
        .get_or_decode_frame(frame_index, &shared)?
        .context("the video has no decodable frame")?;
    Ok(CapturedFrame {
        width: frame.width,
        height: frame.height,
        bgra: frame.bgra,
    })
}

/// State GPUI's thread and the playback session share.
pub(crate) struct Shared {
    pub(crate) stop: AtomicBool,
    pub(crate) playing: AtomicBool,
    pub(crate) ended: AtomicBool,
    pub(crate) position_us: AtomicI64,
    pub(crate) duration_us: AtomicI64,
    pub(crate) current_frame: AtomicUsize,
    pub(crate) frame_count: AtomicUsize,
    pub(crate) fps_bits: AtomicU64,
    pub(crate) width: AtomicU32,
    pub(crate) height: AtomicU32,
    pub(crate) scaled_width: AtomicU32,
    pub(crate) scaled_height: AtomicU32,
    pub(crate) cache_frames: AtomicUsize,
    pub(crate) cache_bytes: AtomicUsize,
    pub(crate) cache_threads: AtomicUsize,
    pub(crate) hw_active: AtomicBool,
    /// Output gain, as the bits of an `f32` between 0 and 1. Only the audio
    /// callback reads it, so muting never disturbs the playback clock.
    pub(crate) volume_bits: AtomicU32,
    pub(crate) muted: AtomicBool,
    /// Set once the first decoded frame has described its colour layout.
    pub(crate) color_known: AtomicBool,
    pub(crate) color_bt709: AtomicBool,
    pub(crate) color_full_range: AtomicBool,
    /// The display box in device pixels, `width << 32 | height`.
    size: AtomicU64,
    /// The ASS script to draw, shared with the video thread.
    #[cfg(feature = "subtitles")]
    pub(crate) subtitles: Mutex<Option<Arc<String>>>,
    /// Bumped whenever `subtitles` is replaced.
    #[cfg(feature = "subtitles")]
    pub(crate) subtitles_gen: AtomicU64,
    pub(crate) error: Mutex<Option<String>>,
    notifier: Option<Arc<Notifier>>,
}

impl Shared {
    pub(crate) fn new(size: (u32, u32), notifier: Option<Arc<Notifier>>) -> Self {
        Self {
            stop: AtomicBool::new(false),
            playing: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            position_us: AtomicI64::new(0),
            duration_us: AtomicI64::new(-1),
            current_frame: AtomicUsize::new(0),
            frame_count: AtomicUsize::new(0),
            fps_bits: AtomicU64::new(25.0_f64.to_bits()),
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            scaled_width: AtomicU32::new(0),
            scaled_height: AtomicU32::new(0),
            cache_frames: AtomicUsize::new(0),
            cache_bytes: AtomicUsize::new(0),
            cache_threads: AtomicUsize::new(1),
            hw_active: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            muted: AtomicBool::new(false),
            color_known: AtomicBool::new(false),
            color_bt709: AtomicBool::new(true),
            color_full_range: AtomicBool::new(false),
            size: AtomicU64::new(pack(size)),
            #[cfg(feature = "subtitles")]
            subtitles: Mutex::new(None),
            #[cfg(feature = "subtitles")]
            subtitles_gen: AtomicU64::new(0),
            error: Mutex::new(None),
            notifier,
        }
    }

    pub(crate) fn notify(&self) {
        if let Some(notifier) = &self.notifier {
            notifier.notify();
        }
    }

    /// Positions the video surface, in device pixels.
    pub(crate) fn set_size(&self, width: u32, height: u32) {
        self.size.store(pack((width, height)), Ordering::Relaxed);
    }

    pub(crate) fn display_size(&self) -> (u32, u32) {
        unpack(self.size.load(Ordering::Relaxed))
    }

    pub(crate) fn cache_stats(&self) -> CacheStats {
        CacheStats {
            frames: self.cache_frames.load(Ordering::Relaxed),
            bytes: self.cache_bytes.load(Ordering::Relaxed),
            threads: self.cache_threads.load(Ordering::Relaxed),
        }
    }
}

fn pack((width, height): (u32, u32)) -> u64 {
    (u64::from(width) << 32) | u64::from(height)
}

fn unpack(size: u64) -> (u32, u32) {
    ((size >> 32) as u32, size as u32)
}

/// Commands the UI sends to the playback session.
pub(crate) enum Command {
    Play,
    Pause,
    TogglePlay,
    SeekUs(i64),
    SeekFrame(usize),
    StepFrames(isize),
    SetLooping(bool),
    #[cfg(feature = "subtitles")]
    SubtitlesChanged,
    Stop,
}

/// The session's own view of the playback state.
pub(crate) struct Control {
    pub playing: bool,
    pub looping: bool,
    pub stop: bool,
    pub ended: bool,
    pub current_frame: usize,
    pub presented_frame: Option<usize>,
    pub hw_needs_sync: bool,
    pub display_box: (u32, u32),
    pub last_step_time: Instant,
}

impl Control {
    fn apply(&mut self, command: Command, shared: &Shared, fps: f64, frame_count: usize) {
        let max_frame = frame_count.saturating_sub(1);
        let mut changed = false;
        match command {
            Command::Play => {
                if !self.playing {
                    self.playing = true;
                    self.hw_needs_sync = true;
                    self.ended = false;
                    shared.playing.store(true, Ordering::Relaxed);
                    shared.ended.store(false, Ordering::Relaxed);
                    changed = true;
                }
            }
            Command::Pause => {
                if self.playing {
                    self.playing = false;
                    shared.playing.store(false, Ordering::Relaxed);
                    changed = true;
                }
            }
            Command::TogglePlay => {
                self.playing = !self.playing;
                if self.playing {
                    self.hw_needs_sync = true;
                    self.ended = false;
                    shared.ended.store(false, Ordering::Relaxed);
                }
                shared.playing.store(self.playing, Ordering::Relaxed);
                changed = true;
            }
            Command::SeekUs(target_us) => {
                let target_frame = pts_us_to_frame(target_us.max(0), fps).min(max_frame);
                self.seek_to(target_frame, shared, fps);
                changed = true;
            }
            Command::SeekFrame(frame) => {
                self.playing = false;
                shared.playing.store(false, Ordering::Relaxed);
                self.seek_to(frame.min(max_frame), shared, fps);
                changed = true;
            }
            Command::StepFrames(delta) => {
                self.playing = false;
                shared.playing.store(false, Ordering::Relaxed);
                let next = (self.current_frame as isize + delta).max(0) as usize;
                self.seek_to(next.min(max_frame), shared, fps);
                changed = true;
            }
            Command::SetLooping(looping) => {
                self.looping = looping;
            }
            #[cfg(feature = "subtitles")]
            Command::SubtitlesChanged => {
                // A paused frame has to be presented again with the new script.
                if !self.playing {
                    self.presented_frame = None;
                }
            }
            Command::Stop => {
                self.stop = true;
            }
        }
        if changed {
            shared.notify();
        }
    }

    fn seek_to(&mut self, frame: usize, shared: &Shared, fps: f64) {
        self.current_frame = frame;
        self.presented_frame = None;
        self.hw_needs_sync = true;
        self.ended = false;
        self.last_step_time = Instant::now();
        shared.ended.store(false, Ordering::Relaxed);
        shared.current_frame.store(frame, Ordering::Relaxed);
        shared
            .position_us
            .store(frame_to_pts_us(frame, fps), Ordering::Relaxed);
    }
}

/// Runs the playback session on the calling thread until the surface is dropped,
/// then returns the renderer so the next file can reuse its swap chain.
pub(crate) fn run(
    path: PathBuf,
    mut renderer: Renderer,
    shared: Arc<Shared>,
    commands: Receiver<Command>,
    autoplay: bool,
) -> Renderer {
    if let Err(error) = ffmpeg::init() {
        fail(&shared, format!("initializing FFmpeg: {error}"));
        return renderer;
    }
    if let Err(error) = session(path, &mut renderer, &shared, commands, autoplay) {
        fail(&shared, format!("{error:#}"));
    }
    shared.playing.store(false, Ordering::Relaxed);
    shared.notify();
    renderer
}

fn fail(shared: &Shared, message: String) {
    log::error!("video playback failed: {message}");
    *shared.error.lock() = Some(message);
    shared.notify();
}

fn session(
    path: PathBuf,
    renderer: &mut Renderer,
    shared: &Arc<Shared>,
    commands: Receiver<Command>,
    autoplay: bool,
) -> Result<()> {
    let mut hw_decoder = HwDecoder::new(&path, renderer.device())?;
    let mut audio = AudioPlayer::new(&path, hw_decoder.input(), shared)?;

    let (fps, frame_count, duration_us, width, height) = {
        let input = hw_decoder.input();
        let stream = input
            .streams()
            .best(ffmpeg::media::Type::Video)
            .context("the file has no video stream")?;

        let fps = {
            let rate = stream.avg_frame_rate();
            if rate.denominator() > 0 && rate.numerator() > 0 {
                f64::from(rate.numerator()) / f64::from(rate.denominator())
            } else {
                let rate = stream.rate();
                if rate.denominator() > 0 && rate.numerator() > 0 {
                    f64::from(rate.numerator()) / f64::from(rate.denominator())
                } else {
                    25.0
                }
            }
        };

        let duration_us = if input.duration() > 0 {
            input.duration()
        } else {
            let time_base = stream.time_base();
            (i128::from(stream.duration().max(0)) * i128::from(time_base.numerator()) * 1_000_000
                / i128::from(time_base.denominator().max(1))) as i64
        };

        let frame_count = if stream.frames() > 0 {
            stream.frames() as usize
        } else if duration_us > 0 {
            ((duration_us as f64 * fps) / 1_000_000.0).round() as usize
        } else {
            0
        };

        let params = stream.parameters();
        // SAFETY: `params` stays alive for the block and wraps a valid
        // `AVCodecParameters` pointer.
        let (width, height) = unsafe {
            let parameters = params.as_ptr();
            (
                (*parameters).width.max(0) as u32,
                (*parameters).height.max(0) as u32,
            )
        };

        (fps, frame_count, duration_us, width, height)
    };

    shared.fps_bits.store(fps.to_bits(), Ordering::Relaxed);
    shared.frame_count.store(frame_count, Ordering::Relaxed);
    shared.duration_us.store(duration_us, Ordering::Relaxed);
    shared.width.store(width, Ordering::Relaxed);
    shared.height.store(height, Ordering::Relaxed);
    shared
        .hw_active
        .store(hw_decoder.is_hw_active, Ordering::Relaxed);

    let display_box = shared.display_size();
    let mut control = Control {
        playing: autoplay,
        looping: false,
        stop: false,
        ended: false,
        current_frame: 0,
        presented_frame: None,
        hw_needs_sync: true,
        display_box,
        last_step_time: Instant::now() - Duration::from_secs(10),
    };
    shared.playing.store(autoplay, Ordering::Relaxed);

    let mut sw_engine = SwCacheEngine::new(&path, display_box)?;
    shared
        .cache_threads
        .store(sw_engine.threads, Ordering::Relaxed);
    let (scaled_width, scaled_height) = sw_engine.scaled_size();
    shared.scaled_width.store(scaled_width, Ordering::Relaxed);
    shared.scaled_height.store(scaled_height, Ordering::Relaxed);
    sw_engine.update_display_box(display_box, shared);
    shared.notify();

    let mut presenter = FramePresenter::default();
    let mut anchor: Option<(Instant, i64)> = None;
    #[cfg(feature = "subtitles")]
    let mut subtitles = SubtitleOverlay::new();
    // Audio stays muted until the first video frame after a play/seek is ready,
    // so picture and sound start together.
    let mut audio_started = false;

    loop {
        if control.stop || shared.stop.load(Ordering::Relaxed) {
            return Ok(());
        }

        #[cfg(feature = "subtitles")]
        if subtitles.sync(shared) && !control.playing {
            // A new script (or the warmed renderer) must redraw the paused frame.
            control.presented_frame = None;
        }

        // Resize: cached frames are scaled to the new box, so redraw when paused.
        let size = shared.display_size();
        if size != (0, 0) && size != control.display_box {
            control.display_box = size;
            if sw_engine.update_display_box(size, shared) {
                shared.notify();
                if !control.playing {
                    control.presented_frame = None;
                }
            }
        }

        // Align the hardware decoder and audio on play/seek.
        if control.playing && control.hw_needs_sync {
            let target_us = frame_to_pts_us(control.current_frame, fps);
            hw_decoder.seek_to_us(target_us)?;
            if let Some(audio) = &mut audio {
                audio.reset_clock(target_us);
            }
            control.hw_needs_sync = false;
            anchor = None;
            audio_started = false;
        }

        if !control.playing {
            if let Some(audio) = &mut audio {
                audio.set_playing(false);
            }
            anchor = None;

            if control.presented_frame != Some(control.current_frame) {
                if let Some(cached) =
                    sw_engine.get_or_decode_frame(control.current_frame, shared)?
                {
                    if cached.frame_index < control.current_frame && sw_engine.eof {
                        control.current_frame = cached.frame_index;
                        shared
                            .frame_count
                            .store(cached.frame_index + 1, Ordering::Relaxed);
                    }
                    let overlay = {
                        #[cfg(feature = "subtitles")]
                        {
                            subtitles.frame(
                                cached.pts_us,
                                (cached.width, cached.height),
                                control.display_box,
                            )
                        }
                        #[cfg(not(feature = "subtitles"))]
                        {
                            None
                        }
                    };
                    present_cached(renderer, &cached, control.display_box, overlay)?;
                    shared.position_us.store(cached.pts_us, Ordering::Relaxed);
                    shared
                        .current_frame
                        .store(cached.frame_index, Ordering::Relaxed);
                    control.presented_frame = Some(cached.frame_index);
                    shared.notify();
                }
                // Still drain commands so rapid stepping stays responsive.
                while let Ok(command) = commands.try_recv() {
                    control.apply(command, shared, fps, frame_count);
                }
                continue;
            }

            let stepping = control.last_step_time.elapsed() < Duration::from_millis(150);
            if !stepping && sw_engine.prewarm_one_step(control.current_frame, shared)? {
                while let Ok(command) = commands.try_recv() {
                    control.apply(command, shared, fps, frame_count);
                }
                continue;
            }

            let timeout = if stepping {
                Duration::from_millis(20)
            } else {
                Duration::from_millis(100)
            };
            match commands.recv_timeout(timeout) {
                Ok(command) => control.apply(command, shared, fps, frame_count),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            continue;
        }

        // Playing: hardware decode, paced by the audio clock.
        match hw_decoder.next_frame(fps)? {
            HwStep::PacketRead => {}
            HwStep::Frame { frame_idx, pts_us } => {
                shared
                    .hw_active
                    .store(hw_decoder.is_hw_active, Ordering::Relaxed);
                let colors = colors_of(&hw_decoder.frame);
                shared
                    .color_bt709
                    .store(colors.matrix == Matrix::Bt709, Ordering::Relaxed);
                shared
                    .color_full_range
                    .store(colors.full_range, Ordering::Relaxed);
                shared.color_known.store(true, Ordering::Relaxed);

                let wait = if audio.is_some() && !audio_started {
                    timing::wait_audio_preroll(
                        &audio,
                        &commands,
                        &mut control,
                        shared,
                        fps,
                        frame_count,
                    )
                } else {
                    timing::wait_for_frame(
                        &mut anchor,
                        pts_us,
                        &audio,
                        &commands,
                        &mut control,
                        shared,
                        fps,
                        frame_count,
                    )
                };

                match wait {
                    timing::Wait::Ready => {
                        let overlay = {
                            #[cfg(feature = "subtitles")]
                            {
                                subtitles.frame(
                                    pts_us,
                                    (hw_decoder.frame.width(), hw_decoder.frame.height()),
                                    control.display_box,
                                )
                            }
                            #[cfg(not(feature = "subtitles"))]
                            {
                                None
                            }
                        };
                        present_decoded(
                            &mut presenter,
                            renderer,
                            &hw_decoder.frame,
                            control.display_box,
                            overlay,
                        )?;
                        if !audio_started {
                            if let Some(audio) = &audio {
                                audio.set_playing(true);
                            }
                            audio_started = true;
                        }
                        control.current_frame = frame_idx;
                        control.presented_frame = Some(frame_idx);
                        shared.current_frame.store(frame_idx, Ordering::Relaxed);
                        shared.position_us.store(pts_us, Ordering::Relaxed);
                        shared.notify();
                    }
                    timing::Wait::Late => {
                        control.current_frame = frame_idx;
                        shared.current_frame.store(frame_idx, Ordering::Relaxed);
                        shared.position_us.store(pts_us, Ordering::Relaxed);
                        shared.notify();
                    }
                    timing::Wait::Interrupted => {}
                }
            }
            HwStep::Eof => {
                if control.looping {
                    control.current_frame = 0;
                    control.presented_frame = None;
                    control.hw_needs_sync = true;
                } else {
                    control.playing = false;
                    control.ended = true;
                    // Redraw the last frame from the software cache.
                    control.presented_frame = None;
                    if let Some(audio) = &mut audio {
                        audio.set_playing(false);
                    }
                    shared.playing.store(false, Ordering::Relaxed);
                    shared.ended.store(true, Ordering::Relaxed);
                    shared.notify();
                }
            }
        }

        while let Ok(command) = commands.try_recv() {
            control.apply(command, shared, fps, frame_count);
        }
    }
}

fn present_cached(
    renderer: &mut Renderer,
    cached: &CachedFrame,
    display_box: (u32, u32),
    overlay: Option<&OverlayFrame>,
) -> Result<()> {
    renderer.resize(display_box.0, display_box.1)?;
    renderer.present_bgra(&cached.bgra, cached.width, cached.height, overlay)
}

fn present_decoded(
    presenter: &mut FramePresenter,
    renderer: &mut Renderer,
    frame: &Video,
    display_box: (u32, u32),
    overlay: Option<&OverlayFrame>,
) -> Result<()> {
    renderer.resize(display_box.0, display_box.1)?;
    presenter.present(renderer, frame, overlay)
}

/// Presents a frame from the hardware decoder, converting in software first if
/// the decoder had to fall back to a format the GPU cannot take directly.
#[derive(Default)]
struct FramePresenter {
    scaler: Option<(Pixel, u32, u32, scaling::Context)>,
}

impl FramePresenter {
    fn present(
        &mut self,
        renderer: &mut Renderer,
        frame: &Video,
        overlay: Option<&OverlayFrame>,
    ) -> Result<()> {
        let colors = colors_of(frame);
        match frame.format() {
            Pixel::D3D11 => {
                let (texture, slice) = crate::hw::frame_texture(frame)?;
                renderer.present_texture(
                    &texture,
                    slice,
                    (frame.width(), frame.height()),
                    colors,
                    overlay,
                )
            }
            Pixel::NV12 => renderer.present_nv12(frame, colors, overlay),
            _ => {
                let converted = self.convert_to_nv12(frame)?;
                renderer.present_nv12(&converted, colors, overlay)
            }
        }
    }

    fn convert_to_nv12(&mut self, frame: &Video) -> Result<Video> {
        let key = (frame.format(), frame.width(), frame.height());
        if self
            .scaler
            .as_ref()
            .is_none_or(|(format, width, height, _)| (*format, *width, *height) != key)
        {
            let scaler = scaling::Context::get(
                frame.format(),
                frame.width(),
                frame.height(),
                Pixel::NV12,
                frame.width(),
                frame.height(),
                scaling::Flags::FAST_BILINEAR,
            )
            .context("creating the NV12 converter")?;
            self.scaler = Some((key.0, key.1, key.2, scaler));
        }
        let (_, _, _, scaler) = self.scaler.as_mut().context("no NV12 converter")?;
        let mut converted = Video::empty();
        scaler.run(frame, &mut converted)?;
        Ok(converted)
    }
}

pub(super) fn colors_of(frame: &Video) -> Colors {
    let matrix = match frame.color_space() {
        Space::BT709 => Matrix::Bt709,
        Space::BT470BG | Space::SMPTE170M | Space::FCC | Space::SMPTE240M => Matrix::Bt601,
        Space::BT2020NCL | Space::BT2020CL => Matrix::Bt2020,
        // Unspecified: players conventionally assume HD is BT.709.
        _ if frame.height() >= 720 => Matrix::Bt709,
        _ => Matrix::Bt601,
    };
    Colors {
        matrix,
        full_range: frame.color_range() == Range::JPEG,
    }
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    #[test]
    fn converts_bgra_to_rgba() {
        let frame = CapturedFrame {
            width: 2,
            height: 1,
            bgra: Arc::new(vec![
                0, 0, 255, 255, // red (BGR)
                255, 0, 0, 255, // blue
            ]),
        };

        assert_eq!(frame.to_rgba(), vec![255, 0, 0, 255, 0, 0, 255, 255]);
    }
}

#[cfg(all(test, feature = "subtitles"))]
mod tests {
    use super::*;

    fn control(playing: bool) -> Control {
        Control {
            playing,
            looping: false,
            stop: false,
            ended: false,
            current_frame: 5,
            presented_frame: Some(5),
            hw_needs_sync: false,
            display_box: (640, 360),
            last_step_time: Instant::now(),
        }
    }

    #[test]
    fn subtitle_change_invalidates_a_paused_frame() {
        let shared = Shared::new((640, 360), None);

        let mut paused = control(false);
        paused.apply(Command::SubtitlesChanged, &shared, 25.0, 100);
        assert_eq!(paused.presented_frame, None);

        let mut playing = control(true);
        playing.apply(Command::SubtitlesChanged, &shared, 25.0, 100);
        assert_eq!(playing.presented_frame, Some(5));
    }
}
