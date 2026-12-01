//! The D3D11 side: a device of our own, the composition swap chain that is the
//! content of GPUI's native surface, and a video processor that converts and
//! scales decoded frames into the swap chain's back buffer, on the GPU.

use std::mem::ManuallyDrop;

use anyhow::{Context as _, Result, bail};
use ffmpeg_next as ffmpeg;
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0, D3D11_VIDEO_PROCESSOR_STREAM,
                D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPIV_DIMENSION_TEXTURE2D,
                D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice, ID3D11Device,
                ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext1,
                ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_IGNORE, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                    DXGI_COLOR_SPACE_TYPE, DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
                    DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
                    DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                    DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020, DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_FORMAT_NV12, DXGI_FORMAT_UNKNOWN, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
                },
                DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
                DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice,
                IDXGIFactory2, IDXGISwapChain1,
            },
        },
    },
    core::{BOOL, Interface},
};

use crate::overlay_gpu::{OverlayFrame, OverlayPipeline};

/// The YCbCr matrix of a source frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Matrix {
    Bt601,
    Bt709,
    Bt2020,
}

/// How a source frame's YCbCr values are to be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Colors {
    pub matrix: Matrix,
    pub full_range: bool,
}

impl Colors {
    fn color_space(self) -> DXGI_COLOR_SPACE_TYPE {
        match (self.matrix, self.full_range) {
            (Matrix::Bt601, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
            (Matrix::Bt601, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
            (Matrix::Bt709, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            (Matrix::Bt709, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
            // SDR only: HDR transfer functions (PQ, HLG) are not handled.
            (Matrix::Bt2020, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P2020,
            (Matrix::Bt2020, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P2020,
        }
    }
}

struct Processor {
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    source: (u32, u32),
    target: (u32, u32),
}

/// NV12 textures for software-decoded frames: a staging texture the CPU fills
/// and a default one the video processor reads.
struct Upload {
    staging: ID3D11Texture2D,
    texture: ID3D11Texture2D,
    size: (u32, u32),
}

/// The same pair for BGRA frames from the paused/seeking software cache.
struct BgraUpload {
    staging: ID3D11Texture2D,
    texture: ID3D11Texture2D,
    size: (u32, u32),
}

pub(crate) struct Renderer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    swap_chain: IDXGISwapChain1,
    size: (u32, u32),
    processor: Option<Processor>,
    upload: Option<Upload>,
    bgra_upload: Option<BgraUpload>,
    overlay: Option<OverlayPipeline>,
}

// SAFETY: D3D11 devices are free-threaded (and multithread protection is on).
// The immediate context, the video processor and the upload textures are only
// used by the thread that owns the renderer after `VideoSurface::open` hands it
// over; GPUI's thread keeps a clone of the swap chain for `SetContent` only.
unsafe impl Send for Renderer {}

impl Renderer {
    /// Creates the device and a composition swap chain of `width` x `height`.
    pub(crate) fn new(width: u32, height: u32) -> Result<Self> {
        // SAFETY: Creates a D3D11 hardware device, enables multithread
        // protection, queries the DXGI factory, and builds a DirectComposition
        // swap chain using valid stack out-pointers and initialized descriptors.
        unsafe {
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .context("creating the D3D11 device")?;
            let device: ID3D11Device = device.context("no D3D11 device")?;
            let context: ID3D11DeviceContext = context.context("no D3D11 device context")?;

            // FFmpeg's decoder and our video processor both use the immediate
            // context.
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);

            let video_device = device.cast::<ID3D11VideoDevice>()?;
            let video_context = context.cast::<ID3D11VideoContext1>()?;

            let dxgi_device = device.cast::<IDXGIDevice>()?;
            let factory: IDXGIFactory2 = dxgi_device.GetAdapter()?.GetParent()?;
            let description = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: BOOL(0),
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: 0,
            };
            let swap_chain = factory
                .CreateSwapChainForComposition(&device, &description, None)
                .context("creating the composition swap chain")?;

            // Missing shader support only disables subtitles, not the video.
            let overlay = match OverlayPipeline::new(&device) {
                Ok(pipeline) => Some(pipeline),
                Err(error) => {
                    log::error!("subtitle overlay disabled: {error:#}");
                    None
                }
            };

            Ok(Self {
                device,
                context,
                video_device,
                video_context,
                swap_chain,
                size: (width, height),
                processor: None,
                upload: None,
                bgra_upload: None,
                overlay,
            })
        }
    }

    /// The swap chain to set as the content of the composition visual.
    pub(crate) fn swap_chain(&self) -> &IDXGISwapChain1 {
        &self.swap_chain
    }

    pub(crate) fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Resizes the swap chain's buffers, in device pixels.
    pub(crate) fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == self.size {
            return Ok(());
        }
        // The views onto the back buffer live only for one blit, so nothing
        // references the buffers; the processor is sized to the target.
        self.processor = None;
        // SAFETY: All outstanding views onto the swap chain back buffer have
        // been dropped, and `ClearState`/`Flush` detach any bound references on
        // the owning render thread before `ResizeBuffers`.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            self.swap_chain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.size = (width, height);
        Ok(())
    }

    /// Converts and presents a D3D11VA frame: `slice` of the decoder's texture
    /// array. Nothing is copied: the video processor reads the decoder's
    /// texture and writes the swap chain's back buffer.
    pub(crate) fn present_texture(
        &mut self,
        texture: &ID3D11Texture2D,
        slice: u32,
        source: (u32, u32),
        colors: Colors,
        overlay: Option<&OverlayFrame>,
    ) -> Result<()> {
        self.blit(texture, slice, source, Some(colors))?;
        self.present(overlay)
    }

    /// Uploads a software-decoded NV12 frame and presents it.
    pub(crate) fn present_nv12(
        &mut self,
        frame: &ffmpeg::frame::Video,
        colors: Colors,
        overlay: Option<&OverlayFrame>,
    ) -> Result<()> {
        let source = (frame.width(), frame.height());
        self.upload_nv12(frame, source)?;
        let texture = self
            .upload
            .as_ref()
            .context("no upload texture")?
            .texture
            .clone();
        self.blit(&texture, 0, source, Some(colors))?;
        self.present(overlay)
    }

    /// Uploads a BGRA frame (from the software cache) and presents it.
    pub(crate) fn present_bgra(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
        overlay: Option<&OverlayFrame>,
    ) -> Result<()> {
        self.upload_bgra(bgra, width, height)?;
        let texture = self
            .bgra_upload
            .as_ref()
            .context("no BGRA upload texture")?
            .texture
            .clone();
        self.blit(&texture, 0, (width, height), None)?;
        self.present(overlay)
    }

    fn present(&mut self, overlay: Option<&OverlayFrame>) -> Result<()> {
        if let (Some(pipeline), Some(frame)) = (self.overlay.as_mut(), overlay) {
            // Subtitles are an enhancement: never fail the video because the
            // overlay pass did.
            if let Err(error) =
                pipeline.draw(&self.device, &self.context, &self.swap_chain, Some(frame))
            {
                log::error!("subtitle overlay draw failed: {error:#}");
            }
        }
        // Waits for the next vertical blank, which paces the player thread.
        // GPUI's thread never presents.
        // SAFETY: `swap_chain` is valid and only presented from this owning thread.
        unsafe { self.swap_chain.Present(1, DXGI_PRESENT(0)) }
            .ok()
            .context("presenting the video swap chain (device removal is not handled yet)")
    }

    fn ensure_processor(&mut self, source: (u32, u32)) -> Result<()> {
        let target = self.size;
        if let Some(processor) = &self.processor
            && processor.source == source
            && processor.target == target
        {
            return Ok(());
        }
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let description = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: source.0,
            InputHeight: source.1,
            OutputFrameRate: rate,
            OutputWidth: target.0,
            OutputHeight: target.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: `video_device` and `video_context` belong to `self.device`,
        // `description` is initialized, and all calls happen on `&mut self`.
        unsafe {
            let enumerator = self
                .video_device
                .CreateVideoProcessorEnumerator(&description)
                .context("creating the video processor enumerator")?;
            let processor = self
                .video_device
                .CreateVideoProcessor(&enumerator, 0)
                .context("creating the video processor")?;
            // Plain scaling and conversion: no denoising, deinterlacing, ...
            self.video_context
                .VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            self.processor = Some(Processor {
                enumerator,
                processor,
                source,
                target,
            });
        }
        Ok(())
    }

    fn blit(
        &mut self,
        texture: &ID3D11Texture2D,
        slice: u32,
        source: (u32, u32),
        colors: Option<Colors>,
    ) -> Result<()> {
        self.ensure_processor(source)?;
        let processor = self.processor.as_ref().context("no video processor")?;
        let target = self.size;
        // SAFETY: `texture` and `swap_chain` live on `self.device`. `stream` is
        // zeroed (valid for `D3D11_VIDEO_PROCESSOR_STREAM`), `pInputSurface`
        // keeps `input_view` alive for `VideoProcessorBlt` and is reclaimed via
        // `ManuallyDrop::into_inner` immediately after so it is never leaked or
        // double-dropped.
        unsafe {
            let input_description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: slice,
                    },
                },
            };
            let mut input_view = None;
            self.video_device
                .CreateVideoProcessorInputView(
                    texture,
                    &processor.enumerator,
                    &input_description,
                    Some(&mut input_view),
                )
                .context("creating the video processor input view")?;

            let back_buffer: ID3D11Texture2D = self.swap_chain.GetBuffer(0)?;
            let output_description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            };
            let mut output_view = None;
            self.video_device
                .CreateVideoProcessorOutputView(
                    &back_buffer,
                    &processor.enumerator,
                    &output_description,
                    Some(&mut output_view),
                )
                .context("creating the video processor output view")?;
            let output_view = output_view.context("no output view")?;

