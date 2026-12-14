// SPDX-License-Identifier: GPL-2.0-only
//! Drawing frames with Direct3D 11: one device, a full-window triangle that samples the frame's texture, and per
//! window a flip-model swap chain. A frame is uploaded straight from the section's slot (it is stable until it is
//! ACKed), drawn into the rectangle the window gives it (the desktop's letterbox, a window surface's whole client
//! area) on black, and presented without waiting for the vertical blank: in a window, DWM composes it at the next
//! one, so nothing tears and the loop never blocks on a window it cannot see.
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Foundation::{HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_SHADER_RESOURCE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_FLOAT32_MAX, D3D11_SAMPLER_DESC,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice1, IDXGIFactory2, IDXGISwapChain1, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_DISCARD,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};

const VS: &str = "struct VOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VOut main(uint id : SV_VertexID) {
    float2 uv = float2((id << 1) & 2, id & 2);
    VOut o; o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0); o.uv = uv; return o;
}";
const PS: &str = "Texture2D image : register(t0); SamplerState smp : register(s0);
float4 main(float4 pos : SV_Position, float2 uv : TEXCOORD0) : SV_Target { return float4(image.Sample(smp, uv).rgb, 1.0); }";

fn compile(src: &str, target: PCSTR) -> Result<ID3DBlob, String> {
    let mut code = None;
    let mut errors = None;
    // SAFETY: the source's bytes; the blobs come back owned
    let r = unsafe {
        D3DCompile(
            src.as_ptr() as *const _,
            src.len(),
            PCSTR::null(),
            None,
            None,
            s!("main"),
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    match (r, code) {
        (Ok(()), Some(c)) => Ok(c),
        (r, _) => {
            let why = errors
                .map(|e: ID3DBlob| {
                    // SAFETY: the compiler's message buffer
                    let b = unsafe { std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize()) };
                    String::from_utf8_lossy(b).into_owned()
                })
                .unwrap_or_default();
            Err(format!("shader: {r:?} {why}"))
        }
    }
}

fn blob(b: &ID3DBlob) -> &[u8] {
    // SAFETY: the blob's buffer, alive with it
    unsafe { std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()) }
}

pub struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    _vs: ID3D11VertexShader,
    _ps: ID3D11PixelShader,
    _sampler: ID3D11SamplerState,
}

impl Gpu {
    pub fn new() -> Result<Gpu, String> {
        let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_10_0];
        let mut found = None;
        for ty in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
            let (mut device, mut context) = (None, None);
            // SAFETY: a device and its immediate context
            let r = unsafe {
                D3D11CreateDevice(
                    None::<&IDXGIAdapter>,
                    ty,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
            };
            if let (Ok(()), Some(d), Some(c)) = (r, device, context) {
                found = Some((d, c));
                break;
            }
        }
        let (device, context) = found.ok_or("D3D11CreateDevice failed (hardware and WARP)")?;
        fn e(what: &'static str) -> impl Fn(windows::core::Error) -> String {
            move |e| format!("{what}: {e}")
        }
        // SAFETY: COM calls on the device just made
        unsafe {
            let dxgi: IDXGIDevice1 = device.cast().map_err(e("IDXGIDevice1"))?;
            let _ = dxgi.SetMaximumFrameLatency(1);
            let adapter = dxgi.GetAdapter().map_err(e("GetAdapter"))?;
            let factory: IDXGIFactory2 = adapter.GetParent().map_err(e("IDXGIFactory2"))?;
            let (vsb, psb) = (compile(VS, s!("vs_4_0"))?, compile(PS, s!("ps_4_0"))?);
            let mut vs = None;
            device
                .CreateVertexShader(blob(&vsb), None, Some(&mut vs))
                .map_err(e("vertex shader"))?;
            let mut ps = None;
            device
                .CreatePixelShader(blob(&psb), None, Some(&mut ps))
                .map_err(e("pixel shader"))?;
            let sd = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: D3D11_FLOAT32_MAX,
                ..Default::default()
            };
            let mut sampler = None;
            device
                .CreateSamplerState(&sd, Some(&mut sampler))
                .map_err(e("sampler"))?;
            let (vs, ps, sampler) = (vs.unwrap(), ps.unwrap(), sampler.unwrap());
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&vs, None);
            context.PSSetShader(&ps, None);
            context.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
            Ok(Gpu {
                device,
                context,
                factory,
                _vs: vs,
                _ps: ps,
                _sampler: sampler,
            })
        }
    }
}

/// A window's swap chain and the texture its last frame is in.
pub struct Target {
    swap: IDXGISwapChain1,
    rtv: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    tex: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, u32, u32)>,
}

