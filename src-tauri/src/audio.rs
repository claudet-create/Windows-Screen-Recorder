//! Listens to the PC's sound and the microphone and feeds both to whoever records.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::core::HSTRING;

use crate::settings;

pub const RATE: u64 = 48_000;
pub const PC: usize = 0;
pub const MIC: usize = 1;

/// Sends one source's sound to one recording, keeping it in step with the clock.
struct Writer {
    id: u64,
    to: Sender<Vec<u8>>,
    start: Instant,
    /// Stereo samples sent so far.
    sent: u64,
    /// While on, only silence is sent.
    cover: Arc<AtomicBool>,
}

impl Writer {
    fn due(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.start).as_micros() as u64 * RATE / 1_000_000
    }

    /// Fills up with silence until `due`, then sends `heard`. False when nobody listens any more.
    fn write(&mut self, due: u64, heard: &[f32]) -> bool {
        let gap = due.saturating_sub(self.sent);
        let mut out = vec![0u8; gap as usize * 8];
        if self.cover.load(Relaxed) {
            out.resize(out.len() + heard.len() * 4, 0);
        } else {
            out.extend(heard.iter().flat_map(|s| s.to_le_bytes()));
        }
        self.sent += gap + heard.len() as u64 / 2;
        out.is_empty() || self.to.send(out).is_ok()
    }

    /// Sends sound that was heard `at` this moment.
    /// shortcut: a sound card whose clock runs off gets a tiny cut or gap now and then; resample if anyone hears it.
    fn push(&mut self, heard: &[f32], at: Instant) -> bool {
        let due = self.due(at);
        if at < self.start || self.sent > due + ms(40) {
            return true; // from before the recording, or ahead of the clock: leave it out
        }
        // Times wobble a little; only a real gap is filled.
        self.write(if due > self.sent + ms(10) { due } else { self.sent }, heard)
    }

    /// Windows sends nothing while nothing plays, so that becomes silence, a bit behind in case sound is on its way.
    fn idle(&mut self, now: Instant) -> bool {
        let due = self.due(now);
        due < self.sent + ms(150) || self.write(due - ms(100), &[])
    }
}

const fn ms(n: u64) -> u64 {
    RATE * n / 1000
}

#[derive(Default)]
struct Source {
    device: Mutex<String>,
    gain: AtomicU32,
    peak: AtomicU32,
    available: AtomicBool,
    writers: Mutex<Vec<Writer>>,
}

#[derive(Default)]
pub struct Hub {
    sources: [Source; 2],
    metering: AtomicBool,
    next_id: AtomicU64,
}

impl Hub {
    pub fn start() -> Arc<Hub> {
        let hub = Arc::new(Hub::default());
        for i in [PC, MIC] {
            let hub = hub.clone();
            std::thread::spawn(move || listen(&hub, i));
        }
        hub
    }

    pub fn apply(&self, i: usize, s: &settings::Source) {
        *self.sources[i].device.lock().unwrap() = s.device.clone();
        let gain = if s.muted { 0.0 } else { s.volume as f32 / 100.0 };
        self.sources[i].gain.store(gain.to_bits(), Relaxed);
    }

    /// Listens for the level meters, even while nothing records.
    pub fn meter(&self, on: bool) {
        self.metering.store(on, Relaxed);
    }

    /// The loudest sample of each source since the last call.
    pub fn levels(&self) -> [f32; 2] {
        [PC, MIC].map(|i| f32::from_bits(self.sources[i].peak.swap(0, Relaxed)))
    }

    /// Sends a source's sound from `start` on. Returns the id to stop it with.
    pub fn send(&self, i: usize, to: Sender<Vec<u8>>, start: Instant, cover: Arc<AtomicBool>) -> u64 {
        let id = self.next_id.fetch_add(1, Relaxed);
        self.sources[i].writers.lock().unwrap().push(Writer { id, to, start, sent: 0, cover });
        id
    }

    pub fn stop(&self, id: u64) {
        for s in &self.sources {
            s.writers.lock().unwrap().retain(|w| w.id != id);
        }
    }
}

