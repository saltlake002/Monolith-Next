//! Manual D3D11 checks with synthetic content. Only the test harness reads pixels back.
use super::*;
use crate::{optics::Lens, Shape};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use windows::Win32::System::WinRT::{Composition::ICompositorInterop, CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
use windows::UI::Composition::Compositor;

fn recipe(w: i32, h: i32, scale: f32, dark: bool) -> Recipe {
    let subs = if h > 100 { vec![Shape { rect: smooth_shapes::rect(16. * scale, 52. * scale, 160. * scale, 88. * scale), radius: 20. * scale }] } else { vec![] };
    Recipe { frame: FullFrame { w, h, pad: (32. * scale) as i32 }, radius: 36. * scale, scale, subs, tone: Tone::new(dark, 0.5) }
}

fn input(frame: FullFrame, seed: u8) -> Vec<u8> {
    let mut raw = vec![0; frame.len()];
    for (i, p) in raw.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i % frame.stride() as usize) as u8, (i / frame.stride() as usize) as u8);
        *p = match seed {
            0 => [0, 0, 0, 255],
            1 => [255; 4],
            2 => [if x % 7 == 0 || y % 11 == 0 { 255 } else { 0 }; 4],
            _ => [x.wrapping_add(seed), y ^ seed, x.wrapping_mul(y).wrapping_sub(seed), 255],
        };
    }
    raw
}

impl Gpu {
    fn staging(&self) -> Result<ID3D11Texture2D> {
        unsafe {
            let mut desc = Default::default();
            self.output.texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            self.device.dev.CreateTexture2D(&desc, None, Some(&mut staging))?;
            staging.ok_or_else(Error::empty)
        }
    }
    fn readback(&self, staging: &ID3D11Texture2D, pixels: &mut [u8]) -> Result<()> {
        let ctx = &self.device.ctx;
        let row = self.output.w as usize * 4;
        assert_eq!(pixels.len(), row * self.output.h as usize);
        unsafe {
            ctx.CopyResource(staging, &self.output.texture);
            let mut data = Default::default();
            ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
            for (y, dst) in pixels.chunks_exact_mut(row).enumerate() {
                let ptr = data.pData.cast::<u8>().add(y * data.RowPitch as usize);
                dst.copy_from_slice(std::slice::from_raw_parts(ptr, row));
            }
            ctx.Unmap(staging, 0);
        }
        Ok(())
    }
}

#[test]
#[ignore = "hardware optical parity, synthetic frames only"]
fn gpu_matches_cpu() -> Result<()> {
    for (w, h, k, dark) in [(243, 41, 1., true), (420, 428, 1., false), (630, 642, 1.5, true), (840, 856, 2., false)] {
        let spec = recipe(w, h, k, dark);
        let mut gpu = Gpu::new(&spec)?;
        let staging = gpu.staging()?;
        let mut actual = vec![0; (w * h * 4) as usize];
        let mut cpu = Lens::new(&spec);
        let (mut differences, mut worst) = (0, 0);
        for seed in 0..5 {
            let raw = input(spec.frame, seed);
            let expected = cpu.render(&raw, 1).unwrap();
            gpu.compute(&raw)?;
            gpu.readback(&staging, &mut actual)?;
            for (i, (rgba, bgra)) in actual.as_chunks::<4>().0.iter().zip(expected.as_chunks::<4>().0).enumerate() {
                assert_eq!(rgba[3], bgra[3], "alpha {w}x{h} {seed} pixel {i}");
                for c in 0..3 {
                    let delta = rgba[c].abs_diff(bgra[2 - c]);
                    assert!(delta <= 1 && rgba[c] <= rgba[3], "{w}x{h} seed {seed} pixel {i} GPU {rgba:?} CPU {bgra:?}");
                    differences += usize::from(delta > 0);
                    worst = worst.max(delta);
                }
            }
        }
        let mut samples = vec![];
        for seed in 10..35 {
            let raw = input(spec.frame, seed);
            let start = Instant::now();
            gpu.compute(&raw)?;
            gpu.readback(&staging, &mut actual)?;
            samples.push(start.elapsed());
        }
        samples.sort();
        println!("{w}x{h}: max channel error {worst}, differing channels {differences}, upload + compute + readback p50 {:?}, p95 {:?}", samples[12], samples[23]);
    }
    Ok(())
}