impl Target {
    pub fn new(gpu: &Gpu, hwnd: HWND, w: u32, h: u32) -> Result<Target, String> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w.max(1),
            Height: h.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            ..Default::default()
        };
        // SAFETY: a swap chain for the window; Alt+Enter is the guest's (Option+Return), never full-screen
        let swap = unsafe {
            let swap = gpu
                .factory
                .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
                .map_err(|e| format!("CreateSwapChainForHwnd: {e}"))?;
            let _ = gpu.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            swap
        };
        let mut t = Target {
            swap,
            rtv: None,
            size: (w.max(1), h.max(1)),
            tex: None,
        };
        t.make_rtv(gpu)?;
        Ok(t)
    }

    fn make_rtv(&mut self, gpu: &Gpu) -> Result<(), String> {
        // SAFETY: the back buffer and a view of it
        unsafe {
            let back: ID3D11Texture2D = self.swap.GetBuffer(0).map_err(|e| format!("GetBuffer: {e}"))?;
            let mut rtv = None;
            gpu.device
                .CreateRenderTargetView(&back, None, Some(&mut rtv))
                .map_err(|e| format!("CreateRenderTargetView: {e}"))?;
            self.rtv = rtv;
        }
        Ok(())
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The window's client area changed: the buffers follow it.
    pub fn resize(&mut self, gpu: &Gpu, w: u32, h: u32) -> Result<(), String> {
        let (w, h) = (w.max(1), h.max(1));
        if (w, h) == self.size {
            return Ok(());
        }
        self.rtv = None;
        // SAFETY: no view of the buffers is left (unbound below, dropped above)
        unsafe {
            gpu.context.OMSetRenderTargets(None, None);
            self.swap
                .ResizeBuffers(0, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SWAP_CHAIN_FLAG(0))
                .map_err(|e| format!("ResizeBuffers: {e}"))?;
        }
        self.size = (w, h);
        self.make_rtv(gpu)
    }

    /// The frame (`stride` bytes a row of B,G,R,X) into the texture.
    pub fn upload(&mut self, gpu: &Gpu, pixels: &[u8], w: u32, h: u32, stride: u32) -> Result<(), String> {
        if !matches!(&self.tex, Some((_, _, tw, th)) if (*tw, *th) == (w, h)) {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: w,
                Height: h,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            };
            // SAFETY: a texture and its view
            unsafe {
                let mut tex = None;
                gpu.device
                    .CreateTexture2D(&desc, None, Some(&mut tex))
                    .map_err(|e| format!("CreateTexture2D: {e}"))?;
                let tex = tex.unwrap();
                let mut srv = None;
                gpu.device
                    .CreateShaderResourceView(&tex, None, Some(&mut srv))
                    .map_err(|e| format!("CreateShaderResourceView: {e}"))?;
                self.tex = Some((tex, srv.unwrap(), w, h));
            }
        }
        let (tex, ..) = self.tex.as_ref().unwrap();
        // the last row is read only to the frame's width
        if h == 0 || pixels.len() < (h as usize - 1) * stride as usize + w as usize * 4 {
            return Err("a frame shorter than its geometry".into());
        }
        // SAFETY: stride * h bytes of pixels into the texture
        unsafe {
            gpu.context.PSSetShaderResources(0, Some(&[None]));
            gpu.context
                .UpdateSubresource(tex, 0, None, pixels.as_ptr() as *const _, stride, 0);
        }
        Ok(())
    }

    /// The rectangle `r` (x, y, width, height in pixels) of a frame (`stride` bytes a row of B,G,R,X) into the
    /// texture: a piece of display 2's frame for one window (crate::pieces).
    pub fn upload_region(
        &mut self,
        gpu: &Gpu,
        pixels: &[u8],
        stride: u32,
        r: (u32, u32, u32, u32),
    ) -> Result<(), String> {
        let (x, y, w, h) = r;
        let off = y as usize * stride as usize + x as usize * 4;
        let need = (h as usize).saturating_sub(1) * stride as usize + w as usize * 4;
        if w == 0 || h == 0 || x as usize * 4 + w as usize * 4 > stride as usize || pixels.len() < off + need {
            return Err(format!("a region {r:?} outside its frame"));
        }
        self.upload(gpu, &pixels[off..off + need], w, h, stride)
    }

    /// Black, then the texture into `dst` (x, y, width, height of the client area), presented; false when the
    /// window's swap chain failed.
    pub fn draw(&mut self, gpu: &Gpu, dst: (i32, i32, u32, u32)) -> bool {
        let Some(rtv) = self.rtv.as_ref() else {
            return false;
        };
        // SAFETY: drawing into this window's back buffer
        unsafe {
            gpu.context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            gpu.context.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0]);
            if let Some((_, srv, ..)) = self.tex.as_ref() {
                let vp = D3D11_VIEWPORT {
                    TopLeftX: dst.0 as f32,
                    TopLeftY: dst.1 as f32,
                    Width: dst.2 as f32,
                    Height: dst.3 as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                };
                gpu.context.RSSetViewports(Some(&[vp]));
                gpu.context.PSSetShaderResources(0, Some(&[Some(srv.clone())]));
                gpu.context.Draw(3, 0);
            }
            self.swap.Present(0, DXGI_PRESENT(0)).is_ok()
        }
    }
}
