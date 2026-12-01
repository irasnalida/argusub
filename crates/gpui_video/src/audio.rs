use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ffmpeg::{
    ChannelLayout, Packet, codec, format::Sample, frame::Audio as AudioFrame, media::Type,
    software::resampling,
};
use ffmpeg_next as ffmpeg;
use ringbuf::{
    HeapProd, HeapRb,
    traits::{Consumer as _, Observer as _, Producer as _, Split as _},
};

use crate::decoder::{Shared, timing::seek_input};

/// State shared between the audio callback, the audio worker thread and the video thread.
struct Inner {
    /// Presentation time (µs) of the audio the sound card is playing right now.
    clock_us: AtomicI64,
    playing: AtomicBool,
    flush_requested: AtomicBool,
    stop: AtomicBool,
    /// Bumped on every seek request.
    seek_gen: AtomicU64,
    /// Set by the worker to `seek_gen` once it has seeked and emptied the ring buffer. The
    /// audio callback outputs silence (and leaves the clock alone) until the two match, so
    /// audio from before a seek can never be heard.
    ready_gen: AtomicU64,
    seek_target_us: AtomicI64,
    /// Reference for `anchor_ns`.
    base: Instant,
    /// Clock value at the start of the most recent output callback, and when that callback ran
    /// (ns since `base`). `clock_us()` extrapolates from here, because the callback only runs
    /// every ~10 ms and the raw clock would otherwise move in 10 ms steps.
    anchor_clock_us: AtomicI64,
    anchor_ns: AtomicU64,
    /// Interleaved samples waiting in the ring buffer, as last seen by the worker.
    queued_samples: AtomicUsize,
    /// Playback state shared with the UI. The volume and mute flags live there,
    /// so the output callback can read them without any command plumbing.
    shared: Arc<Shared>,
}

