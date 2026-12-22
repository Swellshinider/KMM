use std::{
    path::Path,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use windows::{
    Graphics::{
        Capture::{
            Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem,
            GraphicsCaptureSession,
        },
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Foundation::{HGLOBAL, HMODULE, HWND},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_HARDWARE,
            Direct3D11::{
                D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
                D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice,
                ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
            },
            Dxgi::{DXGI_ERROR_WAS_STILL_DRAWING, IDXGIDevice},
            Gdi::HMONITOR,
            Imaging::{
                CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
                IWICBitmapSource, IWICImagingFactory, WICBitmapEncoderNoCache,
                WICBitmapInterpolationModeFant,
            },
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CoCreateInstance, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
                StructuredStorage::CreateStreamOnHGlobal,
            },
            LibraryLoader::{GET_MODULE_HANDLE_EX_FLAG_PIN, GetModuleHandleExW},
            WinRT::{
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
                Graphics::Capture::IGraphicsCaptureItemInterop,
                RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
            },
        },
    },
    core::{Interface, factory, w},
};

use crate::{
    cancel::CancelFlag,
    desktop::{MonitorInfo, MonitorList, WindowInfo, WindowTarget},
    view::{CoordMap, output_size, view_size},
};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_SOURCE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PNG_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CaptureMetadata {
    pub target: String,
    pub output: String,
    pub captured_at_unix_ms: u64,
    pub desktop_x: i32,
    pub desktop_y: i32,
    pub crop: Region,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub scale_x: f64,
    pub scale_y: f64,
    /// Set when the image is not the default screenshot, whose coordinates need no map.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map: Option<CoordMap>,
}

pub(crate) struct CapturedImage {
    pub metadata: CaptureMetadata,
    pub png_bytes: Vec<u8>,
}

pub(crate) struct Apartment;

impl Apartment {
    pub(crate) fn new() -> Result<Self, String> {
        // SAFETY: initialize this thread's COM apartment; Drop balances this call.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|_| "Cannot initialize the COM apartment")?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this thread owns the successful COM initialization.
        unsafe {
            RoUninitialize();
        }
    }
}

struct DpiGuard(windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT);

impl DpiGuard {
    fn new() -> Result<Self, String> {
        use windows_sys::Win32::UI::HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        };
        // SAFETY: change only this thread's DPI context and restore it in Drop.
        let previous =
            unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if previous.is_null() {
            return Err("Cannot enable physical capture coordinates".into());
        }
        Ok(Self(previous))
    }
}

impl Drop for DpiGuard {
    fn drop(&mut self) {
        // SAFETY: restore the same thread's context.
        unsafe {
            windows_sys::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(self.0);
        }
    }
}

struct CaptureGuard {
    pool: Direct3D11CaptureFramePool,
    session: Option<GraphicsCaptureSession>,
}

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        if let Some(session) = &self.session {
            let _ = session.Close();
        }
        let _ = self.pool.Close();
    }
}

fn check(cancel: &CancelFlag, deadline: Instant) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Capture cancelled".into())
    } else if Instant::now() >= deadline {
        Err("Capture timed out".into())
    } else {
        Ok(())
    }
}

fn frame_result(
    result: windows::core::Result<Direct3D11CaptureFrame>,
) -> Result<Option<Direct3D11CaptureFrame>, String> {
    match result {
        Ok(frame) => Ok(Some(frame)),
        // windows-core 0.61 represents the documented empty-pool null as Err(S_OK).
        Err(error) if error.code().0 == 0 => Ok(None),
        Err(error) => Err(format!(
            "Capture frame is unavailable (HRESULT 0x{:08X})",
            error.code().0 as u32
        )),
    }
}

pub(crate) fn validate_region(
    width: u32,
    height: u32,
    region: Option<Region>,
) -> Result<Region, String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_SOURCE_BYTES / 4 {
        return Err("Capture source exceeds size limit or is empty".into());
    }
    let region = region.unwrap_or(Region {
        x: 0,
        y: 0,
        width,
        height,
    });
    if region.width == 0
        || region.height == 0
        || u64::from(region.x) + u64::from(region.width) > u64::from(width)
        || u64::from(region.y) + u64::from(region.height) > u64::from(height)
    {
        return Err("Capture crop must be a nonempty rectangle inside the target".into());
    }
    Ok(region)
}

