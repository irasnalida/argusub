use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, atomic::Ordering},
};

use anyhow::{Context as _, Result};
use ffmpeg::{
    Packet, Rational, codec, ffi, format::Pixel, frame::Video as VideoFrame, media::Type,
    software::scaling,
};
use ffmpeg_next as ffmpeg;

use crate::render::{Colors, Matrix};

use super::{
    Shared,
    timing::{compute_scaled_size, frame_pts_us, frame_to_pts_us, pts_us_to_frame, seek_input},
};

pub const CACHE_BACK_FRAMES: usize = 30;
pub const CACHE_FWD_FRAMES: usize = 20;
pub const MAX_CACHED_FRAMES: usize = 60;

#[derive(Clone)]
pub struct CachedFrame {
    pub frame_index: usize,
    pub pts_us: i64,
    pub width: u32,
    pub height: u32,
    pub bgra: Arc<Vec<u8>>,
}

#[derive(Clone, Copy, Default, Debug)]
pub struct CacheStats {
    pub frames: usize,
    pub bytes: usize,
    pub threads: usize,
}

/// The swscale matrix and input range for the same colour description the
/// video processor gets for hardware frames.
fn sws_colors(colors: Colors) -> (i32, i32) {
    let matrix = match colors.matrix {
        Matrix::Bt601 => ffi::SWS_CS_ITU601,
        Matrix::Bt709 => ffi::SWS_CS_ITU709,
        Matrix::Bt2020 => ffi::SWS_CS_BT2020,
    };
    (matrix, if colors.full_range { 1 } else { 0 })
}

/// Makes `scaler` read YCbCr `colors` exactly like the D3D11 video processor,
/// so paused (cached) and playing (hardware) frames look the same. Without
/// this swscale always assumes BT.601 limited range.
fn apply_frame_colorspace(scaler: &mut scaling::Context, colors: Colors) {
    let (matrix, source_range) = sws_colors(colors);
    // SAFETY: `scaler` is a valid, uniquely owned `SwsContext` and
    // `sws_getCoefficients` returns a static coefficient table pointer.
    unsafe {
        let coefficients = ffi::sws_getCoefficients(matrix);
        let result = ffi::sws_setColorspaceDetails(
            scaler.as_mut_ptr(),
            coefficients,
            source_range,
            coefficients,
            1,       // full-range RGB output
            0,       // brightness
            1 << 16, // contrast 1.0
            1 << 16, // saturation 1.0
        );
        if result < 0 {
            log::warn!("swscale rejected the video's colour space ({colors:?})");
        }
    }
}

pub struct SwCacheEngine {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::codec::decoder::Video,
    packet: Packet,
    raw_frame: VideoFrame,
    stream_index: usize,
    time_base: Rational,
    stream_start_us: i64,
    pub fps: f64,
    pub frame_count: usize,
    pub src_w: u32,
    pub src_h: u32,
    pub threads: usize,

    scaled_w: u32,
    scaled_h: u32,
    scaler: Option<(Pixel, u32, u32, scaling::Context, VideoFrame)>,

    cache: BTreeMap<usize, CachedFrame>,
    cache_bytes: usize,
    last_decoded_frame: Option<usize>,
    pub eof: bool,
    /// Set by `prewarm_one_step` when it seeks: the frame it wants to reach. The seek lands on a
    /// keyframe that can be far before it, so the following calls must keep decoding forward to
    /// the target instead of seeking again (which would land on the same keyframe forever).
    roll_target: Option<usize>,
}