/// Plays the audio track of a file.
///
/// A dedicated worker thread owns its own demuxer and decoder, so audio keeps flowing no matter
/// how long the video thread sleeps or blocks. It stays about a second ahead of playback.
pub struct AudioPlayer {
    _stream: cpal::Stream,
    inner: Arc<Inner>,
    thread: Option<JoinHandle<()>>,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioPlayer {
    pub fn new(
        path: &Path,
        input: &ffmpeg::format::context::Input,
        shared: &Arc<Shared>,
    ) -> Result<Option<Self>> {
        if input.streams().best(Type::Audio).is_none() {
            return Ok(None);
        }

        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            log::warn!("No default audio output device found; running without audio");
            return Ok(None);
        };
        let default_config = match device.default_output_config() {
            Ok(c) => c,
            Err(e) => {
                log::warn!("Failed to query audio output config ({e:#}); running without audio");
                return Ok(None);
            }
        };

        let sample_rate: u32 = default_config.sample_rate();
        let channels = 2u16;
        let config = cpal::StreamConfig {
            channels,
            sample_rate,
            buffer_size: cpal::BufferSize::Default,
        };

        // 2 seconds of capacity; the worker keeps about 1 second queued.
        let capacity = sample_rate as usize * channels as usize * 2;
        let (producer, mut consumer) = HeapRb::<f32>::new(capacity).split();

        let inner = Arc::new(Inner {
            clock_us: AtomicI64::new(0),
            playing: AtomicBool::new(false),
            flush_requested: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            seek_gen: AtomicU64::new(0),
            ready_gen: AtomicU64::new(0),
            seek_target_us: AtomicI64::new(0),
            base: Instant::now(),
            anchor_clock_us: AtomicI64::new(0),
            anchor_ns: AtomicU64::new(0),
            queued_samples: AtomicUsize::new(0),
            shared: Arc::clone(shared),
        });

        // Ramped towards the requested gain so muting and volume changes do not
        // click; roughly 50 ms at the callback cadence.
        let mut gain = 1.0f32;
        let cb = inner.clone();
        let stream = match device.build_output_stream(
            config,
            move |output: &mut [f32], _: &cpal::OutputCallbackInfo| {
                if cb.flush_requested.load(Ordering::Acquire) {
                    while consumer.try_pop().is_some() {}
                    cb.flush_requested.store(false, Ordering::Release);
                }

                let ready =
                    cb.ready_gen.load(Ordering::Acquire) == cb.seek_gen.load(Ordering::Acquire);
                let now_ns = cb.base.elapsed().as_nanos() as u64;
                let clock_before = cb.clock_us.load(Ordering::Relaxed);
                // The estimate in `clock_us()` starts from where the clock was when this callback
                // began; keep it fresh even while silent so playback starts from a clean anchor.
                cb.anchor_clock_us.store(clock_before, Ordering::Relaxed);
                cb.anchor_ns.store(now_ns, Ordering::Release);

                // Track the requested gain even while paused, so resuming never
                // starts at a stale level.
                let target = if cb.shared.muted.load(Ordering::Relaxed) {
                    0.0
                } else {
                    f32::from_bits(cb.shared.volume_bits.load(Ordering::Relaxed))
                };
                if (gain - target).abs() > 0.001 {
                    gain += (target - gain) * 0.2;
                } else {
                    gain = target;
                }

                if !ready || !cb.playing.load(Ordering::Relaxed) {
                    output.fill(0.0);
                    return;
                }

                let read = consumer.pop_slice(output);
                if read < output.len() {
                    output[read..].fill(0.0);
                }
                if gain != 1.0 {
                    for sample in &mut output[..read] {
                        *sample *= gain;
                    }
                }

                // The clock only advances by samples actually played, so an underrun stalls it
                // instead of letting it run ahead of the sound.
                let frames = read / channels as usize;
                let played_us = (frames as i64 * 1_000_000) / sample_rate as i64;
                cb.clock_us.fetch_add(played_us, Ordering::Relaxed);
            },
            |err| log::error!("audio stream error: {err}"),
            None,
        ) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("Failed to build audio output stream ({e:#}); running without audio");
                return Ok(None);
            }
        };

        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let worker_inner = inner.clone();
        let worker_path: PathBuf = path.to_path_buf();
        let thread = std::thread::Builder::new()
            .name("gpui-video-audio".into())
            .spawn(move || {
                worker(
                    worker_path,
                    producer,
                    worker_inner,
                    sample_rate,
                    channels,
                    ready_tx,
                )
            })
            .context("starting the audio thread")?;

        match ready_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(())) => {}
            Ok(Err(message)) => {
                log::warn!("Audio disabled: {message}");
                inner.stop.store(true, Ordering::Relaxed);
                thread.join().ok();
                return Ok(None);
            }
            Err(_) => {
                log::warn!("Audio thread did not start; running without audio");
                inner.stop.store(true, Ordering::Relaxed);
                return Ok(None);
            }
        }

        stream.play().ok();

        Ok(Some(Self {
            _stream: stream,
            inner,
            thread: Some(thread),
            sample_rate,
            channels,
        }))
    }

    /// The audio position in µs. While playing it is extrapolated from the last output callback,
    /// so it advances smoothly instead of in callback-sized steps (never more than 25 ms ahead,
    /// which keeps it honest if the device stalls).
    pub fn clock_us(&self) -> i64 {
        let inner = &self.inner;
        let ready =
            inner.ready_gen.load(Ordering::Acquire) == inner.seek_gen.load(Ordering::Acquire);
        if !ready || !inner.playing.load(Ordering::Relaxed) {
            return inner.clock_us.load(Ordering::Relaxed);
        }
        let anchor_ns = inner.anchor_ns.load(Ordering::Acquire);
        let anchor_clock = inner.anchor_clock_us.load(Ordering::Relaxed);
        let now_ns = inner.base.elapsed().as_nanos() as u64;
        let elapsed_us = (now_ns.saturating_sub(anchor_ns) / 1000).min(25_000) as i64;
        anchor_clock + elapsed_us
    }

    /// True once the audio worker has finished its seek and at least `min_ms` of audio is queued,
    /// i.e. playback can start without the clock stalling.
    pub fn is_prerolled(&self, min_ms: u64) -> bool {
        let inner = &self.inner;
        let ready =
            inner.ready_gen.load(Ordering::Acquire) == inner.seek_gen.load(Ordering::Acquire);
        let needed = self.sample_rate as usize * self.channels as usize * min_ms as usize / 1000;
        ready && inner.queued_samples.load(Ordering::Relaxed) >= needed
    }

    pub fn set_playing(&self, playing: bool) {
        self.inner.playing.store(playing, Ordering::Relaxed);
    }

    /// Restarts audio at `target_pts_us`. Output is silent until the worker has seeked and
    /// emptied the buffer, then it resumes from the first audio at or after the target.
    pub fn reset_clock(&mut self, target_pts_us: i64) {
        let target = target_pts_us.max(0);
        self.inner.seek_target_us.store(target, Ordering::SeqCst);
        self.inner.clock_us.store(target, Ordering::Relaxed);
        // From here on `ready_gen != seek_gen`, which mutes the output immediately.
        self.inner.seek_gen.fetch_add(1, Ordering::SeqCst);
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.inner.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

fn us_from_ts(ts: i64, time_base: ffmpeg::Rational) -> i64 {
    (i128::from(ts) * i128::from(time_base.numerator()) * 1_000_000
        / i128::from(time_base.denominator().max(1))) as i64
}

fn worker(
    path: PathBuf,
    mut producer: HeapProd<f32>,
    inner: Arc<Inner>,
    sample_rate: u32,
    channels: u16,
    ready: mpsc::Sender<Result<(), String>>,
) {
    let setup = (|| -> Result<_> {
        let input = ffmpeg::format::input(&path)
            .with_context(|| format!("opening {} for audio", path.display()))?;
        let (index, time_base, start_us, decoder) = {
            let stream = input
                .streams()
                .best(Type::Audio)
                .context("the file has no audio stream")?;
            let time_base = stream.time_base();
            let st = stream.start_time();
            let start_us = if st != ffmpeg::ffi::AV_NOPTS_VALUE && st > 0 {
                us_from_ts(st, time_base)
            } else {
                0
            };
            let context = codec::context::Context::from_parameters(stream.parameters())
                .context("creating audio codec context")?;
            let decoder = context.decoder().audio().context("opening audio decoder")?;
            (stream.index(), time_base, start_us, decoder)
        };
        Ok((input, index, time_base, start_us, decoder))
    })();

    let (mut input, index, time_base, stream_start_us, mut decoder) = match setup {
        Ok(parts) => {
            ready.send(Ok(())).ok();
            parts
        }
        Err(error) => {
            ready.send(Err(format!("{error:#}"))).ok();
            return;
        }
    };

    let mut packet;
    let mut raw_frame = AudioFrame::empty();
    let mut resampled = AudioFrame::empty();
    let mut resampler: Option<resampling::Context> = None;

    let mut local_gen = 0u64;
    let mut skip_until_us = 0i64;
    let mut needs_anchor = true;
    // Time of the next decoded audio frame. It is derived from packet timestamps and the number
    // of samples decoded, never from the decoder's own frame timestamps, whose time base differs
    // between codecs and containers.
    let mut have_time = false;
    let mut next_frame_us = 0i64;
    // Audio frames to drop from the start of the first kept frame, so playback begins exactly at
    // the seek target instead of up to one audio frame (20-30 ms) earlier.
    let mut trim_frames = 0usize;
    let max_queued = sample_rate as usize * channels as usize; // ~1 second

    while !inner.stop.load(Ordering::Relaxed) {
        // Seek requested by the video thread.
        let generation = inner.seek_gen.load(Ordering::SeqCst);
        if generation != local_gen {
            local_gen = generation;
            let target = inner.seek_target_us.load(Ordering::SeqCst);
            seek_input(&mut input, target + stream_start_us).ok();
            decoder.flush();
            resampler = None; // drop samples still buffered inside the resampler
            skip_until_us = target;
            needs_anchor = true;
            have_time = false;

            // Have the audio callback drop what is still queued, and wait for it to do so.
            inner.flush_requested.store(true, Ordering::Release);
            for _ in 0..100 {
                if !inner.flush_requested.load(Ordering::Acquire)
                    || inner.stop.load(Ordering::Relaxed)
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            inner.clock_us.store(target, Ordering::Relaxed);
            inner.queued_samples.store(0, Ordering::Relaxed);
            // Un-mute: the ring buffer is empty and everything pushed from here is new.
            inner.ready_gen.store(local_gen, Ordering::SeqCst);
            log::debug!("audio seek to {target} us");
            continue;
        }

        // Keep roughly one second queued, no more.
        inner
            .queued_samples
            .store(producer.occupied_len(), Ordering::Relaxed);
        if producer.occupied_len() > max_queued {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }

        // Fresh packet per read; see the note in waveform.rs about `Packet::read` leaking.
        packet = Packet::empty();
        if packet.read(&mut input).is_err() {
            // End of file (or a read error): idle until the next seek.
            std::thread::sleep(Duration::from_millis(10));
            continue;
        }
        if packet.stream() != index {
            continue;
        }

        let packet_us = packet
            .pts()
            .or(packet.dts())
            .filter(|t| *t != ffmpeg::ffi::AV_NOPTS_VALUE)
            .map(|t| (us_from_ts(t, time_base) - stream_start_us).max(0));
        match packet_us {
            Some(p) => {
                // The demuxer lands on a keyframe before the target (up to seconds early).
                // Skip those packets without decoding them, keeping a short lead-in for codecs
                // that need the previous packet.
                if needs_anchor && p + 100_000 < skip_until_us {
                    continue;
                }
                if !have_time || (p - next_frame_us).abs() > 100_000 {
                    next_frame_us = p;
                    have_time = true;
                }
            }
            None => {
                if !have_time {
                    next_frame_us = skip_until_us;
                    have_time = true;
                }
            }
        }

        if decoder.send_packet(&packet).is_err() {
            continue;
        }

        while decoder.receive_frame(&mut raw_frame).is_ok() {
            let rate = i64::from(raw_frame.rate().max(1));
            let duration_us = raw_frame.samples() as i64 * 1_000_000 / rate;
            let frame_start_us = next_frame_us;
            next_frame_us += duration_us;

            if needs_anchor {
                if frame_start_us + duration_us <= skip_until_us {
                    continue; // ends before the target
                }
                // The first frame we keep may start before the target; trim that part off so the
                // clock starts exactly at the target.
                let trim_us = (skip_until_us - frame_start_us).clamp(0, duration_us);
                trim_frames = (trim_us * i64::from(sample_rate) / 1_000_000) as usize;
                let anchor_us = frame_start_us + trim_us;
                inner.clock_us.store(anchor_us, Ordering::Relaxed);
                needs_anchor = false;
                log::debug!("audio anchored at {anchor_us} us");
            }

            match resample_and_push(
                &raw_frame,
                &mut resampler,
                &mut resampled,
                &mut producer,
                sample_rate,
                channels,
                &inner,
                local_gen,
                std::mem::take(&mut trim_frames),
            ) {
                Ok(true) => {}
                Ok(false) => break, // a seek or stop arrived mid-frame
                Err(error) => {
                    log::warn!("audio decode failed: {error:#}");
                    break;
                }
            }
        }
    }
}

/// Returns `Ok(false)` when it gave up because of a seek or shutdown.
#[allow(clippy::too_many_arguments)]
fn resample_and_push(
    raw_frame: &AudioFrame,
    resampler: &mut Option<resampling::Context>,
    resampled: &mut AudioFrame,
    producer: &mut HeapProd<f32>,
    sample_rate: u32,
    channels: u16,
    inner: &Inner,
    generation: u64,
    skip_frames: usize,
) -> Result<bool> {
    if resampler.is_none() {
        let layout = if raw_frame.channel_layout().is_empty() {
            ChannelLayout::default(raw_frame.channels() as i32)
        } else {
            raw_frame.channel_layout()
        };
        *resampler = Some(
            resampling::Context::get(
                raw_frame.format(),
                layout,
                raw_frame.rate(),
                Sample::F32(ffmpeg::format::sample::Type::Packed),
                ChannelLayout::STEREO,
                sample_rate,
            )
            .context("creating audio resampler")?,
        );
    }

    let resampler = resampler.as_mut().unwrap();
    resampler.run(raw_frame, resampled)?;

    let num_samples = resampled.samples() * channels as usize;
    if num_samples == 0 {
        return Ok(true);
    }

    let bytes = resampled.data(0);
    let ptr = bytes.as_ptr().cast::<f32>();
    anyhow::ensure!(
        bytes.len() >= num_samples * std::mem::size_of::<f32>() && ptr.is_aligned(),
        "resampled audio buffer ({} bytes) too small or unaligned for {num_samples} samples",
        bytes.len()
    );
    // SAFETY: `resampler` outputs packed `f32` samples; byte length and
    // alignment for `num_samples` are verified immediately above.
    let mut data: &[f32] = unsafe { std::slice::from_raw_parts(ptr, num_samples) };

    data = &data[(skip_frames * channels as usize).min(data.len())..];

    while !data.is_empty() {
        if inner.stop.load(Ordering::Relaxed) || inner.seek_gen.load(Ordering::SeqCst) != generation
        {
            return Ok(false);
        }
        let pushed = producer.push_slice(data);
        data = &data[pushed..];
        inner
            .queued_samples
            .store(producer.occupied_len(), Ordering::Relaxed);
        if !data.is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    Ok(true)
}