fn present(tx: mpsc::Sender<IDXGISwapChain1>, bound: mpsc::Receiver<()>) -> Result<()> {
    let spec = recipe(420, 428, 1., true);
    let mut gpu = Gpu::new(&spec)?;
    let info = unsafe { gpu.device.dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetDesc()? };
    println!("adapter {}", String::from_utf16_lossy(&info.Description).trim_end_matches('\0'));
    let raw = input(spec.frame, 4);
    let chain = gpu.render(&raw, 1, &|| true)?.unwrap();
    tx.send(chain.clone()).map_err(|_| Error::empty())?;
    bound.recv_timeout(Duration::from_secs(10)).map_err(|_| Error::empty())?;
    assert!(gpu.render(&raw, 1, &|| true)?.is_none());
    let mut changed = raw.clone();
    changed[spec.frame.stride() as usize * 200 + 18] ^= 255;
    assert!(gpu.render(&changed, 1, &|| false)?.is_none());
    assert_eq!(gpu.render(&changed, 1, &|| true)?.unwrap(), chain);
    assert_ne!(gpu.render(&raw, 2, &|| true)?.unwrap(), chain);
    Ok(())
}

#[test]
#[ignore = "manual hardware D3D11 composition check, requires Windows desktop"]
fn worker_swapchain_binds_to_compositor() -> Result<()> {
    let opts = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
    let _dispatcher = unsafe { std::mem::ManuallyDrop::new(CreateDispatcherQueueController(opts)?) };
    let compositor = Compositor::new()?;
    let (tx, rx) = mpsc::channel();
    let (bound, ack) = mpsc::channel();
    let worker = std::thread::spawn(move || present(tx, ack));
    let chain = match rx.recv_timeout(Duration::from_secs(15)) {
        Ok(chain) => chain,
        Err(mpsc::RecvTimeoutError::Disconnected) => return worker.join().unwrap(),
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("timeout creating swap chain"),
    };
    let surface = unsafe { compositor.cast::<ICompositorInterop>()?.CreateCompositionSurfaceForSwapChain(&chain)? };
    let brush = compositor.CreateSurfaceBrushWithSurface(&surface)?;
    let visual = compositor.CreateSpriteVisual()?;
    visual.SetSize(windows_numerics::Vector2 { X: 420., Y: 428. })?;
    visual.SetBrush(&brush)?;
    bound.send(()).map_err(|_| Error::empty())?;
    worker.join().unwrap()
}

#[test]
#[ignore = "manual live D3D11 worker, composition and CPU failover check"]
fn bound_worker_recovers_to_software() -> Result<()> {
    use crate::{
        optics::{OutputBounds, Refraction, Worker},
        Gfx,
    };
    let opts = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
    let _dispatcher = unsafe { std::mem::ManuallyDrop::new(CreateDispatcherQueueController(opts)?) };
    let gfx = Gfx::new()?;
    let (tx, rx) = mpsc::channel();
    let worker = Worker::configured(
        move || {
            let _ = tx.send(());
        },
        true,
    )
    .unwrap();
    assert!(gfx.optics.set(worker).is_ok());
    let parent = gfx.compositor.CreateSpriteVisual()?;
    let shape = Shape { rect: smooth_shapes::rect(0., 0., 420., 428.), radius: 36. };
    let mut lens = Refraction::new(&gfx, &parent, shape, &[], 1., Tone::new(false, 0.5))?;
    // Use the same small desktop sample as the existing GDI test. No pixels persist.
    let out = OutputBounds { left: 0, top: 0, width: 24, height: 16 };
    let first = lens.update(out, 0, 0, true)?;
    rx.recv_timeout(Duration::from_secs(10)).expect("first GPU result");
    assert!(first || lens.update(out, 0, 0, false)?);
    assert!(!lens.surface.stale());
    let stats = gfx.optics_stats().unwrap();
    assert_eq!((stats.gpu_enabled, stats.gpu_frames, stats.rendered), (true, 1, 1));
    // Simulate compositor rejection. The fallback must work even for identical input.
    lens.ticket.disable_gpu();
    lens.update(out, 0, 0, true)?;
    rx.recv_timeout(Duration::from_secs(10)).expect("software result");
    lens.update(out, 0, 0, false)?;
    let stats = gfx.optics_stats().unwrap();
    assert_eq!((stats.gpu_enabled, stats.gpu_frames, stats.rendered, stats.failed), (false, 1, 2, 0));
    assert!(!lens.surface.stale());
    assert_eq!(parent.Children()?.Count()?, 1);
    lens.detach(&parent);
    assert_eq!(gfx.optics_stats().unwrap().reserved_bytes, 0);
    Ok(())
}

