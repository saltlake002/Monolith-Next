//! D3D11 glass. Immediate context, textures and shader dispatch stay on the optics thread.
//! Only the presentation chain is shared with Windows Composition.
use super::{blur_radii, build_lens_taps, FullFrame, Recipe, Tone};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::{Arc, OnceLock},
};
use windows::core::*;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::{
    Direct3D::{Fxc::*, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0},
    Direct3D11::*,
    Dxgi::{Common::*, *},
};

fn compile(entry: PCSTR, ripple: bool) -> Result<Vec<u8>> {
    let source: &[u8] = if ripple { include_bytes!("ripple.hlsl") } else { include_bytes!("glass.hlsl") };
    let (mut code, mut diagnostic) = (None, None);
    // Entry names are static NUL-terminated strings. No includes or runtime input.
    unsafe {
        let result = D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            if ripple { s!("ripple.hlsl") } else { s!("glass.hlsl") },
            None,
            None,
            entry,
            s!("cs_5_0"),
            D3DCOMPILE_IEEE_STRICTNESS | D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut diagnostic),
        );
        if let Some(log) = diagnostic {
            eprintln!("{}", String::from_utf8_lossy(std::slice::from_raw_parts(log.GetBufferPointer().cast(), log.GetBufferSize())));
        }
        result?;
        let blob = code.ok_or_else(Error::empty)?;
        Ok(std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()).to_vec())
    }
}

static BLUR: OnceLock<Vec<u8>> = OnceLock::new();
static LENS: OnceLock<Vec<u8>> = OnceLock::new();
static RIPPLE: OnceLock<Vec<u8>> = OnceLock::new();

fn bytecode(cache: &'static OnceLock<Vec<u8>>, entry: PCSTR) -> Result<&'static [u8]> {
    if cache.get().is_none() {
        let _ = cache.set(compile(entry, std::ptr::eq(cache, &RIPPLE))?);
    }
    Ok(cache.get().unwrap())
}

struct Device {
    dev: ID3D11Device,
    ctx: ID3D11DeviceContext,
    blur: ID3D11ComputeShader,
    lens: ID3D11ComputeShader,
    params: ID3D11Buffer,
}

impl Drop for Device {
    fn drop(&mut self) {
        // Last owner on this worker. Release deferred bindings before returning
        // driver allocations to the OS, especially on game and lock transitions.
        unsafe {
            self.ctx.ClearState();
            self.ctx.Flush();
            if let Ok(dxgi) = self.dev.cast::<IDXGIDevice3>() {
                dxgi.Trim();
            }
        }
    }
}

impl Device {
    fn get() -> Result<Rc<Self>> {
        thread_local! { static CURRENT: RefCell<Weak<Device>> = const { RefCell::new(Weak::new()) }; }
        CURRENT.with_borrow_mut(|cache| {
            if let Some(device) = cache.upgrade() {
                return Ok(device);
            }
            let device = Rc::new(Self::new()?);
            *cache = Rc::downgrade(&device);
            Ok(device)
        })
    }

    fn new() -> Result<Self> {
        let mut dev = None;
        unsafe {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut dev), None, None)?;
            let dev = dev.ok_or_else(Error::empty)?;
            let ctx = dev.GetImmediateContext()?;
            let shader = |cache: &'static OnceLock<Vec<u8>>, entry| -> Result<ID3D11ComputeShader> {
                let mut result = None;
                dev.CreateComputeShader(bytecode(cache, entry)?, None, Some(&mut result))?;
                result.ok_or_else(Error::empty)
            };
            let blur = shader(&BLUR, s!("blur"))?;
            let lens = shader(&LENS, s!("lens"))?;
            let mut params = None;
            dev.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: 48, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut params))?;
            Ok(Self { dev, ctx, blur, lens, params: params.ok_or_else(Error::empty)? })
        }
    }

    fn chain(&self, w: u32, h: u32) -> Result<IDXGISwapChain1> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: w,
            Height: h,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        unsafe {
            let adapter = self.dev.cast::<IDXGIDevice>()?.GetAdapter()?;
            adapter.GetParent::<IDXGIFactory2>()?.CreateSwapChainForComposition(&self.dev, &desc, None)
        }
    }

    fn dispatch(&self, shader: &ID3D11ComputeShader, inputs: &[Option<ID3D11ShaderResourceView>], output: &Texture, params: [u32; 12]) {
        // Explicitly unbind views between passes: the previous UAV becomes an SRV.
        unsafe {
            let ctx = &self.ctx;
            ctx.UpdateSubresource(&self.params, 0, None, params.as_ptr().cast(), 0, 0);
            ctx.CSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            ctx.CSSetShader(shader, None);
            ctx.CSSetShaderResources(0, Some(inputs));
            ctx.CSSetUnorderedAccessViews(0, 1, Some(&output.write), None);
            ctx.Dispatch(output.w.div_ceil(16), output.h.div_ceil(16), 1);
            ctx.CSSetUnorderedAccessViews(0, 1, Some(&None), None);
            ctx.CSSetShaderResources(0, Some(&[None, None, None, None]));
        }
    }
}

