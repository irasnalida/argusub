//! FFmpeg D3D11VA plumbing: a hardware device context wrapping the D3D11
//! device this crate renders with, and the `get_format` callback that picks it.
//!
//! Sharing one device between the decoder and the video processor is what
//! makes the path zero-copy: decoded frames are textures on the device that
//! converts and presents them.

use std::ffi::c_void;

use anyhow::{Context as _, Result, bail};
use ffmpeg_next::ffi;
use windows::{Win32::Graphics::Direct3D11::ID3D11Device, core::Interface};

/// An `AVHWDeviceContext` of type D3D11VA over our device.
pub(crate) struct HwDevice {
    buffer: *mut ffi::AVBufferRef,
}

// SAFETY: an `AVBufferRef` is reference counted atomically, and the device it
// wraps is a free-threaded D3D11 device.
unsafe impl Send for HwDevice {}

impl HwDevice {
    pub(crate) fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let buffer = ffi::av_hwdevice_ctx_alloc(ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA);
            if buffer.is_null() {
                bail!("av_hwdevice_ctx_alloc(D3D11VA) failed");
            }
            let context = (*buffer).data as *mut ffi::AVHWDeviceContext;
            // `AVD3D11VADeviceContext` (libavutil/hwcontext_d3d11va.h) starts
            // with `ID3D11Device *device`; `av_hwdevice_ctx_init` fills in the
            // device context, video device and video context (and the default
            // locking) from it. FFmpeg releases the reference when the context
            // is freed, so hand it one of its own.
            let slot = (*context).hwctx as *mut *mut c_void;
            *slot = device.clone().into_raw();

            let mut buffer = buffer;
            let status = ffi::av_hwdevice_ctx_init(buffer);
            if status < 0 {
                ffi::av_buffer_unref(&mut buffer);
                bail!("av_hwdevice_ctx_init failed with {status}");
            }
            Ok(Self { buffer })
        }
    }

    /// A new reference for a codec context's `hw_device_ctx`, which owns it.
    pub(crate) fn new_ref(&self) -> Result<*mut ffi::AVBufferRef> {
        let reference = unsafe { ffi::av_buffer_ref(self.buffer) };
        if reference.is_null() {
            bail!("av_buffer_ref failed");
        }
        Ok(reference)
    }
}

impl Drop for HwDevice {
    fn drop(&mut self) {
        unsafe { ffi::av_buffer_unref(&mut self.buffer) };
    }
}

/// Chooses D3D11 when the decoder offers it, otherwise the decoder's first
/// choice. FFmpeg calls this again without the hardware format when the
/// hardware decoder cannot start (a profile or size the GPU lacks), so
/// software decoding follows on its own.
pub(crate) unsafe extern "C" fn get_format(
    _context: *mut ffi::AVCodecContext,
    formats: *const ffi::AVPixelFormat,
) -> ffi::AVPixelFormat {
    unsafe {
        let mut candidate = formats;
        while *candidate != ffi::AVPixelFormat::AV_PIX_FMT_NONE {
            if *candidate == ffi::AVPixelFormat::AV_PIX_FMT_D3D11 {
                return ffi::AVPixelFormat::AV_PIX_FMT_D3D11;
            }
            candidate = candidate.add(1);
        }
        *formats
    }
}

/// The texture and array slice behind a D3D11VA frame.
///
/// For `AV_PIX_FMT_D3D11`, `data[0]` is the `ID3D11Texture2D` (the decoder's
/// texture array) and `data[1]` is the index of the frame in it. The frame owns
/// both; the caller keeps the `AVFrame` alive while the GPU reads them.
pub(crate) fn frame_texture(
    frame: &ffmpeg_next::frame::Video,
) -> Result<(windows::Win32::Graphics::Direct3D11::ID3D11Texture2D, u32)> {
    use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
    unsafe {
        let raw = frame.as_ptr();
        let texture = (*raw).data[0] as *mut c_void;
        let slice = (*raw).data[1] as usize as u32;
        let texture = ID3D11Texture2D::from_raw_borrowed(&texture)
            .context("D3D11VA frame has no texture")?
            .clone();
        Ok((texture, slice))
    }
}