#[test]
#[ignore = "D3D11 ripple parity and presentation, synthetic backdrop"]
fn ripple_matches_cpu() -> Result<()> {
    use super::super::ripple::*;
    use smooth_shapes::rect;
    let g = Waves::new()?;
    let (w, h) = (440, 124);
    let patch = rect(0., 0., 440., 124.);
    let bg = BackdropPatch { w, h, bgra: (0..w * h).flat_map(|i| if i % 13 < 6 { [240, 210, 230, 255] } else { [10, 20, 50, 255] }).collect() };
    let mut sw = vec![0; (w * h * 4) as usize];
    let mut hw = sw.clone();
    assert!(g.idle());
    let mut s = g.surface(w, h, Some(&bg.bgra))?;
    assert!(!g.idle());
    let mut desc = Default::default();
    let mut staging = None;
    unsafe {
        s.output.texture.GetDesc(&mut desc);
        desc.Usage = D3D11_USAGE_STAGING;
        desc.BindFlags = 0;
        desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
        g.device.dev.CreateTexture2D(&desc, None, Some(&mut staging))?;
    }
    let staging = staging.unwrap();
    for kind in 0..4 {
        for t in [0.08, 0.35, 0.75] {
            let mut params = [440., 124., kind as f32, t, 220., 0., 240., 0., 0., 1., 0., 1.];
            match kind {
                0 => render_edge_wave(&mut sw, Some(&bg), patch, w, h, 220., 190., 80., t, 1.),
                1 => render_edge_dwell(&mut sw, Some(&bg), patch, w, h, 220., 240., t),
                2 => render_edge_wave(&mut sw, Some(&bg), patch, w, h, 220., 211.2, 76., t, 1.),
                _ => {
                    params[5] = 30.;
                    params[7] = 40.;
                    params[8] = 20.;
                    render_pill_land(&mut sw, Some(&bg), patch, w, h, rect(100., 10., 240., 40.), 20., t);
                }
            }
            let start = std::time::Instant::now();
            g.draw(&mut s, params, || true)?;
            let ctx = &g.device.ctx;
            unsafe {
                ctx.CopyResource(&staging, &s.output.texture);
                let mut data = Default::default();
                ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
                for (y, dst) in hw.chunks_exact_mut((w * 4) as usize).enumerate() {
                    dst.copy_from_slice(std::slice::from_raw_parts(data.pData.cast::<u8>().add(y * data.RowPitch as usize), dst.len()));
                }
                ctx.Unmap(&staging, 0);
            }
            let elapsed = start.elapsed();
            for pixel in hw.as_chunks_mut::<4>().0 {
                pixel.swap(0, 2);
            }
            let worst = hw.iter().zip(&sw).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            eprintln!("wave {kind}, t={t}: max error {worst} incl. readback {elapsed:?}");
            assert!(worst <= 2);
        }
    }
    drop(s);
    assert!(g.idle());
    Ok(())
}
