use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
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
            Imaging::{
                CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
                IWICBitmapSource, IWICImagingFactory, WICBitmapEncoderNoCache,
                WICBitmapInterpolationModeFant,
            },
        },
        Security::Cryptography::{
            CRYPT_STRING, CRYPT_STRING_BASE64, CRYPT_STRING_NOCRLF, CryptBinaryToStringW,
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

use crate::desktop::{WindowInfo, WindowTarget};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PNG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_EDGE: u32 = 1600;

#[derive(Debug, Clone, Copy, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Serialize, JsonSchema)]
pub(crate) struct CaptureMetadata {
    pub window_id: String,
    pub captured_at_unix_ms: u64,
    pub frame_system_relative_100ns: i64,
    pub desktop_x: i32,
    pub desktop_y: i32,
    pub crop: Region,
    pub source_width: u32,
    pub source_height: u32,
    pub width: u32,
    pub height: u32,
    pub monitor: String,
    pub dpi: u32,
    pub scale_x: f64,
    pub scale_y: f64,
}

pub(crate) struct CapturedWindow {
    pub metadata: CaptureMetadata,
    pub image_base64: String,
}

#[derive(Clone, Default)]
pub(crate) struct CaptureService {
    busy: Arc<AtomicBool>,
}

struct BusyGuard(Arc<AtomicBool>);

impl Drop for BusyGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct CancelOnDrop(CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl CaptureService {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) async fn capture(
        &self,
        target: WindowTarget,
        region: Option<Region>,
        cancelled: CancellationToken,
    ) -> Result<CapturedWindow, String> {
        if cancelled.is_cancelled() {
            return Err("Window capture cancelled".into());
        }
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Window capture worker is busy")?;
        let busy = BusyGuard(self.busy.clone());
        let cancelled = cancelled.child_token();
        let _cancel_on_drop = CancelOnDrop(cancelled.clone());
        let deadline = Instant::now() + CAPTURE_TIMEOUT;
        let stopped = cancelled.clone();
        let task = tokio::task::spawn_blocking(move || {
            let _busy = busy;
            capture(&target, region, &stopped, deadline)
        });
        tokio::select! {
            result = task => result.map_err(|_| "Window capture worker failed")?,
            () = cancelled.cancelled() => Err("Window capture cancelled".into()),
            () = tokio::time::sleep_until(deadline.into()) => Err("Window capture timed out".into()),
        }
    }
}

struct Apartment;

impl Apartment {
    fn new() -> Result<Self, String> {
        // SAFETY: initialize this blocking worker's COM apartment; Drop balances this call.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }
            .map_err(|_| "Cannot initialize the capture apartment")?;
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
        // SAFETY: change only this worker thread and preserve its previous context for Drop.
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
        // SAFETY: restore the same thread's context before returning it to Tokio's blocking pool.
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

fn check(cancelled: &CancellationToken, deadline: Instant) -> Result<(), String> {
    if cancelled.is_cancelled() {
        Err("Window capture cancelled".into())
    } else if Instant::now() >= deadline {
        Err("Window capture timed out".into())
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
            "Window capture frame is unavailable (HRESULT 0x{:08X})",
            error.code().0 as u32
        )),
    }
}

fn validate_region(width: u32, height: u32, region: Option<Region>) -> Result<Region, String> {
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) > MAX_SOURCE_BYTES / 4 {
        return Err("Window capture source exceeds the 64 MiB limit or is empty".into());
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
        return Err("Capture region must be a nonempty rectangle inside the window".into());
    }
    Ok(region)
}

fn output_size(region: Region) -> (u32, u32) {
    let edge = region.width.max(region.height);
    if edge <= MAX_EDGE {
        (region.width, region.height)
    } else {
        (
            (u64::from(region.width) * u64::from(MAX_EDGE) / u64::from(edge)).max(1) as u32,
            (u64::from(region.height) * u64::from(MAX_EDGE) / u64::from(edge)).max(1) as u32,
        )
    }
}