struct Texture {
    w: u32,
    h: u32,
    texture: ID3D11Texture2D,
    read: Option<ID3D11ShaderResourceView>,
    write: Option<ID3D11UnorderedAccessView>,
}

impl Texture {
    fn new(dev: &ID3D11Device, w: u32, h: u32, format: DXGI_FORMAT, writable: bool) -> Result<Self> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | if writable { D3D11_BIND_UNORDERED_ACCESS.0 } else { 0 }) as u32,
            ..Default::default()
        };
        unsafe {
            let (mut texture, mut read, mut write) = (None, None, None);
            dev.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(Error::empty)?;
            dev.CreateShaderResourceView(&texture, None, Some(&mut read))?;
            if writable {
                dev.CreateUnorderedAccessView(&texture, None, Some(&mut write))?;
            }
            Ok(Self { w, h, texture, read, write })
        }
    }
}

pub(super) struct Gpu {
    device: Rc<Device>,
    raw: Texture,
    map: Texture,
    work: [Texture; 2],
    levels: [Texture; 2],
    output: Texture,
    radii: [usize; 2],
    tone: Tone,
    chain: Option<(u64, IDXGISwapChain1)>,
    previous: Vec<u8>,
    presented: bool,
}

// A changed scanline affects neighbouring blur samples. Bound the transfer
// without clipping the compute passes, which still see the complete texture.
fn changed_rows(previous: &[u8], raw: &[u8], pitch: usize) -> Option<std::ops::Range<usize>> {
    if previous.len() != raw.len() {
        return Some(0..raw.len() / pitch);
    }
    let mut rows = previous.chunks_exact(pitch).zip(raw.chunks_exact(pitch));
    let first = rows.position(|(a, b)| a != b)?;
    let end = rows.rposition(|(a, b)| a != b).map_or(first + 1, |last| first + last + 2);
    Some(first..end)
}

#[test]
fn dirty_band_includes_both_endpoints_and_preserves_an_unchanged_texture() {
    let prev = [0u8; 32];
    assert_eq!(changed_rows(&[], &prev, 4), Some(0..8));
    assert_eq!(changed_rows(&prev, &prev, 4), None);
    let mut next = prev;
    next[9] = 255;
    assert_eq!(changed_rows(&prev, &next, 4), Some(2..3));
    next[31] = 1;
    assert_eq!(changed_rows(&prev, &next, 4), Some(2..8));
}

