//! The webcam. A camera can only be opened once, so one FFmpeg reads it for every recording, stream and preview.

use std::fs::File;
use std::io::{Read, Write};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use crate::ffmpeg;

pub const W: u32 = 640;
pub const H: u32 = 360;
const SIZE: usize = (W * H * 4) as usize;

pub struct Camera {
    child: Mutex<Child>,
    /// The newest picture as RGBA; see-through until there is one, and after the camera is unplugged.
    last: Arc<Mutex<Vec<u8>>>,
}

/// The camera with this name, already open or opened now. It closes with its last user.
pub fn open(name: &str) -> Result<Arc<Camera>, String> {
    static OPEN: Mutex<Option<(String, Weak<Camera>)>> = Mutex::new(None);
    let mut open = OPEN.lock().unwrap();
    if let Some(c) = open.as_ref().filter(|(n, _)| n == name).and_then(|(_, c)| c.upgrade()) {
        if matches!(c.child.lock().unwrap().try_wait(), Ok(None)) {
            return Ok(c);
        }
    }
    let mut c = ffmpeg::command("ffmpeg")?;
    c.args(["-loglevel", "error", "-nostdin"]);
    if cfg!(debug_assertions) && name == "test" {
        c.args(["-re", "-f", "lavfi", "-i", "color=lime:s=1280x720:r=30"]); // for PCs without a camera
    } else {
        c.args(["-f", "dshow", "-rtbufsize", "64M", "-i", &format!("video={name}")]);
    }
    c.args(["-vf", &format!("scale={W}:{H}:force_original_aspect_ratio=increase,crop={W}:{H},format=rgba"), "-r", "30", "-f", "rawvideo", "-"]).stdout(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
    ffmpeg::tie(&child);
    let mut out = child.stdout.take().ok_or("No picture from the camera")?;
    let last = Arc::new(Mutex::new(vec![0; SIZE]));
    let to = last.clone();
    std::thread::spawn(move || {
        let mut next = vec![0; SIZE];
        while out.read_exact(&mut next).is_ok() {
            to.lock().unwrap().copy_from_slice(&next);
        }
        to.lock().unwrap().fill(0);
    });
    let camera = Arc::new(Camera { child: Mutex::new(child), last });
    *open = Some((name.into(), Arc::downgrade(&camera)));
    Ok(camera)
}

impl Camera {
    pub fn picture(&self) -> Vec<u8> {
        self.last.lock().unwrap().clone()
    }

    /// Sends pictures until `stop`, or until nobody reads them. While `cover` is on they're see-through.
    pub fn send(&self, to: &mut File, stop: &AtomicBool, cover: &AtomicBool) {
        let nothing = vec![0; SIZE];
        while !stop.load(Relaxed) {
            let done = if cover.load(Relaxed) { to.write_all(&nothing) } else { to.write_all(&self.picture()) };
            if done.is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(33));
        }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        let mut c = self.child.lock().unwrap();
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// The names of the cameras on this PC.
pub fn list() -> Vec<String> {
    let Ok(mut c) = ffmpeg::command("ffmpeg") else { return vec![] };
    c.args(["-hide_banner", "-nostdin", "-list_devices", "true", "-f", "dshow", "-i", "dummy"]).stderr(Stdio::piped());
    c.output().map(|o| names(&String::from_utf8_lossy(&o.stderr))).unwrap_or_default()
}

/// Lines look like: [in#0 @ 0000] "HD Webcam" (video)
fn names(log: &str) -> Vec<String> {
    log.lines().filter(|l| l.trim_end().ends_with("(video)")).filter_map(|l| Some(l.split_once('"')?.1.rsplit_once('"')?.0.to_string())).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_only_cameras() {
        let log = "[in#0 @ 01] \"HD \"Pro\" Cam\" (video)\r\n[in#0 @ 01]   Alternative name \"@device_pnp\"\r\n[in#0 @ 01] \"Mic\" (audio)\r\n";
        assert_eq!(super::names(log), ["HD \"Pro\" Cam"]);
    }
}