fn unchanged(before: &WindowInfo, after: &WindowInfo) -> Result<(), String> {
    if after.minimized
        || !after.primary_supported
        || before.bounds != after.bounds
        || before.monitor != after.monitor
        || before.dpi != after.dpi
    {
        Err("Window geometry changed during capture; request a new capture".into())
    } else {
        Ok(())
    }
}

fn capture(
    target: &WindowTarget,
    region: Option<Region>,
    cancelled: &CancellationToken,
    deadline: Instant,
) -> Result<CapturedWindow, String> {
    check(cancelled, deadline)?;
    let _dpi = DpiGuard::new()?;
    let _apartment = Apartment::new()?;
    target.verify()?;
    let before = target.snapshot()?;
    if before.minimized || !before.primary_supported {
        return Err("Capture requires a non-minimized window wholly on the primary display".into());
    }
    let region = validate_region(before.bounds.width, before.bounds.height, region)?;
    let (width, height) = output_size(region);
    // SAFETY: this only reads the selected top-level window's capture-exclusion flags.
    let mut affinity = 0;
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
    if !GraphicsCaptureSession::IsSupported().map_err(|_| "Window capture is unavailable")? {
        return Err("Windows Graphics Capture is unsupported on this device".into());
    }
    let interop: IGraphicsCaptureItemInterop = factory::<GraphicsCaptureItem, _>()
        .map_err(|_| "Window capture requires Windows 10 version 1903 or newer")?;
    let mut module = HMODULE::default();
    // shortcut: pin WGC until https://github.com/robmikh/Win32CaptureSample/issues/99 is fixed.
    // SAFETY: the factory loaded this system module; pinning keeps its pending callbacks executable.
    unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN,
            w!("GraphicsCapture.dll"),
            &mut module,
        )
    }
    .map_err(|_| "Cannot retain the Windows capture runtime safely")?;
    // SAFETY: identity was revalidated; CreateForWindow borrows the HWND.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(HWND(target.hwnd as _)) }
        .map_err(|_| "Cannot capture this window; capture may be restricted")?;
    let size = item.Size().map_err(|_| "Cannot read capture dimensions")?;
    if size.Width != before.bounds.width as i32 || size.Height != before.bounds.height as i32 {
        return Err("Capture dimensions do not match physical window bounds".into());
    }
    let (device, context, winrt_device) = device()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt_device,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )
    .map_err(|_| "Cannot create the window capture frame pool")?;
    let mut guard = CaptureGuard {
        pool,
        session: None,
    };
    guard.session = Some(
        guard
            .pool
            .CreateCaptureSession(&item)
            .map_err(|_| "Cannot create the window capture session")?,
    );
    check(cancelled, deadline)?;
    target.verify()?;
    guard
        .session
        .as_ref()
        .unwrap()
        .StartCapture()
        .map_err(|_| "Cannot start window capture")?;
    let frame = loop {
        check(cancelled, deadline)?;
        target.verify()?;
        match frame_result(guard.pool.TryGetNextFrame())? {
            Some(frame) => break frame,
            None => {
                thread::sleep(Duration::from_millis(5));
            }
        }
    };
    let result = (|| {
        let frame_size = frame
            .ContentSize()
            .map_err(|_| "Cannot read captured frame size")?;
        if frame_size != size {
            return Err("Window resized during capture; request a new capture".into());
        }
        let timestamp = frame
            .SystemRelativeTime()
            .map_err(|_| "Cannot read capture frame time")?
            .Duration;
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
        let pixels = read_pixels(&device, &context, &texture, region, cancelled, deadline)?;
        unchanged(&before, &target.snapshot()?)?;
        check(cancelled, deadline)?;
        let image_base64 = encode_png(&pixels, region, width, height)?;
        check(cancelled, deadline)?;
        target.verify()?;
        unchanged(&before, &target.snapshot()?)?;
        Ok(CapturedWindow {
            metadata: CaptureMetadata {
                window_id: target.window_id.clone(),
                captured_at_unix_ms: captured_at,
                frame_system_relative_100ns: timestamp,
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
                monitor: before.monitor,
                dpi: before.dpi,
                scale_x: f64::from(region.width) / f64::from(width),
                scale_y: f64::from(region.height) / f64::from(height),
            },
            image_base64,
        })
    })();
    let _ = frame.Close();
    drop(frame);
    result
}