impl Gpu {
    pub(super) fn new(recipe: &Recipe) -> Result<Self> {
        let device = Device::get()?;
        let dev = &device.dev;
        let FullFrame { w, h, .. } = recipe.frame;
        let (width, height) = (w as u32, h as u32);
        let (sw, sh) = (recipe.frame.stride() as u32, recipe.frame.height() as u32);
        let raw = Texture::new(dev, sw, sh, DXGI_FORMAT_R8G8B8A8_UINT, false)?;
        let map = Texture::new(dev, width, height, DXGI_FORMAT_R32G32B32A32_UINT, false)?;
        let scratch = || Texture::new(dev, sw, sh, DXGI_FORMAT_R16G16B16A16_UINT, true);
        let level = || Texture::new(dev, sw, sh, DXGI_FORMAT_R8G8B8A8_UINT, true);
        let work = [scratch()?, scratch()?];
        let levels = [level()?, level()?];
        let output = Texture::new(dev, width, height, DXGI_FORMAT_R8G8B8A8_UINT, true)?;
        // A stable wire layout, independent of Rust struct padding. Signed dispersion is biased by 128.
        let packed: Vec<[u32; 4]> = build_lens_taps(recipe.frame, recipe.radius, &recipe.subs, recipe.scale, recipe.tone.dark)
            .into_iter()
            .map(|t| {
                [
                    u32::from(t.gx16) | (u32::from(t.gy16) << 16),
                    u32::from_le_bytes([t.cx16.cast_unsigned() ^ 128, t.cy16.cast_unsigned() ^ 128, t.blur_mix, t.obsidian]),
                    u32::from_le_bytes([t.caustic_q, t.spec_add, t.mask, 0]),
                    0,
                ]
            })
            .collect();
        assert_eq!(packed.len(), (width * height) as usize);
        unsafe {
            device.ctx.UpdateSubresource(&map.texture, 0, None, packed.as_ptr().cast(), width * 16, 0);
        }
        let (mid, deep) = blur_radii(h, recipe.scale);
        Ok(Self { device, raw, map, work, levels, output, radii: [mid, deep], tone: recipe.tone, chain: None, previous: Vec::new(), presented: false })
    }

    fn compute(&mut self, raw: &[u8]) -> Result<()> {
        let d = &self.device;
        let pitch = self.raw.w as usize * 4;
        if raw.len() != pitch * self.raw.h as usize {
            return Err(Error::empty());
        }
        let Some(rows) = changed_rows(&self.previous, raw, pitch) else {
            return unsafe { d.dev.GetDeviceRemovedReason() };
        };
        let area = D3D11_BOX { left: 0, top: rows.start as u32, front: 0, right: self.raw.w, bottom: rows.end as u32, back: 1 };
        let bytes = rows.start * pitch..rows.end * pitch;
        unsafe {
            d.ctx.UpdateSubresource(&self.raw.texture, 0, Some(&area), raw[bytes.clone()].as_ptr().cast(), pitch as u32, 0);
        }
        self.previous.resize(raw.len(), 0);
        self.previous[bytes.clone()].copy_from_slice(&raw[bytes]);
        self.presented = false;
        for (level, count) in [6, 4].into_iter().enumerate() {
            let mut src = if level == 1 { &self.levels[0] } else { &self.raw };
            for pass in 0..count {
                let last = pass + 1 == count;
                let dst = if last { &self.levels[level] } else { &self.work[pass % 2] };
                let mut params = [0u32; 12];
                params[..4].copy_from_slice(&[self.radii[level] as u32, (pass % 2) as u32, u32::from(pass == 0), u32::from(last)]);
                d.dispatch(&d.blur, std::slice::from_ref(&src.read), dst, params);
                src = dst;
            }
        }
        let t = self.tone.adapted(raw, self.raw.w as usize, self.raw.h as usize);
        let mut params = [0u32; 12];
        params[4..9].copy_from_slice(&[t.sat, t.scale, t.bias, t.knee, t.ceiling].map(f32::to_bits));
        let src = [self.raw.read.clone(), self.levels[0].read.clone(), self.levels[1].read.clone(), self.map.read.clone()];
        d.dispatch(&d.lens, &src, &self.output, params);
        unsafe { d.dev.GetDeviceRemovedReason() }
    }

