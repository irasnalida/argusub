//! GPU compositing for the subtitle overlay.
//!
//! libass produces a cropped, straight-alpha BGRA bitmap. It is uploaded to a
//! texture and drawn over the video processor's output in the same swapchain
//! back buffer, so the subtitle and the video frame are presented together.

use anyhow::{Context as _, Result, bail};
use windows::{
    Win32::{
        Foundation::{FALSE, TRUE},
        Graphics::{
            Direct3D::{
                D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob, ID3DInclude,
            },
            Direct3D11::{
                D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA,
                D3D11_BLEND_ONE, D3D11_BLEND_OP_ADD, D3D11_BLEND_SRC_ALPHA,
                D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_COMPARISON_NEVER,
                D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_RENDER_TARGET_BLEND_DESC,
                D3D11_SAMPLER_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT, D3D11_VIEWPORT, ID3D11BlendState, ID3D11ClassLinkage,
                ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11SamplerState,
                ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
            },
            Dxgi::{
                Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
                IDXGISwapChain1,
            },
        },
    },
    core::PCSTR,
};

/// A cropped overlay bitmap positioned in swapchain pixels.
#[derive(Clone, Debug)]
pub(crate) struct OverlayFrame {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// Straight-alpha BGRA, `w * h * 4` bytes.
    pub bgra: Vec<u8>,
    /// Changes whenever the content or position changes, so the texture upload
    /// can be skipped while playing through a static subtitle.
    pub generation: u64,
}

struct OverlayTexture {
    texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
    size: (u32, u32),
}

pub(crate) struct OverlayPipeline {
    vertex_shader: ID3D11VertexShader,
    pixel_shader: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    blend: ID3D11BlendState,
    texture: Option<OverlayTexture>,
    uploaded: Option<u64>,
}

const SHADER: &str = r#"
struct VSOut {
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID) {
    float2 uv = float2((id << 1) & 2, id & 2);
    VSOut output;
    output.uv = uv;
    output.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return output;
}

Texture2D overlay_texture : register(t0);
SamplerState overlay_sampler : register(s0);

float4 ps_main(VSOut input) : SV_Target {
    return overlay_texture.Sample(overlay_sampler, input.uv);
}
"#;

impl OverlayPipeline {
    pub(crate) fn new(device: &ID3D11Device) -> Result<Self> {
        let vertex_blob = compile_shader("vs_main", "vs_5_0")?;
        let pixel_blob = compile_shader("ps_main", "ps_5_0")?;

        let mut vertex_shader = None;
        let mut pixel_shader = None;
        unsafe {
            device
                .CreateVertexShader(
                    blob_bytes(&vertex_blob),
                    None::<&ID3D11ClassLinkage>,
                    Some(&mut vertex_shader),
                )
                .context("creating the overlay vertex shader")?;
            device
                .CreatePixelShader(
                    blob_bytes(&pixel_blob),
                    None::<&ID3D11ClassLinkage>,
                    Some(&mut pixel_shader),
                )
                .context("creating the overlay pixel shader")?;
        }

        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MipLODBias: 0.0,
            MaxAnisotropy: 1,
            ComparisonFunc: D3D11_COMPARISON_NEVER,
            BorderColor: [0.0; 4],
            MinLOD: 0.0,
            MaxLOD: f32::MAX,
        };
        let mut sampler = None;
        unsafe {
            device
                .CreateSamplerState(&sampler_desc, Some(&mut sampler))
                .context("creating the overlay sampler")?;
        }

        // Straight alpha over the video: src * a + dst * (1 - a).
        let mut targets: [D3D11_RENDER_TARGET_BLEND_DESC; 8] = unsafe { std::mem::zeroed() };
        targets[0] = D3D11_RENDER_TARGET_BLEND_DESC {
            BlendEnable: TRUE,
            SrcBlend: D3D11_BLEND_SRC_ALPHA,
            DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D11_BLEND_OP_ADD,
            SrcBlendAlpha: D3D11_BLEND_ONE,
            DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D11_BLEND_OP_ADD,
            RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
        };
        let blend_desc = D3D11_BLEND_DESC {
            AlphaToCoverageEnable: FALSE,
            IndependentBlendEnable: FALSE,
            RenderTarget: targets,
        };
        let mut blend = None;
        unsafe {
            device
                .CreateBlendState(&blend_desc, Some(&mut blend))
                .context("creating the overlay blend state")?;
        }