fn device() -> Result<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice), String> {
    let (mut device, mut context) = (None, None);
    // SAFETY: output slots are valid and remain owned by this capture thread.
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
    .map_err(|_| "Cannot create the capture graphics device")?;
    let device = device.ok_or("Capture graphics device is missing")?;
    let context = context.ok_or("Capture graphics context is missing")?;
    let threading: ID3D11Multithread = context
        .cast()
        .map_err(|_| "Cannot protect the shared capture graphics context")?;
    // SAFETY: WGC's internal worker and this thread share the device's immediate context.
    unsafe {
        let _ = threading.SetMultithreadProtected(true);
    }
    let dxgi: IDXGIDevice = device
        .cast()
        .map_err(|_| "Cannot access the capture graphics device")?;
    // SAFETY: the DXGI device is valid and owned for the lifetime of the returned WinRT interface.
    let winrt = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .and_then(|device| device.cast())
        .map_err(|_| "Cannot create the WinRT capture device")?;
    Ok((device, context, winrt))
}

fn read_pixels(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    region: Region,
    cancelled: &CancellationToken,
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
    // SAFETY: the staging descriptor matches the source and requests CPU readback only.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }
        .map_err(|_| "Cannot allocate the capture readback texture")?;
    let staging = staging.ok_or("Capture readback texture is missing")?;
    // SAFETY: source and destination have matching dimensions and format.
    unsafe {
        context.CopyResource(&staging, texture);
    }
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    loop {
        check(cancelled, deadline)?;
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
            check(cancelled, deadline)?;
            let offset =
                (region.y as usize + row) * mapped.RowPitch as usize + region.x as usize * 4;
            // SAFETY: the region is inside the mapped texture and each row respects its reported pitch.
            let source = unsafe {
                std::slice::from_raw_parts(mapped.pData.cast::<u8>().add(offset), row_bytes)
            };
            pixels[row * row_bytes..(row + 1) * row_bytes].copy_from_slice(source);
        }
        Ok(pixels)
    })();
    // SAFETY: this thread successfully mapped staging subresource zero above.
    unsafe {
        context.Unmap(&staging, 0);
    }
    result
}

fn encode_png(pixels: &[u8], region: Region, width: u32, height: u32) -> Result<String, String> {
    // SAFETY: COM is initialized on this worker; all objects are owned until encoding completes.
    let result = unsafe {
        (|| -> windows::core::Result<String> {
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
                    "PNG exceeds the 2 MiB limit; request a smaller region",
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
            let flags = CRYPT_STRING(CRYPT_STRING_BASE64.0 | CRYPT_STRING_NOCRLF);
            let mut length = 0;
            CryptBinaryToStringW(&png, flags, None, &mut length).ok()?;
            let mut base64 = vec![0u16; length as usize];
            CryptBinaryToStringW(
                &png,
                flags,
                Some(windows::core::PWSTR(base64.as_mut_ptr())),
                &mut length,
            )
            .ok()?;
            let end = base64
                .iter()
                .position(|&unit| unit == 0)
                .unwrap_or(length as usize);
            Ok(String::from_utf16_lossy(&base64[..end]))
        })()
    };
    result.map_err(|error| {
        if error.code() == windows::core::HRESULT(0x800700DF_u32 as i32) {
            "PNG exceeds the 2 MiB limit; request a smaller region".into()
        } else {
            "Cannot encode the captured image".into()
        }
    })
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