            // Frames are allocated in aligned sizes (1088 rows for 1080p), so
            // read only the visible part, and fit it into the target with
            // black bars.
            let source_rect = RECT {
                left: 0,
                top: 0,
                right: source.0 as i32,
                bottom: source.1 as i32,
            };
            let destination = fit(source, target);
            let full = RECT {
                left: 0,
                top: 0,
                right: target.0 as i32,
                bottom: target.1 as i32,
            };
            let context = &self.video_context;
            context.VideoProcessorSetStreamSourceRect(
                &processor.processor,
                0,
                true,
                Some(&source_rect),
            );
            context.VideoProcessorSetStreamDestRect(
                &processor.processor,
                0,
                true,
                Some(&destination),
            );
            context.VideoProcessorSetOutputTargetRect(&processor.processor, true, Some(&full));
            context.VideoProcessorSetStreamColorSpace1(
                &processor.processor,
                0,
                colors.map_or(DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, Colors::color_space),
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor.processor,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );

            let mut stream: D3D11_VIDEO_PROCESSOR_STREAM = std::mem::zeroed();
            stream.Enable = BOOL(1);
            stream.pInputSurface = ManuallyDrop::new(input_view);
            let blitted = context.VideoProcessorBlt(
                &processor.processor,
                &output_view,
                0,
                std::slice::from_ref(&stream),
            );
            drop(ManuallyDrop::into_inner(stream.pInputSurface));
            blitted.context("converting the frame with the video processor")?;
        }
        Ok(())
    }

    fn upload_nv12(&mut self, frame: &ffmpeg::frame::Video, source: (u32, u32)) -> Result<()> {
        if frame.format() != ffmpeg::format::Pixel::NV12 {
            bail!("software frames must be NV12, got {:?}", frame.format());
        }
        // NV12 needs even dimensions.
        let size = ((source.0 + 1) & !1, (source.1 + 1) & !1);
        if self
            .upload
            .as_ref()
            .is_none_or(|upload| upload.size != size)
        {
            self.upload = Some(self.create_upload(size)?);
        }
        let upload = self.upload.as_ref().context("no upload texture")?;
        // SAFETY: `upload.staging` is a CPU-writable NV12 texture of `size`
        // (even dimensions). `Map` initializes `mapped.pData` for at least
        // `pitch * (size.1 + size.1 / 2)` bytes (verified non-null below) and we
        // `Unmap` before copying to `upload.texture`.
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&upload.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
                .context("mapping the NV12 staging texture")?;
            if mapped.pData.is_null() {
                self.context.Unmap(&upload.staging, 0);
                bail!("mapped NV12 staging texture returned null pointer");
            }
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData as *mut u8;
            // Luma rows, then chroma (interleaved CbCr, half the rows) right
            // after the luma plane's `pitch * height` bytes.
            copy_plane(
                frame.data(0),
                frame.stride(0),
                base,
                pitch,
                source.0 as usize,
                source.1 as usize,
            );
            copy_plane(
                frame.data(1),
                frame.stride(1),
                base.add(pitch * size.1 as usize),
                pitch,
                (source.0 as usize).div_ceil(2) * 2,
                (source.1 as usize).div_ceil(2),
            );
            self.context.Unmap(&upload.staging, 0);
            self.context.CopyResource(&upload.texture, &upload.staging);
        }
        Ok(())
    }

    fn create_upload(&self, size: (u32, u32)) -> Result<Upload> {
        let mut description = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_NV12,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // Video processor input views reject resources whose only bind flag
            // is SHADER_RESOURCE; no bind flags are allowed and the video
            // processor reads the texture directly.
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: `self.device` is valid, `description` has even NV12
        // dimensions, and the out-pointers live on the stack.
        unsafe {
            let mut texture = None;
            self.device
                .CreateTexture2D(&description, None, Some(&mut texture))
                .context("creating the NV12 texture")?;
            description.Usage = D3D11_USAGE_STAGING;
            description.BindFlags = 0;
            description.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE.0 as u32;
            let mut staging = None;
            self.device
                .CreateTexture2D(&description, None, Some(&mut staging))
                .context("creating the NV12 staging texture")?;
            Ok(Upload {
                staging: staging.context("no staging texture")?,
                texture: texture.context("no NV12 texture")?,
                size,
            })
        }
    }

    fn upload_bgra(&mut self, bgra: &[u8], width: u32, height: u32) -> Result<()> {
        let size = (width.max(1), height.max(1));
        let row_bytes = width as usize * 4;
        if bgra.len() < row_bytes * height as usize {
            bail!(
                "BGRA frame is {} bytes, expected {}",
                bgra.len(),
                row_bytes * height as usize
            );
        }
        if self
            .bgra_upload
            .as_ref()
            .is_none_or(|upload| upload.size != size)
        {
            self.bgra_upload = Some(self.create_bgra_upload(size)?);
        }
        let upload = self
            .bgra_upload
            .as_ref()
            .context("no BGRA upload texture")?;
        // SAFETY: `upload.staging` is a CPU-writable BGRA texture of `size`.
        // `Map` initializes `mapped.pData` for `pitch * size.1` bytes (checked
        // non-null below) and we `Unmap` before copying to `upload.texture`.
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&upload.staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))
                .context("mapping the BGRA staging texture")?;
            if mapped.pData.is_null() {
                self.context.Unmap(&upload.staging, 0);
                bail!("mapped BGRA staging texture returned null pointer");
            }
            let pitch = mapped.RowPitch as usize;
            copy_plane(
                bgra,
                row_bytes,
                mapped.pData as *mut u8,
                pitch,
                row_bytes,
                height as usize,
            );
            self.context.Unmap(&upload.staging, 0);
            self.context.CopyResource(&upload.texture, &upload.staging);
        }
        Ok(())
    }

    fn create_bgra_upload(&self, size: (u32, u32)) -> Result<BgraUpload> {
        let mut description = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            // Same as the NV12 upload: an input view needs a video-processor
            // compatible bind flag combination, or none at all.
            BindFlags: 0,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: `self.device` is valid, `description` has non-zero BGRA
        // dimensions, and the out-pointers live on the stack.
        unsafe {
            let mut texture = None;
            self.device
                .CreateTexture2D(&description, None, Some(&mut texture))
                .context("creating the BGRA texture")?;
            description.Usage = D3D11_USAGE_STAGING;
            description.BindFlags = 0;
            description.CPUAccessFlags = D3D11_CPU_ACCESS_WRITE.0 as u32;
            let mut staging = None;
            self.device
                .CreateTexture2D(&description, None, Some(&mut staging))
                .context("creating the BGRA staging texture")?;
            Ok(BgraUpload {
                staging: staging.context("no BGRA staging texture")?,
                texture: texture.context("no BGRA texture")?,
                size,
            })
        }
    }
}

