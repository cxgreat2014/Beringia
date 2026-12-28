// SPDX-License-Identifier: GPL-2.0-only
//! Drawing frames with Direct3D 11: one device, a full-window triangle that samples the frame's texture, and per
//! window a flip-model swap chain.
//!
//! HDR & Scaling:
//! - Automatically detects whether the window's current monitor is in Windows HDR mode (`IDXGIOutput6`) and reads
//!   the monitor's Windows SDR content brightness (`DISPLAYCONFIG_SDR_WHITE_LEVEL`).
//! - On HDR monitors, uses a 16-bit floating-point scRGB swap chain (`DXGI_FORMAT_R16G16B16A16_FLOAT` +
//!   `DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709`) and converts gamma-encoded macOS pixels via pure Gamma 2.2 scaled by
//!   `sdr_nits / 80.0`, avoiding DWM's washed-out piecewise-sRGB shadow lift and 8-bit banding.
//! - On SDR monitors, keeps a zero-overhead `DXGI_FORMAT_B8G8R8A8_UNORM` swap chain.
//! - Uses 1:1 direct sampling when source and destination pixel dimensions match, and a crisp 5-tap Catmull-Rom
//!   bicubic filter when scaling.
use std::time::{Duration, Instant};
use windows::core::{s, Interface, PCSTR};
use windows::Win32::Devices::Display::{
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QueryDisplayConfig,
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL,
    DISPLAYCONFIG_SOURCE_DEVICE_NAME, QDC_ONLY_ACTIVE_PATHS,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HMODULE, HWND};
use windows::Win32::Graphics::Direct3D::Fxc::{D3DCompile, D3DCOMPILE_OPTIMIZATION_LEVEL3};
use windows::Win32::Graphics::Direct3D::{
    ID3DBlob, D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
    D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11PixelShader, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
    D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_FLOAT32_MAX, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP,
    D3D11_USAGE_DEFAULT, D3D11_VIEWPORT,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice, IDCompositionDevice, IDCompositionRectangleClip, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice1, IDXGIFactory2, IDXGIFactory5, IDXGIOutput6, IDXGISwapChain1, IDXGISwapChain3,
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_PRESENT_ALLOW_TEARING,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST,
};

const VS: &str = "struct VOut { float4 pos : SV_Position; float2 uv : TEXCOORD0; };
VOut main(uint id : SV_VertexID) {
    float2 uv = float2((id << 1) & 2, id & 2);
    VOut o; o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0); o.uv = uv; return o;
}";

/// Crisp 5-tap Catmull-Rom bicubic sampling when scaled + pure Gamma 2.2 -> linear scRGB output on HDR monitors
/// + subpixel anti-aliased premultiplied-alpha rounded corner masking for detached DirectComposition macOS windows.
const PS: &str = "Texture2D image : register(t0);
SamplerState smp : register(s0);
cbuffer Params : register(b0) {
    float2 tex_size;
    float2 inv_tex;
    float sdr_scale;
    float use_bicubic;
    float corner_radius;
    float _pad0;
    float2 dst_size;
    float2 _pad1;
};
float3 sample_catmull_rom(float2 uv) {
    float2 pos = uv * tex_size;
    float2 center = floor(pos - 0.5) + 0.5;
    float2 f = pos - center;
    float2 f2 = f * f;
    float2 f3 = f2 * f;
    float2 w0 = f2 - 0.5 * (f3 + f);
    float2 w1 = 1.5 * f3 - 2.5 * f2 + 1.0;
    float2 w3 = 0.5 * (f3 - f2);
    float2 w2 = 1.0 - w0 - w1 - w3;
    float2 w12 = w1 + w2;
    float2 tc0 = (center - 1.0) * inv_tex;
    float2 tc3 = (center + 2.0) * inv_tex;
    float2 tc12 = (center + w2 / max(w12, 1e-5)) * inv_tex;
    float3 c = 0.0;
    float wt = 0.0;
    float k;
    k = w12.x * w0.y;  c += image.Sample(smp, float2(tc12.x, tc0.y)).rgb * k;  wt += k;
    k = w0.x  * w12.y; c += image.Sample(smp, float2(tc0.x, tc12.y)).rgb * k;  wt += k;
    k = w12.x * w12.y; c += image.Sample(smp, float2(tc12.x, tc12.y)).rgb * k; wt += k;
    k = w3.x  * w12.y; c += image.Sample(smp, float2(tc3.x, tc12.y)).rgb * k;  wt += k;
    k = w12.x * w3.y;  c += image.Sample(smp, float2(tc12.x, tc3.y)).rgb * k;  wt += k;
    return saturate(c / max(wt, 1e-5));
}
float4 main(float4 pos : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float3 rgb = (use_bicubic > 0.5) ? sample_catmull_rom(uv) : image.Sample(smp, uv).rgb;
    if (sdr_scale > 0.0) {
        rgb = pow(max(rgb, 0.0), 2.2) * sdr_scale;
    }
    float alpha = 1.0;
    if (corner_radius > 0.5) {
        float2 half_sz = dst_size * 0.5;
        float inset = 0.75;
        float r = min(corner_radius, max(0.0, min(half_sz.x, half_sz.y) - inset));
        float2 q = abs(pos.xy - half_sz) - (half_sz - inset - r);
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
        alpha = saturate(0.5 - d);
    }
    return float4(rgb * alpha, alpha);
}";