impl SwCacheEngine {
    pub fn new(path: &Path, display_box: (u32, u32)) -> Result<Self> {
        let input =
            ffmpeg::format::input(path).with_context(|| format!("opening {}", path.display()))?;
        let stream = input
            .streams()
            .best(Type::Video)
            .context("the file has no video stream")?;
        let stream_index = stream.index();
        let time_base = stream.time_base();
        let parameters = stream.parameters();

        let avg_fps = stream.avg_frame_rate();
        let r_fps = stream.rate();
        let fps = if avg_fps.denominator() > 0 && avg_fps.numerator() > 0 {
            f64::from(avg_fps.numerator()) / f64::from(avg_fps.denominator())
        } else if r_fps.denominator() > 0 && r_fps.numerator() > 0 {
            f64::from(r_fps.numerator()) / f64::from(r_fps.denominator())
        } else {
            25.0
        };

        let stream_start_us = {
            let st = stream.start_time();
            if st != ffmpeg::ffi::AV_NOPTS_VALUE && st > 0 {
                (i128::from(st) * i128::from(time_base.numerator()) * 1_000_000
                    / i128::from(time_base.denominator().max(1))) as i64
            } else {
                0
            }
        };

        let raw_duration = input.duration();
        let duration_us = if raw_duration > 0 { raw_duration } else { -1 };
        let nb_frames = stream.frames();
        let frame_count = if nb_frames > 0 {
            nb_frames as usize
        } else if duration_us > 0 {
            ((duration_us as f64 / 1_000_000.0) * fps).round().max(1.0) as usize
        } else {
            1
        };

        let mut codec_context = codec::context::Context::from_parameters(parameters)
            .context("creating software codec context")?;
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(4))
            .unwrap_or(4);
        // SAFETY: `codec_context` is an un-opened `AVCodecContext` owned
        // uniquely here before `decoder().video()` consumes it.
        unsafe {
            let raw = codec_context.as_mut_ptr();
            (*raw).thread_count = threads as i32;
            (*raw).thread_type = ffmpeg::ffi::FF_THREAD_SLICE;
        }

        let decoder = codec_context
            .decoder()
            .video()
            .context("opening software video decoder")?;
        let src_w = decoder.width().max(2);
        let src_h = decoder.height().max(2);
        let (scaled_w, scaled_h) = compute_scaled_size(src_w, src_h, display_box.0, display_box.1);