struct Open {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    id: String,
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn flow(i: usize) -> EDataFlow {
    if i == PC { eRender } else { eCapture }
}

fn enumerator() -> windows::core::Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

unsafe fn id_of(d: &IMMDevice) -> windows::core::Result<String> {
    unsafe {
        let p = d.GetId()?;
        let id = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        Ok(id)
    }
}

/// The chosen device, or Windows' default one when none is chosen or it's unplugged.
fn device(i: usize, id: &str) -> windows::core::Result<IMMDevice> {
    unsafe {
        let all = enumerator()?;
        if !id.is_empty() {
            if let Ok(d) = all.GetDevice(&HSTRING::from(id)) {
                if d.GetState()? == DEVICE_STATE_ACTIVE {
                    return Ok(d);
                }
            }
        }
        all.GetDefaultAudioEndpoint(flow(i), eConsole)
    }
}

/// Whether there is anything to record from (a PC may have no microphone).
pub fn has_device(i: usize) -> bool {
    com();
    device(i, "").is_ok()
}

fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn open(i: usize, id: &str) -> windows::core::Result<Open> {
    unsafe {
        let d = device(i, id)?;
        let client: IAudioClient = d.Activate(CLSCTX_ALL, None)?;
        let format = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: RATE as u32, nAvgBytesPerSec: RATE as u32 * 8, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
        let mut flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if i == PC {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
        let capture = client.GetService()?;
        client.Start()?;
        Ok(Open { client, capture, id: id_of(&d)? })
    }
}

/// Hands over everything waiting in the device's buffer, with when it was heard.
fn read(o: &Open, mut heard: impl FnMut(&mut [f32], Instant)) -> windows::core::Result<()> {
    unsafe {
        while o.capture.GetNextPacketSize()? > 0 {
            let (mut data, mut frames, mut flags, mut time) = (std::ptr::null_mut(), 0, 0, 0);
            o.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut time))?;
            let n = frames as usize * 2;
            let mut bit = if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 { vec![0.0; n] } else { std::slice::from_raw_parts(data as *const f32, n).to_vec() };
            o.capture.ReleaseBuffer(frames)?;
            let (mut ticks, mut rate) = (0, 0);
            QueryPerformanceFrequency(&mut rate)?;
            QueryPerformanceCounter(&mut ticks)?;
            // The packet's time is in units of 100 ns on the same clock.
            let ago = (ticks as i128 * 10_000_000 / rate as i128 - time as i128).clamp(0, 5_000_000) as u64;
            let ago = if flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 { 0 } else { ago };
            let now = Instant::now();
            heard(&mut bit, now.checked_sub(Duration::from_nanos(ago * 100)).unwrap_or(now));
        }
    }
    Ok(())
}

fn listen(hub: &Hub, i: usize) {
    com();
    let me = &hub.sources[i];
    let mut dev: Option<Open> = None;
    let mut checked = Instant::now() - Duration::from_secs(5);
    loop {
        std::thread::sleep(Duration::from_millis(10));
        let wanted = hub.metering.load(Relaxed) || !me.writers.lock().unwrap().is_empty();
        if !wanted {
            dev = None; // lets go of the microphone
            continue;
        }
        // Once a second: follow the chosen or default device, and retry one that failed.
        if checked.elapsed() > Duration::from_secs(1) || dev.is_none() && me.available.load(Relaxed) {
            checked = Instant::now();
            let want = me.device.lock().unwrap().clone();
            let now = device(i, &want).and_then(|d| unsafe { id_of(&d) }).ok();
            if now.is_none() || dev.as_ref().map(|d| &d.id) != now.as_ref() {
                dev = open(i, &want).ok();
            }
            me.available.store(dev.is_some(), Relaxed);
        }
        if let Some(d) = &dev {
            let gain = f32::from_bits(me.gain.load(Relaxed));
            let done = read(d, |heard, at| {
                let mut peak = 0f32;
                for s in heard.iter_mut() {
                    *s *= gain;
                    peak = peak.max(s.abs());
                }
                me.peak.fetch_max(peak.to_bits(), Relaxed); // the bits of positive floats sort like the floats
                me.writers.lock().unwrap().retain_mut(|w| w.push(heard, at));
            });
            if done.is_err() {
                dev = None;
                me.available.store(false, Relaxed);
            }
        }
        let now = Instant::now();
        me.writers.lock().unwrap().retain_mut(|w| w.idle(now));
    }
}

#[derive(Serialize)]
pub struct Device {
    id: String,
    name: String,
}

/// The PC's outputs, or its microphones.
pub fn devices(i: usize) -> Vec<Device> {
    com();
    let all = || -> windows::core::Result<Vec<Device>> {
        unsafe {
            let list = enumerator()?.EnumAudioEndpoints(flow(i), DEVICE_STATE_ACTIVE)?;
            (0..list.GetCount()?)
                .map(|n| {
                    let d = list.Item(n)?;
                    let name = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?.to_string();
                    Ok(Device { id: id_of(&d)?, name })
                })
                .collect()
        }
    };
    all().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_fills_gaps_so_sound_stays_on_the_clock() {
        let (to, from) = std::sync::mpsc::channel();
        let start = Instant::now();
        let mut w = Writer { id: 0, to, start, sent: 0, cover: Default::default() };
        let at = |ms| start + Duration::from_millis(ms);
        let bit = vec![0.5f32; 960]; // 10 ms
        assert!(w.idle(at(100)) && w.sent == 0, "sound may still be on its way");
        assert!(w.idle(at(1000)) && w.sent == ms(900));
        assert!(w.push(&bit, at(1000)));
        assert_eq!(w.sent, ms(1010), "sound lands exactly when it was heard");
        let sent: Vec<u8> = from.try_iter().flatten().collect();
        assert_eq!(sent.len() as u64, w.sent * 8);
        assert!(sent[ms(1000) as usize * 8 - 8..].starts_with(&[0; 8]) && sent[ms(1000) as usize * 8..].starts_with(&0.5f32.to_le_bytes()));
        for i in 1..100 {
            assert!(w.push(&bit, at(1000 + i * 10 + i % 3))); // times that wobble
        }
        assert_eq!(w.sent, ms(2000), "steady sound is passed on untouched");
        for _ in 0..20 {
            w.push(&bit, at(2000)); // far more than the clock allows
        }
        assert!(w.sent <= ms(2060));
        from.try_iter().count();
        w.cover.store(true, Relaxed);
        w.push(&bit, at(2100));
        assert!(from.recv().unwrap().iter().all(|&b| b == 0), "covered sound is silent");
        drop(from);
        assert!(!w.push(&bit, at(3000)), "a recording that ended is dropped");
    }
}
