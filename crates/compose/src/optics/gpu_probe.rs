//! Opt-in feasibility experiment. No HWND, desktop capture, readback or runtime switch.
//! The UI binds one composition surface. Only the worker touches the immediate context.
use super::{FullFrame, Lens, Recipe, Tone};
use std::{sync::mpsc, time::Duration};
use windows::core::*;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::{
    Direct3D::D3D_DRIVER_TYPE_HARDWARE,
    Direct3D11::*,
    Dxgi::{Common::*, *},
};
use windows::Win32::System::WinRT::{Composition::ICompositorInterop, CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
use windows::UI::Composition::Compositor;

const WIDTH: u32 = 420;
const HEIGHT: u32 = 428;

fn present(tx: mpsc::Sender<IDXGISwapChain1>, bound: mpsc::Receiver<()>) -> Result<()> {
    let mut device = None;
    unsafe {
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut device), None, None)?;
    }
    let device = device.ok_or_else(Error::empty)?;
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: WIDTH,
        Height: HEIGHT,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    let chain = unsafe {
        let adapter = device.cast::<IDXGIDevice>()?.GetAdapter()?;
        let info = adapter.GetDesc()?;
        let len = info.Description.iter().position(|&c| c == 0).unwrap_or(info.Description.len());
        println!("adapter {} feature level {:#x}", String::from_utf16_lossy(&info.Description[..len]), device.GetFeatureLevel().0);
        adapter.GetParent::<IDXGIFactory2>()?.CreateSwapChainForComposition(&device, &desc, None)?
    };
    tx.send(chain.clone()).map_err(|_| Error::empty())?;
    bound.recv_timeout(Duration::from_secs(10)).map_err(|_| Error::empty())?;
    let frame = FullFrame { w: WIDTH as i32, h: HEIGHT as i32, pad: 32 };
    let mut lens = Lens::new(&Recipe { frame, radius: 36., subs: vec![], scale: 1., tone: Tone::new(true, 0.5) });
    let mut raw = vec![0; frame.len()];
    for (i, p) in raw.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        *p = [i as u8, (i / 32) as u8, 170, 255];
    }
    let pixels = lens.render(&raw, 1).unwrap();
    assert_eq!(pixels.len(), (WIDTH * HEIGHT * 4) as usize);
    // The source covers exactly one BGRA8 back buffer, with no row padding.
    unsafe {
        let buffer = chain.GetBuffer::<ID3D11Texture2D>(0)?;
        device.GetImmediateContext()?.UpdateSubresource(&buffer, 0, None, pixels.as_ptr().cast(), WIDTH * 4, 0);
        drop(buffer);
        let status = chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT);
        println!("{}x{} transparent surface, Present returned {status:?}", WIDTH, HEIGHT);
        status.ok()?;
        device.GetDeviceRemovedReason()?;
    }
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
    visual.SetSize(windows_numerics::Vector2 { X: WIDTH as f32, Y: HEIGHT as f32 })?;
    visual.SetBrush(&brush)?;
    bound.send(()).map_err(|_| Error::empty())?;
    worker.join().unwrap()
}