type CapturePlan = (Region, (u32, u32), Option<CoordMap>);

/// Resolves the physical region to capture, the saved image size, and the map to print for a
/// non-default capture. `crop` is given in pixels of the target's default screenshot.
fn plan_capture(
    width: u32,
    height: u32,
    crop: Option<Region>,
    max_edge: Option<u32>,
    full: bool,
) -> Result<CapturePlan, String> {
    let mut region = validate_region(width, height, None)?;
    if let Some(crop) = crop {
        let (view_w, view_h) = view_size(width, height);
        validate_region(view_w, view_h, Some(crop)).map_err(|_| {
            format!(
                "Capture crop must be a nonempty rectangle inside the {view_w}x{view_h} default screenshot"
            )
        })?;
        // Rounding both edges keeps the region nonempty and inside the target.
        let edge = |v: u32, view: u32, native: u32| {
            ((2 * u64::from(v) * u64::from(native) + u64::from(view)) / (2 * u64::from(view)))
                as u32
        };
        let (x, y) = (edge(crop.x, view_w, width), edge(crop.y, view_h, height));
        region = Region {
            x,
            y,
            width: edge(crop.x + crop.width, view_w, width) - x,
            height: edge(crop.y + crop.height, view_h, height) - y,
        };
    }
    let img = match max_edge {
        _ if full => (region.width, region.height),
        Some(limit) => output_size(region.width, region.height, limit),
        None => view_size(region.width, region.height),
    };
    let map = (crop.is_some() || max_edge.is_some() || full).then_some(CoordMap {
        src: (region.width, region.height),
        img,
        offset: (region.x, region.y),
    });
    Ok((region, img, map))
}

fn unchanged(before: &WindowInfo, after: &WindowInfo) -> Result<(), String> {
    if after.minimized
        || !after.single_monitor
        || before.bounds != after.bounds
        || before.monitor_device != after.monitor_device
        || before.dpi != after.dpi
    {
        Err("Window geometry changed during capture; retry".into())
    } else {
        Ok(())
    }
}

fn init_wgc_interop() -> Result<IGraphicsCaptureItemInterop, String> {
    if !GraphicsCaptureSession::IsSupported().map_err(|_| "Windows capture is unavailable")? {
        return Err("Windows Graphics Capture is unsupported on this device".into());
    }
    let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()
        .map_err(|_| "Capture requires Windows 10 version 1903 or newer")?;
    let mut module = HMODULE::default();
    // shortcut: pin WGC until https://github.com/robmikh/Win32CaptureSample/issues/99 is fixed.
    // SAFETY: the factory loaded this system module; pinning keeps pending callbacks executable.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN,
            w!("GraphicsCapture.dll"),
            &mut module,
        )
    }
    .map_err(|_| "Cannot retain the Windows capture runtime safely")?;
    Ok(interop)
}

pub(crate) fn capture_window_to_file(
    target: &WindowTarget,
    monitors: &MonitorList,
    output_path: &Path,
    region: Option<Region>,
    max_edge: Option<u32>,
    full: bool,
    cancel: &CancelFlag,
) -> Result<CaptureMetadata, String> {
    let image = capture_window(
        target,
        monitors,
        output_path,
        region,
        max_edge,
        full,
        cancel,
    )?;
    write_png_file(output_path, &image.png_bytes)?;
    Ok(image.metadata)
}

pub(crate) fn capture_monitor_to_file(
    monitor: &MonitorInfo,
    output_path: &Path,
    region: Option<Region>,
    max_edge: Option<u32>,
    full: bool,
    cancel: &CancelFlag,
) -> Result<CaptureMetadata, String> {
    let image = capture_monitor(monitor, output_path, region, max_edge, full, cancel)?;
    write_png_file(output_path, &image.png_bytes)?;
    Ok(image.metadata)
}