/// Copies `rows` rows of `row_bytes` bytes from a plane with `stride` to a
/// mapped texture with `pitch`.
unsafe fn copy_plane(
    plane: &[u8],
    stride: usize,
    destination: *mut u8,
    pitch: usize,
    row_bytes: usize,
    rows: usize,
) {
    let row_bytes = row_bytes.min(stride).min(pitch);
    for row in 0..rows {
        let start = row * stride;
        let Some(source) = plane.get(start..start + row_bytes) else {
            return;
        };
        // SAFETY: Caller guarantees `destination` is valid for `rows * pitch`
        // writable bytes and does not alias `plane`; `row_bytes <= pitch` and
        // `source` has length `row_bytes`.
        unsafe {
            std::ptr::copy_nonoverlapping(source.as_ptr(), destination.add(row * pitch), row_bytes);
        }
    }
}

/// The largest rectangle of `source`'s aspect ratio that fits in `target`,
/// centered.
pub(crate) fn fit(source: (u32, u32), target: (u32, u32)) -> RECT {
    let (source_width, source_height) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (target_width, target_height) = (u64::from(target.0), u64::from(target.1));
    let (width, height) = if target_width * source_height <= target_height * source_width {
        (
            target_width,
            (target_width * source_height / source_width).max(1),
        )
    } else {
        (
            (target_height * source_width / source_height).max(1),
            target_height,
        )
    };
    let left = (target_width.saturating_sub(width) / 2) as i32;
    let top = (target_height.saturating_sub(height) / 2) as i32;
    RECT {
        left,
        top,
        right: left + width as i32,
        bottom: top + height as i32,
    }
}