#[repr(C)]
#[derive(Clone, Copy)]
struct ShaderParams {
    tex_size: [f32; 2],
    inv_tex: [f32; 2],
    sdr_scale: f32,
    use_bicubic: f32,
    corner_radius: f32,
    _pad0: f32,
    dst_size: [f32; 2],
    _pad1: [f32; 2],
}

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

/// Detect whether `hwnd`'s current monitor is in Windows HDR mode and read its SDR white level scale (`sdr_nits / 80.0`).
fn monitor_hdr(adapter: &IDXGIAdapter, hwnd: HWND) -> (bool, f32) {
    // SAFETY: read-only monitor and DXGI output queries
    unsafe {
        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.0.is_null() {
            return (false, 0.0);
        }
        let mut hdr = false;
        let mut i = 0u32;
        while let Ok(output) = adapter.EnumOutputs(i) {
            i += 1;
            if let Ok(desc) = output.GetDesc() {
                if desc.Monitor == hmon {
                    if let Ok(out6) = output.cast::<IDXGIOutput6>() {
                        if let Ok(d1) = out6.GetDesc1() {
                            hdr = d1.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
                        }
                    }
                    break;
                }
            }
        }
        if !hdr {
            return (false, 0.0);
        }
        let scale = sdr_white_level_scale(hmon).unwrap_or(2.5);
        (true, scale)
    }
}

/// Read the monitor's Windows "SDR content brightness" setting as a scRGB multiplier (`1.0` = 80 nits).
fn sdr_white_level_scale(hmon: HMONITOR) -> Option<f32> {
    // SAFETY: standard DisplayConfig query matching HMONITOR's GDI device name
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi.monitorInfo).as_bool() {
            return None;
        }
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) != ERROR_SUCCESS {
            return None;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return None;
        }
        for path in &paths[..path_count as usize] {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: path.sourceInfo.adapterId,
                    id: path.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            if src.viewGdiDeviceName == mi.szDevice {
                let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                    header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                        r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                        size: std::mem::size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>() as u32,
                        adapterId: path.targetInfo.adapterId,
                        id: path.targetInfo.id,
                    },
                    ..Default::default()
                };
                if DisplayConfigGetDeviceInfo(&mut white.header) == 0 && white.SDRWhiteLevel > 0 {
                    // Windows stores SDRWhiteLevel in units of 1/1000 of 80 nits (1000 => 80 nits => 1.0 scRGB).
                    return Some((white.SDRWhiteLevel as f32 / 1000.0).clamp(0.5, 12.5));
                }
            }
        }
        None
    }
}