fn write_png_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes)
        .map_err(|error| format!("Cannot write screenshot to '{}': {error}", path.display()))
}

fn capture_window(
    target: &WindowTarget,
    monitors: &MonitorList,
    output_path: &Path,
    region: Option<Region>,
    max_edge: Option<u32>,
    full: bool,
    cancel: &CancelFlag,
) -> Result<CapturedImage, String> {
    let deadline = Instant::now() + CAPTURE_TIMEOUT;
    check(cancel, deadline)?;
    let _dpi = DpiGuard::new()?;
    let _apartment = Apartment::new()?;
    target.verify()?;
    let before = target.snapshot(monitors)?;
    if before.minimized || !before.single_monitor {
        return Err("Capture requires a non-minimized window wholly on one display".into());
    }
    let (region, (width, height), map) = plan_capture(
        before.bounds.width,
        before.bounds.height,
        region,
        max_edge,
        full,
    )?;

    let mut affinity = 0;
    // SAFETY: reads the selected top-level window's capture-exclusion flags.
    if unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowDisplayAffinity(
            target.hwnd as _,
            &mut affinity,
        )
    } != 0
        && affinity != 0
    {
        return Err("Window content is protected from capture".into());
    }

    let interop = init_wgc_interop()?;
    // SAFETY: identity was verified; CreateForWindow borrows the HWND.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(HWND(target.hwnd as _)) }
        .map_err(|_| "Cannot capture this window; capture may be restricted")?;
    let size = item.Size().map_err(|_| "Cannot read capture dimensions")?;
    if size.Width != before.bounds.width as i32 || size.Height != before.bounds.height as i32 {
        return Err("Capture dimensions do not match physical window bounds".into());
    }

    let (pixels, captured_at) =
        grab_item_pixels(&item, size, region, cancel, deadline, || target.verify())?;
    unchanged(&before, &target.snapshot(monitors)?)?;
    check(cancel, deadline)?;
    let png_bytes = encode_png(&pixels, region, width, height)?;
    check(cancel, deadline)?;
    target.verify()?;
    unchanged(&before, &target.snapshot(monitors)?)?;

    Ok(CapturedImage {
        metadata: CaptureMetadata {
            target: format!("app:{}", target.id),
            output: output_path.display().to_string(),
            captured_at_unix_ms: captured_at,
            desktop_x: before
                .bounds
                .x
                .checked_add(region.x as i32)
                .ok_or("Capture coordinate overflow")?,
            desktop_y: before
                .bounds
                .y
                .checked_add(region.y as i32)
                .ok_or("Capture coordinate overflow")?,
            crop: region,
            source_width: before.bounds.width,
            source_height: before.bounds.height,
            width,
            height,
            dpi: before.dpi,
            scale_x: f64::from(region.width) / f64::from(width),
            scale_y: f64::from(region.height) / f64::from(height),
            map,
        },
        png_bytes,
    })
}