        Ok(Self {
            vertex_shader: vertex_shader.context("no overlay vertex shader")?,
            pixel_shader: pixel_shader.context("no overlay pixel shader")?,
            sampler: sampler.context("no overlay sampler")?,
            blend: blend.context("no overlay blend state")?,
            texture: None,
            uploaded: None,
        })
    }

    /// Draws `frame` over the swapchain's current back buffer.
    pub(crate) fn draw(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        swap_chain: &IDXGISwapChain1,
        frame: Option<&OverlayFrame>,
    ) -> Result<()> {
        let Some(frame) = frame else {
            return Ok(());
        };
        if frame.w == 0 || frame.h == 0 {
            return Ok(());
        }

        if frame.generation != self.uploaded.unwrap_or(u64::MAX) {
            self.upload(device, context, frame)?;
            self.uploaded = Some(frame.generation);
        }
        let Some(texture) = &self.texture else {
            return Ok(());
        };

        let back_buffer: ID3D11Texture2D = unsafe { swap_chain.GetBuffer(0) }?;
        let mut target = None;
        unsafe {
            device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut target))
                .context("creating the overlay render target")?;
        }
        let target = target.context("no overlay render target")?;

        let viewport = D3D11_VIEWPORT {
            TopLeftX: frame.x as f32,
            TopLeftY: frame.y as f32,
            Width: frame.w as f32,
            Height: frame.h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        unsafe {
            context.OMSetRenderTargets(Some(&[Some(target)]), None);
            context.RSSetViewports(Some(&[viewport]));
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex_shader, None);
            context.PSSetShader(&self.pixel_shader, None);
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.PSSetShaderResources(0, Some(&[Some(texture.view.clone())]));
            context.OMSetBlendState(&self.blend, None, u32::MAX);
            context.Draw(3, 0);

            // Leave the back buffer free for the next video processor pass.
            context.OMSetRenderTargets(None, None);
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetBlendState(None, None, u32::MAX);
        }
        Ok(())
    }

    fn upload(
        &mut self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        frame: &OverlayFrame,
    ) -> Result<()> {
        if self.texture.as_ref().map(|texture| texture.size) != Some((frame.w, frame.h)) {
            let description = D3D11_TEXTURE2D_DESC {
                Width: frame.w,
                Height: frame.h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            unsafe {
                device
                    .CreateTexture2D(&description, None, Some(&mut texture))
                    .context("creating the overlay texture")?;
            }
            let texture = texture.context("no overlay texture")?;
            let mut view = None;
            unsafe {
                device
                    .CreateShaderResourceView(&texture, None, Some(&mut view))
                    .context("creating the overlay texture view")?;
            }
            self.texture = Some(OverlayTexture {
                view: view.context("no overlay texture view")?,
                texture,
                size: (frame.w, frame.h),
            });
        }

        let Some(texture) = &self.texture else {
            return Ok(());
        };
        unsafe {
            context.UpdateSubresource(
                &texture.texture,
                0,
                None,
                frame.bgra.as_ptr().cast(),
                frame.w * 4,
                0,
            );
        }
        Ok(())
    }
}

fn compile_shader(entry: &str, target: &str) -> Result<ID3DBlob> {
    let entry = std::ffi::CString::new(entry).context("shader entry point")?;
    let target = std::ffi::CString::new(target).context("shader target")?;
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    let result = unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            PCSTR::null(),
            None,
            None::<&ID3DInclude>,
            PCSTR::from_raw(entry.as_ptr().cast()),
            PCSTR::from_raw(target.as_ptr().cast()),
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        if let Some(errors) = errors {
            bail!("overlay shader compilation failed: {}", blob_text(&errors));
        }
        return Err(error).context("compiling the overlay shaders");
    }
    code.context("the overlay shader compiler returned no bytecode")
}

fn blob_bytes(blob: &ID3DBlob) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    }
}

fn blob_text(blob: &ID3DBlob) -> String {
    String::from_utf8_lossy(blob_bytes(blob)).into_owned()
}
