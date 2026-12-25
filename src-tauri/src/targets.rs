//! What can be recorded: screens and windows.

use serde::Serialize;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::BOOL;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Target {
    /// `m:<adapter>:<output>` or `w:<hwnd>`
    pub id: String,
    pub name: String,
    pub width: u32,
    pub height: u32,
    #[serde(skip)]
    pub source: Source,
    #[serde(skip)]
    pub primary: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Screen { adapter: u32, output: u32, hmonitor: usize },
    Window { hwnd: usize },
}

fn screens() -> Vec<Target> {
    let mut found = Vec::new();
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else { return found };
        for adapter in 0.. {
            let Ok(a) = factory.EnumAdapters1(adapter) else { break };
            for output in 0.. {
                let Ok(o) = a.EnumOutputs(output) else { break };
                let Ok(d) = o.GetDesc() else { continue };
                let r = d.DesktopCoordinates;
                found.push(Target {
                    id: format!("m:{adapter}:{output}"),
                    name: String::new(),
                    width: (r.right - r.left) as u32,
                    height: (r.bottom - r.top) as u32,
                    source: Source::Screen { adapter, output, hmonitor: d.Monitor.0 as usize },
                    primary: is_primary(d.Monitor),
                });
            }
        }
    }
    found.sort_by_key(|t| !t.primary);
    for (i, t) in found.iter_mut().enumerate() {
        t.name = format!("Screen {}{} ({} × {})", i + 1, if t.primary { ", main" } else { "" }, t.width, t.height);
    }
    found
}

fn is_primary(m: HMONITOR) -> bool {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(m, &mut info).as_bool() && info.dwFlags & MONITORINFOF_PRIMARY != 0 }
}

unsafe extern "system" fn on_window(hwnd: HWND, list: LPARAM) -> BOOL {
    let list = unsafe { &mut *(list.0 as *mut Vec<Target>) };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if let Some(t) = window(hwnd).filter(|_| pid != std::process::id()) {
        list.push(t);
    }
    true.into()
}

/// The window as something to record, unless it's hidden or a tool window.
fn window(hwnd: HWND) -> Option<Target> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as _, 4);
        if cloaked != 0 {
            return None;
        }
        let mut title = [0u16; 256];
        let n = GetWindowTextW(hwnd, &mut title) as usize;
        let name = String::from_utf16_lossy(&title[..n]);
        let mut r = RECT::default();
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as _, size_of::<RECT>() as u32).ok()?;
        let (width, height) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
        // Hardware encoders refuse very small pictures.
        if name.is_empty() || name == "Program Manager" || width < 160 || height < 120 {
            return None;
        }
        Some(Target { id: format!("w:{}", hwnd.0 as usize), name, width, height, source: Source::Window { hwnd: hwnd.0 as usize }, primary: false })
    }
}

pub fn list() -> Vec<Target> {
    let mut all = screens();
    unsafe {
        let _ = EnumWindows(Some(on_window), LPARAM(&mut all as *mut _ as isize));
    }
    all
}

/// Whether the window with this id has closed. FFmpeg would wait for it forever.
pub fn closed(id: &str) -> bool {
    id.strip_prefix("w:").and_then(|h| h.parse::<usize>().ok()).is_some_and(|h| !unsafe { IsWindow(Some(HWND(h as _))) }.as_bool())
}

/// The target with this id. No id means the main screen.
pub fn find(id: &str) -> Result<Target, String> {
    let gone = || "That screen or window isn't there any more, or it's minimised. Choose what to record again.".to_string();
    match id.strip_prefix("w:") {
        Some(h) => window(HWND(h.parse::<usize>().map_err(|_| gone())? as _)).ok_or_else(gone),
        None => screens().into_iter().find(|t| id.is_empty() || t.id == id).ok_or_else(gone),
    }
}