pub struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    adapter: IDXGIAdapter,
    factory: IDXGIFactory2,
    allow_tearing: bool,
    dcomp: Option<IDCompositionDevice>,
    cbuf: ID3D11Buffer,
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
            let dcomp: Option<IDCompositionDevice> = DCompositionCreateDevice(&dxgi).ok();
            let adapter = dxgi.GetAdapter().map_err(e("GetAdapter"))?;
            let factory: IDXGIFactory2 = adapter.GetParent().map_err(e("IDXGIFactory2"))?;
            let allow_tearing = factory
                .cast::<IDXGIFactory5>()
                .ok()
                .map(|f5| {
                    let mut supported: i32 = 0;
                    let ok = f5
                        .CheckFeatureSupport(
                            DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                            &mut supported as *mut i32 as *mut _,
                            std::mem::size_of::<i32>() as u32,
                        )
                        .is_ok();
                    ok && supported != 0
                })
                .unwrap_or(false);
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
            let cdesc = D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<ShaderParams>() as u32,
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                ..Default::default()
            };
            let mut cbuf = None;
            device
                .CreateBuffer(&cdesc, None, Some(&mut cbuf))
                .map_err(e("constant buffer"))?;
            let (vs, ps, sampler, cbuf) = (vs.unwrap(), ps.unwrap(), sampler.unwrap(), cbuf.unwrap());
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&vs, None);
            context.PSSetShader(&ps, None);
            context.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(cbuf.clone())]));
            Ok(Gpu {
                device,
                context,
                adapter,
                factory,
                allow_tearing,
                dcomp,
                cbuf,
                _vs: vs,
                _ps: ps,
                _sampler: sampler,
            })
        }
    }
    /// Flush queued D3D11 rendering/present commands to the GPU immediately.
    pub fn flush(&self) {
        // SAFETY: immediate context flush on the UI thread
        unsafe { self.context.Flush() };
    }

    /// Commit any pending DirectComposition visual/clip updates atomically to DWM.
    pub fn commit_composition(&self) {
        if let Some(dcomp) = self.dcomp.as_ref() {
            // SAFETY: commit DirectComposition batch on the UI thread
            let _ = unsafe { dcomp.Commit() };
        }
    }
}

/// DirectComposition visual tree for rounded-corner clipping of detached macOS windows.
struct Comp {
    _target: IDCompositionTarget,
    visual: IDCompositionVisual,
    clip: IDCompositionRectangleClip,
    radius_px: f32,
}

/// A window's swap chain and the texture its last frame is in.
pub struct Target {
    hwnd: HWND,
    swap: IDXGISwapChain1,
    comp: Option<Comp>,
    tearing: bool,
    format: DXGI_FORMAT,
    hdr: bool,
    sdr_scale: f32,
    hdr_checked: Instant,
    rtv: Option<ID3D11RenderTargetView>,
    size: (u32, u32),
    tex: Option<(ID3D11Texture2D, ID3D11ShaderResourceView, u32, u32)>,
}

