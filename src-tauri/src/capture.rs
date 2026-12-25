//! Pictures of a window (or a screen FFmpeg can't duplicate), sent at a steady pace.
//! FFmpeg's own window capture stalls while the window stands still or is minimised, and loses the recording.

use std::fs::File;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Interface, Result};

use crate::targets::Source;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

/// Changes a picture while it's being sent.
#[derive(Default)]
pub struct Control {
    /// Sends black, and no sound or webcam.
    pub cover: Arc<AtomicBool>,
    /// Takes over from the capture that's sending.
    pub next: Mutex<Option<Capture>>,
}

pub struct Capture {
    context: ID3D11VideoContext1,
    copier: ID3D11DeviceContext,
    video: ID3D11VideoDevice,
    winrt: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    /// The size of the pictures sent; it stays when the window's changes.
    w: u32,
    h: u32,
    /// The part to show: left, top, width and height, each 0 to 1.
    area: [f64; 4],
    small: ID3D11Texture2D,
    readable: ID3D11Texture2D,
    /// Made for one source size.
    converter: Option<(SizeInt32, ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor)>,
    /// The last picture, as NV12.
    pub last: Vec<u8>,
}

// Used by one thread at a time.
unsafe impl Send for Capture {}

impl Capture {
    /// Starts capturing and waits for the first picture.
    pub fn start(of: Source, w: u32, h: u32, cursor: bool, area: Option<[f64; 4]>) -> std::result::Result<Capture, String> {
        let mut c = Self::open(of, w, h, cursor).map_err(|e| format!("Windows wouldn't let WSS capture that: {}", e.message()))?;
        c.area = area.unwrap_or(c.area);
        let since = Instant::now();
        while c.last.is_empty() {
            c.update().map_err(|e| format!("Couldn't read the picture: {}", e.message()))?;
            if since.elapsed() > Duration::from_secs(3) {
                return Err("That window isn't showing anything. If it's minimised, open it first.".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(c)
    }

    fn open(of: Source, w: u32, h: u32, cursor: bool) -> Result<Capture> {
        unsafe {
            let (mut device, mut context) = (None, None);
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), flags, Some(&[D3D_FEATURE_LEVEL_11_0]), D3D11_SDK_VERSION, Some(&mut device), None, Some(&mut context))?;
            let (device, context) = (device.unwrap(), context.unwrap());
            let texture = |usage, bind: D3D11_BIND_FLAG, cpu: D3D11_CPU_ACCESS_FLAG| {
                let d = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 1, ArraySize: 1, Format: DXGI_FORMAT_NV12, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: usage, BindFlags: bind.0 as u32, CPUAccessFlags: cpu.0 as u32, MiscFlags: 0 };
                let mut t = None;
                device.CreateTexture2D(&d, None, Some(&mut t)).map(|_| t.unwrap())
            };
            let small = texture(D3D11_USAGE_DEFAULT, D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_FLAG(0))?;
            let readable = texture(D3D11_USAGE_STAGING, D3D11_BIND_FLAG(0), D3D11_CPU_ACCESS_READ)?;

            let items = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = match of {
                Source::Window { hwnd } => items.CreateForWindow(HWND(hwnd as _))?,
                Source::Screen { hmonitor, .. } => items.CreateForMonitor(HMONITOR(hmonitor as _))?,
            };
            let winrt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let size = item.Size()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt, FORMAT, 2, size)?;
            let session = pool.CreateCaptureSession(&item)?;
            // Older versions of Windows can't do some of these; the capture works without.
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(cursor);
            // Exactly 1 ms lifts Windows' own limit of about 50 pictures a second (found while making WGL).
            let _ = session.SetMinUpdateInterval(windows::Foundation::TimeSpan { Duration: 10_000 });
            session.StartCapture()?;
            Ok(Capture { context: context.cast()?, copier: context, video: device.cast()?, winrt, pool, session, size, w, h, area: [0.0, 0.0, 1.0, 1.0], small, readable, converter: None, last: Vec::new() })
        }
    }

    /// Reads the newest picture into `last`, if there is a new one.
    fn update(&mut self) -> Result<()> {
        let Ok(mut frame) = self.pool.TryGetNextFrame() else { return Ok(()) };
        while let Ok(newer) = self.pool.TryGetNextFrame() {
            frame = newer;
        }
        let size = frame.ContentSize()?;
        let texture: ID3D11Texture2D = unsafe { frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
        let mut d = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut d) };
        // Just after a window grows, the texture is still the old size.
        let shown = SizeInt32 { Width: size.Width.min(d.Width as i32), Height: size.Height.min(d.Height as i32) };
        if shown.Width > 0 && shown.Height > 0 {
            self.convert(&texture, SizeInt32 { Width: d.Width as i32, Height: d.Height as i32 }, shown)?;
        }
        if size != self.size && size.Width > 0 && size.Height > 0 {
            self.size = size;
            drop(frame);
            self.pool.Recreate(&self.winrt, FORMAT, 2, size)?;
        }
        Ok(())
    }

    /// Fits the picture into ours on the graphics card, with black bars where the shape differs, and copies it out.
    fn convert(&mut self, from: &ID3D11Texture2D, whole: SizeInt32, shown: SizeInt32) -> Result<()> {
        let (w, h) = (self.w as i32, self.h as i32);
        let cx = &self.context;
        unsafe {
            if self.converter.as_ref().is_none_or(|c| c.0 != whole) {
                let rate = DXGI_RATIONAL { Numerator: 60, Denominator: 1 };
                let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC { InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE, InputFrameRate: rate, InputWidth: whole.Width as u32, InputHeight: whole.Height as u32, OutputFrameRate: rate, OutputWidth: self.w, OutputHeight: self.h, Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL };
                let kinds = self.video.CreateVideoProcessorEnumerator(&d)?;
                let vp = self.video.CreateVideoProcessor(&kinds, 0)?;
                cx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
                cx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
                cx.VideoProcessorSetStreamColorSpace1(&vp, 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                cx.VideoProcessorSetOutputColorSpace1(&vp, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
                let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
                cx.VideoProcessorSetOutputBackgroundColor(&vp, false, &black);
                self.converter = Some((whole, kinds, vp));
            }
            let (_, kinds, vp) = self.converter.as_ref().unwrap();
            let part = |at: f64, of: i32| ((at * of as f64).round() as i32).clamp(0, of);
            let [ax, ay, aw, ah] = self.area;
            let from_rect = RECT { left: part(ax, shown.Width), top: part(ay, shown.Height), right: part(ax + aw, shown.Width), bottom: part(ay + ah, shown.Height) };
            let (dw, dh) = fit((from_rect.right - from_rect.left).max(1), (from_rect.bottom - from_rect.top).max(1), w, h);
            let (x, y) = ((w - dw) / 2, (h - dh) / 2);
            cx.VideoProcessorSetStreamSourceRect(vp, 0, true, Some(&from_rect));
            cx.VideoProcessorSetStreamDestRect(vp, 0, true, Some(&RECT { left: x, top: y, right: x + dw, bottom: y + dh }));

            let (mut input, mut output) = (None, None);
            let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { FourCC: 0, ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, Anonymous: Default::default() };
            self.video.CreateVideoProcessorInputView(from, kinds, &d, Some(&mut input))?;
            let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, Anonymous: Default::default() };
            self.video.CreateVideoProcessorOutputView(&self.small, kinds, &d, Some(&mut output))?;
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(input), ..Default::default() };
            let done = cx.VideoProcessorBlt(vp, output.as_ref().unwrap(), 0, std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            done?;

            self.copier.CopyResource(&self.readable, &self.small);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.copier.Map(&self.readable, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            self.last.clear();
            // The brightness rows, then half as many rows of colour, all padded to the pitch.
            for row in 0..self.h as usize * 3 / 2 {
                self.last.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(row * m.RowPitch as usize), self.w as usize));
            }
            self.copier.Unmap(&self.readable, 0);
        }
        Ok(())
    }

    /// Sends pictures until `stop`, or until nobody reads them. While nothing changes it repeats the last one.
    pub fn send(mut self, to: &mut File, fps: u32, stop: Arc<AtomicBool>, control: &Control) {
        let mut black = vec![16; self.last.len() * 2 / 3];
        black.resize(self.last.len(), 128);
        let start = Instant::now();
        let mut n = 0u64;
        while !stop.load(Relaxed) {
            // Late pictures are skipped, not sent in a rush; FFmpeg goes by when they arrive.
            n = (n + 1).max((start.elapsed().as_secs_f64() * fps as f64) as u64);
            std::thread::sleep((start + Duration::from_secs_f64(n as f64 / fps as f64)).saturating_duration_since(Instant::now()));
            if let Some(next) = control.next.lock().unwrap().take() {
                self = next;
            }
            let _ = self.update();
            if to.write_all(if control.cover.load(Relaxed) { &black } else { &self.last }).is_err() {
                return;
            }
        }
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// The largest even size of the shape `w`×`h` that fits in `into_w`×`into_h`.
fn fit(w: i32, h: i32, into_w: i32, into_h: i32) -> (i32, i32) {
    let scale = (into_w as f64 / w as f64).min(into_h as f64 / h as f64);
    // A pixel lost to rounding the size down to even isn't worth scaling the picture for.
    if (into_w - w).abs() <= 1 && (into_h - h).abs() <= 1 {
        return (into_w, into_h);
    }
    let even = |x: f64, most: i32| ((x.round() as i32) & !1).clamp(2, most);
    (even(w as f64 * scale, into_w), even(h as f64 * scale, into_h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resized_window_keeps_its_shape() {
        assert_eq!(fit(1921, 1081, 1920, 1080), (1920, 1080));
        assert_eq!(fit(800, 600, 1920, 1080), (1440, 1080));
        assert_eq!(fit(4000, 100, 1920, 1080), (1920, 48));
    }
}