fn capture_monitor(
    monitor: &MonitorInfo,
    output_path: &Path,
    region: Option<Region>,
    max_edge: Option<u32>,
    full: bool,
    cancel: &CancelFlag,
) -> Result<CapturedImage, String> {
    let deadline = Instant::now() + CAPTURE_TIMEOUT;
    check(cancel, deadline)?;
    let _dpi = DpiGuard::new()?;
    let _apartment = Apartment::new()?;
    let (region, (width, height), map) = plan_capture(
        monitor.bounds.width,
        monitor.bounds.height,
        region,
        max_edge,
        full,
    )?;

    let interop = init_wgc_interop()?;
    // SAFETY: `hmonitor` comes from EnumDisplayMonitors; CreateForMonitor borrows it.
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForMonitor(HMONITOR(monitor.hmonitor as _)) }
            .map_err(|_| "Cannot capture this monitor")?;
    let size = item.Size().map_err(|_| "Cannot read capture dimensions")?;
    if size.Width != monitor.bounds.width as i32 || size.Height != monitor.bounds.height as i32 {
        return Err("Monitor capture dimensions do not match monitor bounds".into());
    }

    let (pixels, captured_at) = grab_item_pixels(&item, size, region, cancel, deadline, || Ok(()))?;
    check(cancel, deadline)?;
    let png_bytes = encode_png(&pixels, region, width, height)?;

    Ok(CapturedImage {
        metadata: CaptureMetadata {
            target: format!("monitor:{}", monitor.id),
            output: output_path.display().to_string(),
            captured_at_unix_ms: captured_at,
            desktop_x: monitor
                .bounds
                .x
                .checked_add(region.x as i32)
                .ok_or("Capture coordinate overflow")?,
            desktop_y: monitor
                .bounds
                .y
                .checked_add(region.y as i32)
                .ok_or("Capture coordinate overflow")?,
            crop: region,
            source_width: monitor.bounds.width,
            source_height: monitor.bounds.height,
            width,
            height,
            dpi: monitor.dpi,
            scale_x: f64::from(region.width) / f64::from(width),
            scale_y: f64::from(region.height) / f64::from(height),
            map,
        },
        png_bytes,
    })
}

fn grab_item_pixels(
    item: &GraphicsCaptureItem,
    size: windows::Graphics::SizeInt32,
    region: Region,
    cancel: &CancelFlag,
    deadline: Instant,
    verify: impl Fn() -> Result<(), String>,
) -> Result<(Vec<u8>, u64), String> {
    let (device, context, winrt_device) = device()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )
    .map_err(|_| "Cannot create capture frame pool")?;
    let mut guard = CaptureGuard {
        pool,
        session: None,
    };
    guard.session = Some(
        guard
            .pool
            .CreateCaptureSession(item)
            .map_err(|_| "Cannot create capture session")?,
    );
    check(cancel, deadline)?;
    verify()?;
    guard
        .session
        .as_ref()
        .unwrap()
        .StartCapture()
        .map_err(|_| "Cannot start capture")?;
    let frame = loop {
        check(cancel, deadline)?;
        verify()?;
        match frame_result(guard.pool.TryGetNextFrame())? {
            Some(frame) => break frame,
            None => thread::sleep(Duration::from_millis(5)),
        }
    };
    let result = (|| {
        let frame_size = frame
            .ContentSize()
            .map_err(|_| "Cannot read captured frame size")?;
        if frame_size != size {
            return Err("Target resized during capture; retry".into());
        }
        let captured_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Cannot read capture clock")?
            .as_millis() as u64;
        let surface = frame.Surface().map_err(|_| "Cannot read capture surface")?;
        let access: IDirect3DDxgiInterfaceAccess = surface
            .cast()
            .map_err(|_| "Cannot access capture texture")?;
        // SAFETY: the capture surface exposes the requested COM texture interface.
        let texture: ID3D11Texture2D =
            unsafe { access.GetInterface() }.map_err(|_| "Cannot read capture texture")?;
        let pixels = read_pixels(&device, &context, &texture, region, cancel, deadline)?;
        Ok((pixels, captured_at))
    })();
    let _ = frame.Close();
    drop(frame);
    result
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice), String> {
    let (mut device, mut context) = (None, None);
    // SAFETY: output slots are valid and remain owned by this thread.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(|_| "Cannot create capture graphics device")?;
    let device = device.ok_or("Capture graphics device is missing")?;
    let context = context.ok_or("Capture graphics context is missing")?;
    let threading: ID3D11Multithread = context
        .cast()
        .map_err(|_| "Cannot protect capture graphics context")?;
    // SAFETY: WGC's internal worker and this thread share the immediate context.
    unsafe {
        let _ = threading.SetMultithreadProtected(true);
    }
    let dxgi: IDXGIDevice = device
        .cast()
        .map_err(|_| "Cannot access capture graphics device")?;
    // SAFETY: the DXGI device is valid and owned for the lifetime of the returned WinRT interface.
    let winrt = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|device| device.cast())
        .map_err(|_| "Cannot create WinRT capture device")?;
    Ok((device, context, winrt))
}