    pub(super) fn render(&mut self, raw: &[u8], revision: u64, current: &dyn Fn() -> bool) -> Result<Option<IDXGISwapChain1>> {
        let same = self.chain.as_ref().is_some_and(|(v, _)| *v == revision);
        self.compute(raw)?;
        if same && self.presented {
            return Ok(None);
        }
        // A repositioned surface must never present into a previous view's swap chain.
        if !same {
            self.presented = false;
            self.chain = Some((revision, self.device.chain(self.output.w, self.output.h)?));
        }
        let chain = &self.chain.as_ref().unwrap().1;
        unsafe {
            let buffer = chain.GetBuffer::<ID3D11Texture2D>(0)?;
            self.device.ctx.CopyResource(&buffer, &self.output.texture);
            drop(buffer);
            // Presentation bypasses the UI completion path. Recheck the view and
            // attachment after dispatch, without holding a lock across Present.
            if !current() {
                return Ok(None);
            }
            let status = chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT);
            if status == DXGI_ERROR_WAS_STILL_DRAWING {
                return Ok(None);
            }
            status.ok()?;
        }
        self.presented = true;
        Ok(Some(chain.clone()))
    }
}

#[cfg(test)]
#[path = "gpu_probe.rs"]
mod probe;

// Kept on the animation thread. Only the textures and presentation chain
// travel with the reusable frame. The UI never maps the GPU output.
pub(super) struct Waves {
    leases: Arc<()>,
    device: Rc<Device>,
    shader: ID3D11ComputeShader,
}
pub(super) struct WaveSurface {
    _lease: Arc<()>,
    raw: Texture,
    output: Texture,
    pub(super) chain: IDXGISwapChain1,
    pub(super) bound: bool,
    pub(super) presented: bool,
}
impl Waves {
    // Compile on the sleeping worker without opening an adapter. Only a
    // gesture may allocate a device, and no device survives a quiet desktop.
    pub(super) fn prepare() -> Result<()> {
        bytecode(&RIPPLE, s!("ripple"))?;
        bytecode(&BLUR, s!("blur"))?;
        bytecode(&LENS, s!("lens"))?;
        Ok(())
    }
    pub(super) fn idle(&self) -> bool {
        Arc::strong_count(&self.leases) == 1
    }
    pub(super) fn new() -> Result<Self> {
        let device = Device::get()?;
        let mut shader = None;
        unsafe {
            device.dev.CreateComputeShader(bytecode(&RIPPLE, s!("ripple"))?, None, Some(&mut shader))?;
        }
        Ok(Self { leases: Arc::new(()), device, shader: shader.ok_or_else(Error::empty)? })
    }
    pub(super) fn surface(&self, w: u32, h: u32, bg: Option<&[u8]>) -> Result<WaveSurface> {
        let dev = &self.device.dev;
        let raw = Texture::new(dev, w, h, DXGI_FORMAT_R8G8B8A8_UINT, false)?;
        if let Some(pixels) = bg {
            if pixels.len() != (w * h * 4) as usize {
                return Err(Error::empty());
            }
            unsafe {
                self.device.ctx.UpdateSubresource(&raw.texture, 0, None, pixels.as_ptr().cast(), w * 4, 0);
            }
        }
        let output = Texture::new(dev, w, h, DXGI_FORMAT_R8G8B8A8_UINT, true)?;
        Ok(WaveSurface { _lease: self.leases.clone(), raw, output, chain: self.device.chain(w, h)?, bound: false, presented: false })
    }
    pub(super) fn draw(&self, s: &mut WaveSurface, params: [f32; 12], current: impl Fn() -> bool) -> Result<()> {
        self.device.dispatch(&self.shader, std::slice::from_ref(&s.raw.read), &s.output, params.map(f32::to_bits));
        unsafe {
            let buffer = s.chain.GetBuffer::<ID3D11Texture2D>(0)?;
            self.device.ctx.CopyResource(&buffer, &s.output.texture);
            drop(buffer);
            if current() {
                let status = s.chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT);
                if status != DXGI_ERROR_WAS_STILL_DRAWING {
                    status.ok()?;
                    s.presented = true;
                }
            }
            self.device.dev.GetDeviceRemovedReason()
        }
    }
}