        Ok(Self {
            input,
            decoder,
            packet: Packet::empty(),
            raw_frame: VideoFrame::empty(),
            stream_index,
            time_base,
            stream_start_us,
            fps,
            frame_count,
            src_w,
            src_h,
            threads,
            scaled_w,
            scaled_h,
            scaler: None,
            cache: BTreeMap::new(),
            cache_bytes: 0,
            last_decoded_frame: None,
            eof: false,
            roll_target: None,
        })
    }

    pub fn scaled_size(&self) -> (u32, u32) {
        (self.scaled_w, self.scaled_h)
    }

    pub fn update_display_box(&mut self, display_box: (u32, u32), shared: &Shared) -> bool {
        let (new_w, new_h) =
            compute_scaled_size(self.src_w, self.src_h, display_box.0, display_box.1);
        if (new_w, new_h) != (self.scaled_w, self.scaled_h) {
            self.scaled_w = new_w;
            self.scaled_h = new_h;
            shared.scaled_width.store(new_w, Ordering::Relaxed);
            shared.scaled_height.store(new_h, Ordering::Relaxed);
            self.scaler = None;
            self.cache.clear();
            self.cache_bytes = 0;
            self.roll_target = None;
            self.update_stats(shared);
            return true;
        }
        false
    }

    pub fn get_or_decode_frame(
        &mut self,
        target_frame: usize,
        shared: &Shared,
    ) -> Result<Option<CachedFrame>> {
        if let Some(cached) = self.cache.get(&target_frame).cloned() {
            return Ok(Some(cached));
        }

        let can_roll_forward = match self.last_decoded_frame {
            Some(last) => target_frame > last && (target_frame - last) <= 90 && !self.eof,
            None => target_frame == 0 && !self.eof,
        };

        if !can_roll_forward {
            let is_stepping_back = self.cache.contains_key(&(target_frame + 1));
            let seek_frame = if is_stepping_back {
                target_frame.saturating_sub(25)
            } else {
                target_frame
            };
            self.seek_to_frame(seek_frame)?;
        }

        let mut latest_before_target: Option<CachedFrame> = None;
        while let Some(decoded) = self.decode_next_and_cache(target_frame, shared)? {
            if decoded.frame_index >= target_frame {
                return Ok(Some(decoded));
            }
            latest_before_target = Some(decoded);
        }

        Ok(latest_before_target)
    }

    pub fn prewarm_one_step(&mut self, center_frame: usize, shared: &Shared) -> Result<bool> {
        self.clear_roll_target_if_reached();

        let max_frame = self.frame_count.saturating_sub(1);
        let back_start = center_frame.saturating_sub(CACHE_BACK_FRAMES);
        let fwd_end = (center_frame + CACHE_FWD_FRAMES).min(max_frame);

        if let Some(first_missing_back) =
            (back_start..center_frame).find(|f| !self.cache.contains_key(f))
        {
            let rolling = self.roll_target.is_some_and(|t| first_missing_back <= t);
            let can_continue = match self.last_decoded_frame {
                Some(last) => {
                    last < first_missing_back
                        && ((first_missing_back - last) <= 30 || rolling)
                        && !self.eof
                }
                None => false,
            };
            if !can_continue {
                self.seek_to_frame(first_missing_back)?;
                self.roll_target = Some(first_missing_back);
            }
            if self.decode_prewarm_step(center_frame, shared)? {
                return Ok(true);
            }
        }

        if let Some(first_missing_fwd) =
            (center_frame..=fwd_end).find(|f| !self.cache.contains_key(f))
        {
            if self.eof
                && self
                    .last_decoded_frame
                    .is_some_and(|last| last < first_missing_fwd)
            {
                return Ok(false);
            }
            let rolling = self.roll_target.is_some_and(|t| first_missing_fwd <= t);
            let can_continue = match self.last_decoded_frame {
                Some(last) => {
                    last < first_missing_fwd
                        && ((first_missing_fwd - last) <= 30 || rolling)
                        && !self.eof
                }
                None => first_missing_fwd == 0 && !self.eof,
            };
            if !can_continue {
                self.seek_to_frame(first_missing_fwd)?;
                self.roll_target = Some(first_missing_fwd);
            }
            if self.decode_prewarm_step(center_frame, shared)? {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn decode_prewarm_step(&mut self, center_frame: usize, shared: &Shared) -> Result<bool> {
        let last_before = self.last_decoded_frame;
        let decoded = self.decode_next_and_cache(center_frame, shared)?;
        self.clear_roll_target_if_reached();
        Ok(decoded.is_some() && self.last_decoded_frame != last_before)
    }

    fn clear_roll_target_if_reached(&mut self) {
        if self
            .roll_target
            .is_some_and(|target| self.cache.contains_key(&target))
        {
            self.roll_target = None;
        }
    }

    fn seek_to_frame(&mut self, frame: usize) -> Result<()> {
        let target_us = frame_to_pts_us(frame, self.fps) + self.stream_start_us;
        seek_input(&mut self.input, target_us)?;
        self.decoder.flush();
        self.last_decoded_frame = None;
        self.eof = false;
        self.roll_target = None;
        Ok(())
    }

    fn decode_next_and_cache(
        &mut self,
        center_frame: usize,
        shared: &Shared,
    ) -> Result<Option<CachedFrame>> {
        loop {
            if self.decoder.receive_frame(&mut self.raw_frame).is_ok() {
                let Some(raw_pts_us) = frame_pts_us(&self.raw_frame, self.time_base) else {
                    continue;
                };
                let pts_us = (raw_pts_us - self.stream_start_us).max(0);
                let pts_idx = pts_us_to_frame(pts_us, self.fps);

                let frame_index = match self.last_decoded_frame {
                    Some(prev) if pts_idx >= prev && pts_idx <= prev + 2 => prev + 1,
                    _ => pts_idx,
                };
                self.last_decoded_frame = Some(frame_index);

                let cached = self.scale_to_bgra(frame_index, pts_us)?;
                self.insert_cache(cached.clone(), center_frame, shared);
                return Ok(Some(cached));
            }

            if self.eof {
                return Ok(None);
            }

            // Fresh packet per read: `Packet::read` doesn't release the previous buffer.
            self.packet = Packet::empty();
            match self.packet.read(&mut self.input) {
                Ok(()) => {
                    if self.packet.stream() == self.stream_index {
                        self.decoder
                            .send_packet(&self.packet)
                            .context("sending packet to software decoder")?;
                    }
                }
                Err(ffmpeg::Error::Eof) => {
                    self.decoder.send_eof().ok();
                    self.eof = true;
                }
                Err(_) => {
                    // Skip non-video packets that fail container decoding
                }
            }
        }
    }

    fn scale_to_bgra(&mut self, frame_index: usize, pts_us: i64) -> Result<CachedFrame> {
        let format = self.raw_frame.format();
        let src_w = self.raw_frame.width();
        let src_h = self.raw_frame.height();
        let dst_w = self.scaled_w;
        let dst_h = self.scaled_h;

        let needs_rebuild = self
            .scaler
            .as_ref()
            .is_none_or(|(f, w, h, _, _)| *f != format || *w != src_w || *h != src_h);

        if needs_rebuild {
            let ctx = scaling::Context::get(
                format,
                src_w,
                src_h,
                Pixel::BGRA,
                dst_w,
                dst_h,
                scaling::Flags::BILINEAR,
            )
            .context("creating software scaler")?;
            self.scaler = Some((format, src_w, src_h, ctx, VideoFrame::empty()));
        }

        let colors = super::colors_of(&self.raw_frame);
        let (_, _, _, scaler, output) = self.scaler.as_mut().unwrap();
        apply_frame_colorspace(scaler, colors);
        scaler
            .run(&self.raw_frame, output)
            .context("scaling software frame to BGRA")?;

        let row_bytes = (dst_w as usize) * 4;
        let src_stride = output.stride(0);
        let src_data = output.data(0);
        let mut bgra = Vec::with_capacity(row_bytes * (dst_h as usize));
        for y in 0..(dst_h as usize) {
            let start = y * src_stride;
            bgra.extend_from_slice(&src_data[start..start + row_bytes]);
        }

        Ok(CachedFrame {
            frame_index,
            pts_us,
            width: dst_w,
            height: dst_h,
            bgra: Arc::new(bgra),
        })
    }

    fn insert_cache(&mut self, frame: CachedFrame, center_frame: usize, shared: &Shared) {
        let frame_bytes = frame.bgra.len();
        if let Some(old) = self.cache.insert(frame.frame_index, frame) {
            self.cache_bytes = self.cache_bytes.saturating_sub(old.bgra.len());
        }
        self.cache_bytes += frame_bytes;

        while self.cache.len() > MAX_CACHED_FRAMES {
            let first_key = *self.cache.keys().next().unwrap();
            let last_key = *self.cache.keys().next_back().unwrap();
            let evict_key = if first_key.abs_diff(center_frame) >= last_key.abs_diff(center_frame) {
                first_key
            } else {
                last_key
            };
            if let Some(removed) = self.cache.remove(&evict_key) {
                self.cache_bytes = self.cache_bytes.saturating_sub(removed.bgra.len());
            }
        }

        self.update_stats(shared);
    }

    fn update_stats(&self, shared: &Shared) {
        let frames = self.cache.len();
        let prev_frames = shared.cache_frames.swap(frames, Ordering::Relaxed);
        let prev_bytes = shared.cache_bytes.swap(self.cache_bytes, Ordering::Relaxed);
        if prev_frames != frames || prev_bytes != self.cache_bytes {
            shared.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swscale_follows_the_video_processor_colors() {
        assert_eq!(
            sws_colors(Colors {
                matrix: Matrix::Bt601,
                full_range: false,
            }),
            (ffi::SWS_CS_ITU601, 0)
        );
        assert_eq!(
            sws_colors(Colors {
                matrix: Matrix::Bt709,
                full_range: true,
            }),
            (ffi::SWS_CS_ITU709, 1)
        );
        assert_eq!(
            sws_colors(Colors {
                matrix: Matrix::Bt2020,
                full_range: false,
            }),
            (ffi::SWS_CS_BT2020, 0)
        );
    }
}