fn read_pixels(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    region: Region,
    cancel: &CancelFlag,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: texture is a valid capture texture, desc is an initialized output slot.
    unsafe {
        texture.GetDesc(&mut desc);
    }
    validate_region(desc.Width, desc.Height, Some(region))?;
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    desc.MiscFlags = 0;
    let mut staging = None;
    // SAFETY: staging descriptor matches source and requests CPU readback only.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }
        .map_err(|_| "Cannot allocate capture readback texture")?;
    let staging = staging.ok_or("Capture readback texture is missing")?;
    // SAFETY: source and destination have matching dimensions and format.
    unsafe {
        context.CopyResource(&staging, texture);
    }
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    loop {
        check(cancel, deadline)?;
        // SAFETY: mapping is nonblocking; mapped receives a read-only CPU address on success.
        match unsafe {
            context.Map(
                &staging,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            )
        } {
            Ok(()) => break,
            Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return Err("Cannot read back captured pixels".into()),
        }
    }
    let result = (|| {
        if mapped.pData.is_null() || u64::from(mapped.RowPitch) < u64::from(desc.Width) * 4 {
            return Err("Capture readback layout is invalid".into());
        }
        let row_bytes = region.width as usize * 4;
        let mut pixels = vec![0u8; row_bytes * region.height as usize];
        for row in 0..region.height as usize {
            check(cancel, deadline)?;
            let offset =
                (region.y as usize + row) * mapped.RowPitch as usize + region.x as usize * 4;
            // SAFETY: region is inside the mapped texture and each row respects its pitch.
            let source = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(offset), row_bytes)
            };
            pixels[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(source);
        }
        Ok(pixels)
    })();
    // SAFETY: balances the successful Map call above.
    unsafe {
        context.Unmap(&staging, 0);
    }
    result
}

fn encode_png(pixels: &[u8], region: Region, width: u32, height: u32) -> Result<Vec<u8>, String> {
    // SAFETY: COM is initialized on this thread; all objects are owned until encoding completes.
    let result = unsafe {
        (|| -> windows::core::Result<Vec<u8>> {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let bitmap = factory.CreateBitmapFromMemory(
                region.width,
                region.height,
                &GUID_WICPixelFormat32bppBGRA,
                region.width * 4,
                pixels,
            )?;
            let source: IWICBitmapSource = if (width, height) == (region.width, region.height) {
                bitmap.cast()?
            } else {
                let scaler = factory.CreateBitmapScaler()?;
                scaler.Initialize(&bitmap, width, height, WICBitmapInterpolationModeFant)?;
                scaler.cast()?
            };
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let encoder = factory.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut options) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(|| {
                windows::core::Error::new(
                    windows::core::HRESULT(0x80004005_u32 as i32),
                    "PNG encoder frame is missing",
                )
            })?;
            frame.Initialize(options.as_ref())?;
            frame.SetSize(width, height)?;
            let mut format = GUID_WICPixelFormat32bppBGRA;
            frame.SetPixelFormat(&mut format)?;
            frame.WriteSource(&source, std::ptr::null())?;
            frame.Commit()?;
            encoder.Commit()?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            if stat.cbSize > MAX_PNG_BYTES {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x800700DF_u32 as i32),
                    "PNG exceeds the 32 MiB limit",
                ));
            }
            let mut png = vec![0; stat.cbSize as usize];
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut read = 0;
            stream
                .Read(png.as_mut_ptr().cast(), png.len() as u32, Some(&mut read))
                .ok()?;
            if read as usize != png.len() {
                return Err(windows::core::Error::new(
                    windows::core::HRESULT(0x80004005_u32 as i32),
                    "PNG stream read was incomplete",
                ));
            }
            Ok(png)
        })()
    };
    result.map_err(|error| {
        if error.code() == windows::core::HRESULT(0x800700DF_u32 as i32) {
            "PNG exceeds the 32 MiB limit; use --crop or --max-size".into()
        } else {
            "Cannot encode captured image".into()
        }
    })
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
