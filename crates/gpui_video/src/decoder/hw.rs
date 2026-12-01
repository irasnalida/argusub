//! Demuxer + hardware (D3D11VA) video decoder. It also owns the container read
//! loop, so the audio player can inspect the same stream setup.

use std::path::Path;

use anyhow::{Context as _, Result};
use ffmpeg::{Packet, Rational, codec, format::Pixel, frame::Video as VideoFrame, media::Type};
use ffmpeg_next as ffmpeg;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;

use super::timing::{pts_us_to_frame, seek_input};
use crate::hw::{self, HwDevice};

pub enum HwStep {
    /// A packet was consumed but no video frame is ready yet.
    PacketRead,
    /// `HwDecoder::frame` holds a new frame.
    Frame {
        frame_idx: usize,
        pts_us: i64,
    },
    Eof,
}

pub struct HwDecoder {
    input: ffmpeg::format::context::Input,
    decoder: ffmpeg::codec::decoder::Video,
    packet: Packet,
    pub frame: VideoFrame,
    stream_index: usize,
    time_base: Rational,
    stream_start_us: i64,
    skip_until_us: i64,
    draining: bool,
    packets_since_seek: u32,
    pub is_hw_active: bool,
}

impl HwDecoder {
    pub fn new(path: &Path, device: &ID3D11Device) -> Result<Self> {
        let input =
            ffmpeg::format::input(path).with_context(|| format!("opening {}", path.display()))?;

        let (stream_index, time_base, stream_start_us, mut codec_context) = {
            let stream = input
                .streams()
                .best(Type::Video)
                .context("the file has no video stream")?;
            let time_base = stream.time_base();
            let start_time = stream.start_time();
            let start_us = if start_time != ffmpeg::ffi::AV_NOPTS_VALUE && start_time > 0 {
                (i128::from(start_time) * i128::from(time_base.numerator()) * 1_000_000
                    / i128::from(time_base.denominator().max(1))) as i64
            } else {
                0
            };
            let context = codec::context::Context::from_parameters(stream.parameters())
                .context("creating video codec context")?;
            (stream.index(), time_base, start_us, context)
        };

        let mut is_hw_active = false;
        // SAFETY: `codec_context` is an un-opened `AVCodecContext` owned here;
        // `hardware.new_ref()` hands FFmpeg an owned `AVBufferRef` and `hw::get_format`
        // matches FFmpeg's `get_format` signature.
        unsafe {
            let raw = codec_context.as_mut_ptr();
            match HwDevice::new(device) {
                Ok(hardware) => {
                    (*raw).hw_device_ctx = hardware.new_ref()?;
                    (*raw).get_format = Some(hw::get_format);
                    // Frames the decoder's pool keeps beyond its references, for
                    // the one being shown and the ones queued on the GPU.
                    (*raw).extra_hw_frames = 4;
                    is_hw_active = true;
                }
                Err(error) => {
                    log::warn!("D3D11VA unavailable, using software decoding: {error:#}");
                }
            }
        }
        if !is_hw_active {
            // D3D11VA does not support frame threading; software decoding wants
            // all the threads it can get.
            codec_context.set_threading(ffmpeg::codec::threading::Config::kind(
                ffmpeg::codec::threading::Type::Frame,
            ));
        }

        let decoder = codec_context
            .decoder()
            .video()
            .context("opening video decoder")?;

        Ok(Self {
            input,
            decoder,
            packet: Packet::empty(),
            frame: VideoFrame::empty(),
            stream_index,
            time_base,
            stream_start_us,
            skip_until_us: 0,
            draining: false,
            packets_since_seek: 0,
            is_hw_active,
        })
    }

    pub fn input(&self) -> &ffmpeg::format::context::Input {
        &self.input
    }

    /// Seeks (to the previous keyframe) and remembers the target so earlier
    /// frames are dropped.
    pub fn seek_to_us(&mut self, target_us: i64) -> Result<()> {
        seek_input(&mut self.input, target_us + self.stream_start_us)?;
        self.decoder.flush();
        self.draining = false;
        self.skip_until_us = target_us.max(0);
        self.packets_since_seek = 0;
        // Throw away anything the decoder still hands out after the flush.
        while self.decoder.receive_frame(&mut self.frame).is_ok() {}
        Ok(())
    }

    pub fn next_frame(&mut self, fps: f64) -> Result<HwStep> {
        let half_frame_us = (500_000.0 / fps.max(1.0)) as i64;
        loop {
            match self.decoder.receive_frame(&mut self.frame) {
                Ok(()) => {
                    let timestamp = self.frame.timestamp().or_else(|| self.frame.pts());
                    let Some(raw) = timestamp.filter(|t| *t != ffmpeg::ffi::AV_NOPTS_VALUE) else {
                        continue;
                    };
                    let raw_us =
                        (i128::from(raw) * i128::from(self.time_base.numerator()) * 1_000_000
                            / i128::from(self.time_base.denominator().max(1)))
                            as i64;
                    let pts_us = (raw_us - self.stream_start_us).max(0);
                    // Output before any packet was sent after a seek can only be
                    // a leftover from before it. Never show those.
                    if self.packets_since_seek == 0 {
                        continue;
                    }
                    if pts_us + half_frame_us < self.skip_until_us {
                        continue; // decoded only to reach the seek target
                    }
                    self.is_hw_active = self.frame.format() == Pixel::D3D11;
                    return Ok(HwStep::Frame {
                        frame_idx: pts_us_to_frame(pts_us, fps),
                        pts_us,
                    });
                }
                Err(ffmpeg::Error::Eof) => return Ok(HwStep::Eof),
                Err(_) => {
                    if self.draining {
                        return Ok(HwStep::Eof);
                    }
                }
            }

            // Fresh packet per read; `Packet::read` doesn't release the previous buffer.
            self.packet = Packet::empty();
            match self.packet.read(&mut self.input) {
                Ok(()) => {
                    // Audio packets are ignored here; the audio thread demuxes them itself.
                    if self.packet.stream() == self.stream_index {
                        self.packets_since_seek += 1;
                        if let Err(error) = self.decoder.send_packet(&self.packet) {
                            log::warn!("video packet rejected: {error}");
                        }
                    }
                    return Ok(HwStep::PacketRead);
                }
                Err(_) => {
                    // End of file (or unreadable tail): flush the decoder.
                    self.decoder.send_eof().ok();
                    self.draining = true;
                }
            }
        }
    }
}