impl Target {
    fn create_swap(
        gpu: &Gpu,
        hwnd: HWND,
        w: u32,
        h: u32,
        want_hdr: bool,
        for_comp: bool,
    ) -> Result<(IDXGISwapChain1, DXGI_FORMAT, bool, bool), String> {
        // DXGI forbids ALLOW_TEARING on CreateSwapChainForComposition. Keep triple-buffering on both paths so neither
        // the desktop window nor DirectComposition piece windows stall the UI thread waiting for DWM to release buffer
        // 0 during Present(0, 0); FLIP_DISCARD always displays the newest presented frame without queueing lag.
        let tearing = !for_comp && gpu.allow_tearing;
        let flags = if tearing {
            DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32
        } else {
            0
        };
        let make = |format: DXGI_FORMAT| -> Result<IDXGISwapChain1, windows::core::Error> {
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w.max(1),
                Height: h.max(1),
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 3,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: if for_comp {
                    DXGI_ALPHA_MODE_PREMULTIPLIED
                } else {
                    Default::default()
                },
                Flags: flags,
                ..Default::default()
            };
            // SAFETY: a swap chain for the window or DirectComposition visual
            unsafe {
                if for_comp {
                    gpu.factory.CreateSwapChainForComposition(&gpu.device, &desc, None)
                } else {
                    let swap = gpu
                        .factory
                        .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)?;
                    let _ = gpu.factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
                    Ok(swap)
                }
            }
        };
        if want_hdr {
            if let Ok(swap) = make(DXGI_FORMAT_R16G16B16A16_FLOAT) {
                // SAFETY: set scRGB color space on swap chain 3
                let ok = unsafe {
                    swap.cast::<IDXGISwapChain3>()
                        .and_then(|s3| s3.SetColorSpace1(DXGI_COLOR_SPACE_RGB_FULL_G10_NONE_P709))
                        .is_ok()
                };
                if ok {
                    return Ok((swap, DXGI_FORMAT_R16G16B16A16_FLOAT, true, tearing));
                }
            }
        }
        let swap = make(DXGI_FORMAT_B8G8R8A8_UNORM).map_err(|e| format!("CreateSwapChain: {e}"))?;
        Ok((swap, DXGI_FORMAT_B8G8R8A8_UNORM, false, tearing))
    }

    pub fn new(gpu: &Gpu, hwnd: HWND, w: u32, h: u32) -> Result<Target, String> {
        let (want_hdr, sdr_scale) = monitor_hdr(&gpu.adapter, hwnd);
        let (swap, format, hdr, tearing) = Self::create_swap(gpu, hwnd, w, h, want_hdr, false)?;
        let mut t = Target {
            hwnd,
            swap,
            comp: None,
            tearing,
            format,
            hdr,
            sdr_scale: if hdr { sdr_scale } else { 0.0 },
            hdr_checked: Instant::now(),
            rtv: None,
            size: (w.max(1), h.max(1)),
            tex: None,
        };
        t.make_rtv(gpu)?;
        Ok(t)
    }

    /// Create a DirectComposition-backed target with hardware anti-aliased rounded corners (`radius_px` in physical
    /// pixels), clipping out macOS wallpaper bleed at the four corners of detached Borderless/Coherence windows.
    /// Gracefully falls back to `Target::new` if DirectComposition is unavailable.
    pub fn new_rounded(gpu: &Gpu, hwnd: HWND, w: u32, h: u32, radius_px: f32) -> Result<Target, String> {
        let Some(dcomp) = gpu.dcomp.as_ref() else {
            return Self::new(gpu, hwnd, w, h);
        };
        let (want_hdr, sdr_scale) = monitor_hdr(&gpu.adapter, hwnd);
        let (swap, format, hdr, tearing) = match Self::create_swap(gpu, hwnd, w, h, want_hdr, true) {
            Ok(v) => v,
            Err(_) => return Self::new(gpu, hwnd, w, h),
        };
        // SAFETY: DirectComposition target/visual/clip bound to hwnd and swap chain
        let comp = unsafe {
            (|| -> windows::core::Result<Comp> {
                let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
                let visual = dcomp.CreateVisual()?;
                let clip = dcomp.CreateRectangleClip()?;
                Self::apply_clip(&clip, w.max(1), h.max(1), radius_px)?;
                visual.SetClip(&clip)?;
                visual.SetContent(&swap)?;
                target.SetRoot(&visual)?;
                dcomp.Commit()?;
                Ok(Comp {
                    _target: target,
                    visual,
                    clip,
                    radius_px,
                })
            })()
            .ok()
        };
        let Some(comp) = comp else {
            return Self::new(gpu, hwnd, w, h);
        };
        let mut t = Target {
            hwnd,
            swap,
            comp: Some(comp),
            tearing,
            format,
            hdr,
            sdr_scale: if hdr { sdr_scale } else { 0.0 },
            hdr_checked: Instant::now(),
            rtv: None,
            size: (w.max(1), h.max(1)),
            tex: None,
        };
        t.make_rtv(gpu)?;
        Ok(t)
    }

    unsafe fn apply_clip(
        clip: &IDCompositionRectangleClip,
        w: u32,
        h: u32,
        radius_px: f32,
    ) -> windows::core::Result<()> {
        let r = radius_px.max(0.0).min((w.min(h) as f32) * 0.5);
        clip.SetLeft2(0.0)?;
        clip.SetTop2(0.0)?;
        clip.SetRight2(w as f32)?;
        clip.SetBottom2(h as f32)?;
        clip.SetTopLeftRadiusX2(r)?;
        clip.SetTopLeftRadiusY2(r)?;
        clip.SetTopRightRadiusX2(r)?;
        clip.SetTopRightRadiusY2(r)?;
        clip.SetBottomLeftRadiusX2(r)?;
        clip.SetBottomLeftRadiusY2(r)?;
        clip.SetBottomRightRadiusX2(r)?;
        clip.SetBottomRightRadiusY2(r)?;
        Ok(())
    }

    /// Update the rounded-corner clip radius (e.g. if the window moved to a monitor with a different DPI).
    pub fn set_corner_radius(&mut self, gpu: &Gpu, radius_px: f32) {
        if let (Some(dcomp), Some(comp)) = (gpu.dcomp.as_ref(), self.comp.as_mut()) {
            if (comp.radius_px - radius_px).abs() >= 0.5 {
                comp.radius_px = radius_px;
                // SAFETY: update clip geometry and commit
                unsafe {
                    if Self::apply_clip(&comp.clip, self.size.0, self.size.1, radius_px).is_ok() {
                        let _ = dcomp.Commit();
                    }
                }
            }
        }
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

    /// Periodically re-check monitor HDR mode and SDR white level so dragging across monitors or toggling Win+Alt+B
    /// updates swap chain format and brightness smoothly.
    fn sync_hdr(&mut self, gpu: &Gpu) {
        if self.hdr_checked.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.hdr_checked = Instant::now();
        let (want_hdr, scale) = monitor_hdr(&gpu.adapter, self.hwnd);
        if want_hdr == self.hdr {
            self.sdr_scale = if self.hdr { scale } else { 0.0 };
            return;
        }
        // Rebuild the swap chain when switching between SDR and HDR monitors/modes.
        self.rtv = None;
        // SAFETY: unbind RTV before dropping old swap chain
        unsafe { gpu.context.OMSetRenderTargets(None, None) };
        let for_comp = self.comp.is_some();
        if let Ok((swap, format, hdr, tearing)) =
            Self::create_swap(gpu, self.hwnd, self.size.0, self.size.1, want_hdr, for_comp)
        {
            self.swap = swap;
            self.tearing = tearing;
            self.format = format;
            self.hdr = hdr;
            self.sdr_scale = if hdr { scale } else { 0.0 };
            if let (Some(dcomp), Some(comp)) = (gpu.dcomp.as_ref(), self.comp.as_ref()) {
                // SAFETY: rebind new composition swap chain to existing visual and commit
                unsafe {
                    let _ = comp.visual.SetContent(&self.swap);
                    let _ = dcomp.Commit();
                }
            }
            let _ = self.make_rtv(gpu);
        } else {
            let _ = self.make_rtv(gpu);
        }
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
        let flags = if self.tearing {
            DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING
        } else {
            DXGI_SWAP_CHAIN_FLAG(0)
        };
        unsafe {
            gpu.context.OMSetRenderTargets(None, None);
            self.swap
                .ResizeBuffers(0, w, h, self.format, flags)
                .map_err(|e| format!("ResizeBuffers: {e}"))?;
        }
        self.size = (w, h);
        if let (Some(dcomp), Some(comp)) = (gpu.dcomp.as_ref(), self.comp.as_ref()) {
            // SAFETY: resize rounded clip rect to match new client dimensions
            unsafe {
                if Self::apply_clip(&comp.clip, w, h, comp.radius_px).is_ok() {
                    let _ = dcomp.Commit();
                }
            }
        }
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
        self.sync_hdr(gpu);
        let Some(rtv) = self.rtv.as_ref() else {
            return false;
        };
        let corner_radius = self.comp.as_ref().map(|c| c.radius_px).unwrap_or(0.0);
        let clear = if self.comp.is_some() {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };
        // SAFETY: drawing into this window's back buffer
        unsafe {
            gpu.context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            gpu.context.ClearRenderTargetView(rtv, &clear);
            if let Some((_, srv, tw, th)) = self.tex.as_ref() {
                let params = ShaderParams {
                    tex_size: [*tw as f32, *th as f32],
                    inv_tex: [1.0 / (*tw).max(1) as f32, 1.0 / (*th).max(1) as f32],
                    sdr_scale: if self.hdr { self.sdr_scale } else { 0.0 },
                    use_bicubic: if dst.2 != *tw || dst.3 != *th { 1.0 } else { 0.0 },
                    corner_radius,
                    _pad0: 0.0,
                    dst_size: [dst.2.max(1) as f32, dst.3.max(1) as f32],
                    _pad1: [0.0, 0.0],
                };
                gpu.context
                    .UpdateSubresource(&gpu.cbuf, 0, None, &params as *const ShaderParams as *const _, 0, 0);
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
            let present_flags = if self.tearing {
                DXGI_PRESENT_ALLOW_TEARING
            } else {
                DXGI_PRESENT(0)
            };
            self.swap.Present(0, present_flags).is_ok()
        }
    }
}
