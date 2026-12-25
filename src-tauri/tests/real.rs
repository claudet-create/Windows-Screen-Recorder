//! Records this PC's real screen and sound for a few seconds each. Run with: cargo test --test real -- --ignored

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread::sleep;
use std::time::{Duration, Instant};

use wss_lib::recorder::{Event, Kind, Recorder};
use wss_lib::settings::Settings;
use wss_lib::{audio, targets};

/// A program that goes away with the test, even a failed one.
struct Show(std::process::Child);

impl Drop for Show {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    rec: Arc<Recorder>,
    saved: Arc<Mutex<Vec<PathBuf>>>,
    errors: Arc<Mutex<Vec<String>>>,
    s: Settings,
}

fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let (saved, errors) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    let (a, b) = (saved.clone(), errors.clone());
    let rec = Recorder::new(dir.path(), move |e| match e {
        Event::Saved(f) => a.lock().unwrap().push(f),
        Event::Error(e) => b.lock().unwrap().push(e),
        Event::State => {}
    });
    let s = Settings { folder: dir.path().join("out it's"), ..Default::default() };
    rec.hub.apply(audio::PC, &s.pc);
    rec.hub.apply(audio::MIC, &s.mic);
    Rig { _dir: dir, rec, saved, errors, s }
}

impl Rig {
    fn wait(&self, n: usize) -> PathBuf {
        let t = Instant::now();
        while self.saved.lock().unwrap().len() < n {
            assert!(t.elapsed() < Duration::from_secs(20), "not saved: {:?}", self.errors.lock().unwrap());
            sleep(Duration::from_millis(50));
        }
        assert!(self.errors.lock().unwrap().is_empty(), "{:?}", self.errors.lock().unwrap());
        assert!(!self.s.folder.join(".wss-unfinished").exists());
        self.saved.lock().unwrap()[n - 1].clone()
    }
}

fn secs(n: u64) {
    sleep(Duration::from_secs(n));
}

fn probe(f: &Path, args: &[&str]) -> String {
    let o = Command::new("ffprobe").args(["-v", "error", "-of", "csv=p=0"]).args(args).arg(f).output().unwrap();
    assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().replace('\r', "")
}

fn length(f: &Path) -> f64 {
    probe(f, &["-show_entries", "format=duration"]).parse().unwrap()
}

fn decodes(f: &Path) {
    let o = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(f).args(["-map", "0", "-f", "null", "-"]).output().unwrap();
    assert!(o.stderr.is_empty(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
#[ignore]
fn pausing_leaves_the_pause_out() {
    let r = rig();
    r.rec.start(Kind::Video, r.s.clone()).unwrap();
    secs(4);
    r.rec.pause().unwrap();
    secs(3);
    r.rec.pause().unwrap();
    secs(4);
    r.rec.stop().unwrap();
    let f = r.wait(1);
    let len = length(&f);
    println!("length {len}, tracks:\n{}", probe(&f, &["-show_entries", "stream=codec_name,width,height,avg_frame_rate,start_time,duration"]));
    assert!((7.5..9.0).contains(&len), "{len}");
    decodes(&f);
}

#[test]
#[ignore]
fn smaller_picture_in_mkv_and_other_codecs() {
    let r = rig();
    for (i, codec) in ["hevc", "av1"].iter().enumerate() {
        let s = Settings { codec: codec.to_string(), height: if i == 0 { 1080 } else { 0 }, container: if i == 0 { "mkv" } else { "mp4" }.into(), ..r.s.clone() };
        r.rec.start(Kind::Video, s).unwrap();
        secs(3);
        r.rec.stop().unwrap();
        let f = r.wait(i + 1);
        println!("{codec}: {}", probe(&f, &["-select_streams", "v", "-show_entries", "stream=codec_name,width,height,avg_frame_rate"]));
        decodes(&f);
    }
}

/// Works without a microphone too: its track is silent then.
#[test]
#[ignore]
fn microphone_and_pc_sound_get_their_own_tracks() {
    use wss_lib::ffmpeg::{Output, Recording, View, encoders, video_args};
    let r = rig();
    std::fs::create_dir_all(&r.s.folder).unwrap();
    let f = r.s.folder.join("tracks.mkv");
    let t = targets::find("").unwrap();
    let both = [audio::PC, audio::MIC];
    let s = Settings { denoise: true, ..r.s.clone() };
    let view = View { target: &t, settings: &s, live: None };
    encoders();
    let run = Recording::start(&r.rec.hub, &both, Some(&view), &r.s.folder.join("log"), |t0| video_args(&view, &both, encoders(), t0, &Output::File(&f))).unwrap();
    secs(3);
    run.stop(true);
    let tracks = probe(&f, &["-select_streams", "a", "-show_entries", "stream=codec_name:stream_tags=title"]);
    println!("{tracks}");
    assert_eq!(tracks, "aac,Everything\naac,PC sound\naac,Microphone");
    assert!((2.3..3.5).contains(&length(&f)));
    decodes(&f);
}

/// If encoding were too slow, stopping would cut off the frames still waiting.
#[test]
#[ignore]
fn keeps_up_at_120() {
    let r = rig();
    r.rec.start(Kind::Video, Settings { fps: 120, quality: "best".into(), ..r.s.clone() }).unwrap();
    secs(8);
    let t = Instant::now();
    r.rec.stop().unwrap();
    let f = r.wait(1);
    println!("120 fps: {} after {:?}, length {}", probe(&f, &["-select_streams", "v", "-show_entries", "stream=nb_frames,avg_frame_rate,duration"]), t.elapsed(), length(&f));
    let frames: f64 = probe(&f, &["-select_streams", "v", "-show_entries", "stream=nb_frames"]).parse().unwrap();
    assert!(frames > 7.0 * 120.0, "{frames}");
}

#[test]
#[ignore]
fn sound_alone_in_every_format() {
    let r = rig();
    for (i, format) in ["wav", "flac", "mp3"].iter().enumerate() {
        r.rec.start(Kind::Audio, Settings { audio_format: format.to_string(), audio_from: "pc".into(), ..r.s.clone() }).unwrap();
        secs(3);
        r.rec.stop().unwrap();
        let f = r.wait(i + 1);
        let len = length(&f);
        println!("{format}: {len}");
        assert!((2.85..3.2).contains(&len), "{format} {len}");
        decodes(&f);
    }
}

#[test]
#[ignore]
fn replay_keeps_the_last_seconds() {
    let r = rig();
    r.rec.replay_on(Settings { replay_secs: 10, ..r.s.clone() }).unwrap();
    secs(16);
    r.rec.replay_save().unwrap();
    let f = r.wait(1);
    let len = length(&f);
    println!("replay {len}\n{}", probe(&f, &["-show_entries", "stream=codec_name,start_time,duration"]));
    assert!((8.0..13.0).contains(&len), "{len}");
    decodes(&f);
    r.rec.replay_off();
}

#[test]
#[ignore]
fn a_recording_cut_off_by_a_crash_is_finished_later() {
    let r = rig();
    r.rec.start(Kind::Video, r.s.clone()).unwrap();
    secs(6);
    let left = std::fs::read_dir(r.s.folder.join(".wss-unfinished")).unwrap().next().unwrap().unwrap().path();
    let copy = tempfile::tempdir().unwrap();
    let there = copy.path().join(".wss-unfinished").join("x");
    std::fs::create_dir_all(&there).unwrap();
    for f in ["job.json", "000.mkv"] {
        std::fs::copy(left.join(f), there.join(f)).unwrap(); // as if the power went out right now
    }
    r.rec.stop().unwrap();
    r.wait(1);
    r.rec.recover(copy.path());
    let len = length(&r.wait(2));
    println!("recovered {len} of 6 s");
    assert!(len > 2.5, "{len}");
}

#[test]
#[ignore]
fn a_window_and_what_happens_when_it_closes() {
    let r = rig();
    let show = Show(Command::new("ffplay").args(["-v", "error", "-an", "-window_title", "wss-test-window", "-x", "641", "-y", "361", "-f", "lavfi", "testsrc=s=640x360:r=30"]).spawn().unwrap());
    secs(2);
    let t = targets::list().into_iter().find(|t| t.name == "wss-test-window").expect("the window is listed");
    r.rec.start(Kind::Video, Settings { target: t.id, ..r.s.clone() }).unwrap();
    secs(4);
    drop(show);
    let t = Instant::now();
    while r.saved.lock().unwrap().is_empty() && t.elapsed() < Duration::from_secs(12) {
        sleep(Duration::from_millis(100));
    }
    println!("after close: {:?} {:?} {:?} {}", t.elapsed(), r.saved.lock().unwrap(), r.errors.lock().unwrap(), serde_json::to_string(&r.rec.state()).unwrap());
    let f = r.saved.lock().unwrap()[0].clone();
    println!("{} {}", length(&f), probe(&f, &["-select_streams", "v", "-show_entries", "stream=codec_name,width,height,nb_frames"]));
    decodes(&f);
}

/// When each 9 kHz beep starts, as a player would time it, whatever else is playing: 5 ms at a time, how much 9 kHz is in there.
fn beeps(f: &Path) -> Vec<f64> {
    let o = Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(f).args(["-map", "0:a:0", "-ac", "1", "-af", "aresample=48000:async=1:first_pts=0", "-f", "f32le", "-"]).output().unwrap();
    let sound: Vec<f32> = o.stdout.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
    let loud: Vec<f32> = sound
        .chunks_exact(240)
        .map(|c| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, x) in c.iter().enumerate() {
                let a = i as f32 * std::f32::consts::TAU * 9000.0 / 48000.0;
                re += x * a.cos();
                im += x * a.sin();
            }
            re.hypot(im) / 120.0
        })
        .collect();
    (20..loud.len()).filter(|&i| loud[i] > 0.015 && loud[i - 20..i].iter().all(|&l| l < 0.015)).map(|i| i as f64 * 0.005).collect()
}

/// Shows a window that turns white at the very moment it starts a beep, once a second.
fn flash_and_beep(times: usize, id: std::sync::mpsc::Sender<String>) {
    use windows::Win32::Foundation::{COLORREF, RECT};
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, FillRect, GetDC};
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let hwnd = CreateWindowExW(WS_EX_TOPMOST, w!("Static"), w!("wss-sync"), WS_POPUP | WS_VISIBLE, 100, 100, 640, 360, None, None, None, None).unwrap();
        id.send(format!("w:{}", hwnd.0 as usize)).unwrap();
        let dc = GetDC(Some(hwnd));
        let fill = |c: u32| {
            FillRect(dc, &RECT { left: 0, top: 0, right: 640, bottom: 360 }, CreateSolidBrush(COLORREF(c)));
        };
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).unwrap();
        let out: IAudioClient = all.GetDefaultAudioEndpoint(eRender, eConsole).unwrap().Activate(CLSCTX_ALL, None).unwrap();
        let format = WAVEFORMATEX { wFormatTag: 3, nChannels: 1, nSamplesPerSec: 48000, nAvgBytesPerSec: 192000, nBlockAlign: 4, wBitsPerSample: 32, cbSize: 0 };
        out.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 2_000_000, 0, &format, None).unwrap();
        let to: IAudioRenderClient = out.GetService().unwrap();
        out.Start().unwrap();
        for _ in 0..times {
            let wait = |ms| {
                let t = Instant::now();
                while t.elapsed() < Duration::from_millis(ms) {
                    let mut m = MSG::default();
                    while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&m);
                    }
                    sleep(Duration::from_millis(2));
                }
            };
            fill(0);
            wait(900);
            let _ = DwmFlush();
            fill(0xFF_FF_FF);
            let data = std::slice::from_raw_parts_mut(to.GetBuffer(4800).unwrap() as *mut f32, 4800);
            data.iter_mut().enumerate().for_each(|(i, x)| *x = 0.1 * (i as f32 * std::f32::consts::TAU * 9000.0 / 48000.0).sin());
            to.ReleaseBuffer(4800, 0).unwrap();
            wait(100);
        }
    }
}

#[test]
#[ignore]
fn sound_matches_the_picture() {
    let (tx, id) = std::sync::mpsc::channel();
    let source = std::thread::spawn(|| flash_and_beep(6, tx));
    let id = id.recv().unwrap();
    sleep(Duration::from_millis(300));
    // The window and the whole screen, each captured its own way, at the same time.
    let rigs = [id, String::new()].map(|target| {
        let r = rig();
        let container = std::env::var("WSS_TEST_CONTAINER").unwrap_or("mp4".into());
        r.rec.start(Kind::Video, Settings { target, container, ..r.s.clone() }).unwrap();
        r
    });
    secs(4);
    for r in &rigs {
        r.rec.stop().unwrap();
    }
    let mut all = Vec::new();
    for (r, crop) in rigs.iter().zip(["crop=100:100:20:20", "crop=100:100:200:200"]) {
        let f = r.wait(1);
        let o = Command::new("ffmpeg").args(["-hide_banner", "-nostats", "-i"]).arg(&f).args(["-an", "-vf", &format!("{crop},negate,blackdetect=d=0.03:pix_th=0.2"), "-f", "null", "-"]).output().unwrap();
        let flashes: Vec<f64> = String::from_utf8_lossy(&o.stderr).split("black_start:").skip(1).filter_map(|x| x.split_whitespace().next()?.parse().ok()).collect();
        let beeps = beeps(&f);
        println!("flashes {flashes:?}\nbeeps {beeps:?}");
        let off: Vec<f64> = flashes.iter().filter_map(|f| beeps.iter().map(|b| b - f).min_by(|a, b| a.abs().total_cmp(&b.abs()))).collect();
        println!("sound is late by {off:?} s");
        let off: Vec<f64> = off.into_iter().filter(|o| o.abs() < 0.5).collect(); // a flash may come before the first beep
        all.push((off.len(), off.iter().sum::<f64>() / off.len() as f64));
    }
    source.join().unwrap();
    // The average: one flash can only be placed to within a frame, 17 ms.
    assert!(all.iter().all(|(n, off)| *n >= 2 && off.abs() < 0.05), "{all:?}");
}

#[test]
#[ignore]
fn a_window_that_stands_still_stops_at_once() {
    let r = rig();
    let show = Show(Command::new("ffplay").args(["-v", "error", "-an", "-window_title", "wss-still", "-f", "lavfi", "color=red:s=640x360:r=1:d=1"]).spawn().unwrap());
    secs(3);
    let id = targets::list().into_iter().find(|t| t.name == "wss-still").unwrap().id;
    r.rec.start(Kind::Video, Settings { target: id, ..r.s.clone() }).unwrap();
    secs(5);
    let t = Instant::now();
    r.rec.stop().unwrap();
    let f = r.wait(1);
    println!("still window: stopped in {:?}, length {}, {}", t.elapsed(), length(&f), probe(&f, &["-show_entries", "stream=codec_name,duration,nb_frames"]));
    drop(show);
    assert!(t.elapsed() < Duration::from_secs(5));
}

/// One pixel of the picture at a moment, as R, G and B.
fn pixel(f: &Path, at: f64, x: u32, y: u32) -> [u8; 3] {
    let o = Command::new("ffmpeg").args(["-v", "error", "-ss", &at.to_string(), "-i"]).arg(f).args(["-frames:v", "1", "-vf", &format!("crop=2:2:{x}:{y},scale=1:1,format=rgb24"), "-f", "rawvideo", "-"]).output().unwrap();
    o.stdout[..3].try_into().unwrap_or_else(|_| panic!("no picture at {at}: {}", String::from_utf8_lossy(&o.stderr)))
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 30) // the player that shows the test windows is a bit off itself
}

const LIME: [u8; 3] = [0, 255, 0];
const RED: [u8; 3] = [255, 0, 0];

fn still_window(name: &str, colour: &str) -> (Show, String) {
    let show = Show(Command::new("ffplay").args(["-v", "error", "-an", "-noborder", "-window_title", name, "-f", "lavfi", &format!("color={colour}:s=640x360:r=5")]).spawn().unwrap());
    let t = Instant::now();
    loop {
        if let Some(t) = targets::list().into_iter().find(|t| t.name == name) {
            sleep(Duration::from_millis(500));
            return (show, t.id);
        }
        assert!(t.elapsed() < Duration::from_secs(8));
        sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore]
fn webcam_logo_and_area_are_in_the_picture() {
    let r = rig();
    std::fs::create_dir_all(&r.s.folder).unwrap();
    let logo = r.s.folder.join("logo.png");
    assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "color=red:s=64x64", "-frames:v", "1"]).arg(&logo).status().unwrap().success());
    let over = |what: String, corner: &str| wss_lib::settings::Overlay { on: true, what, corner: corner.into(), size: 20 };
    let s = Settings { area: Some([0.25, 0.25, 0.5, 0.5]), webcam: over("test".into(), "br"), logo: over(logo.to_string_lossy().into(), "tl"), ..r.s.clone() };
    // From the screen, and from a window, which take different ways.
    let (_show, window) = still_window("wss-over", "blue");
    for (i, target) in [String::new(), window].into_iter().enumerate() {
        r.rec.start(Kind::Video, Settings { target, ..s.clone() }).unwrap();
        secs(4);
        r.rec.stop().unwrap();
        let f = r.wait(i + 1);
        let dims = probe(&f, &["-select_streams", "v", "-show_entries", "stream=width,height"]);
        let (w, h) = dims.split_once(',').map(|(w, h)| (w.parse::<u32>().unwrap(), h.parse::<u32>().unwrap())).unwrap();
        println!("{w}x{h}, logo {:?}, webcam {:?}, middle {:?}", pixel(&f, 2.5, w / 10, w / 30), pixel(&f, 2.5, w - w / 10, h - w / 20), pixel(&f, 2.5, w / 2, h / 2));
        assert!(near(pixel(&f, 2.5, w / 10, w / 30), RED));
        assert!(near(pixel(&f, 2.5, w - w / 10, h - w / 20), LIME));
        decodes(&f);
    }
}

/// Plays the streaming service: takes one stream and saves it.
fn service(port: u16, key: &str, to: &Path) -> Show {
    Show(Command::new("ffmpeg").args(["-v", "error", "-y", "-listen", "1", "-i", &format!("rtmp://127.0.0.1:{port}/app/{key}"), "-map", "0", "-c", "copy", "-cluster_time_limit", "500", "-flush_packets", "1"]).arg(to).spawn().unwrap())
}

#[test]
#[ignore]
fn streams_switches_hides_and_reconnects() {
    let r = rig();
    std::fs::create_dir_all(&r.s.folder).unwrap();
    let before = wss_lib::stream::key("custom");
    assert!(before.is_none(), "this test would replace your own key");
    wss_lib::stream::set_key("custom", "s3cret-key").unwrap();
    struct Forget;
    impl Drop for Forget {
        fn drop(&mut self) {
            let _ = wss_lib::stream::set_key("custom", "");
        }
    }
    let _forget = Forget;
    let (_a, red) = still_window("wss-red", "red");
    let (_b, lime) = still_window("wss-lime", "lime");
    let first = r.s.folder.join("first.mkv");
    let mut server = service(19351, "s3cret-key", &first);
    secs(1);
    let s = Settings { target: red, services: vec!["custom".into()], custom_server: "rtmp://127.0.0.1:19351/app".into(), stream_height: 720, stream_kbps: 3000, ..r.s.clone() };
    r.rec.live_start(&s).unwrap();
    secs(4);
    println!("{}", serde_json::to_string(&r.rec.state()).unwrap());
    r.rec.live_switch(&Settings { target: lime, ..s.clone() }).unwrap();
    secs(4);
    r.rec.live_cover().unwrap();
    secs(4);
    assert!(serde_json::to_string(&r.rec.state()).unwrap().contains("\"live\",\"kbps\""));
    let _ = server.0.kill(); // the connection breaks
    let _ = server.0.wait();
    let second = r.s.folder.join("second.mkv");
    let _server = service(19351, "s3cret-key", &second);
    secs(9);
    println!("after a break: {}", serde_json::to_string(&r.rec.state()).unwrap());
    r.rec.live_stop();
    secs(1);
    println!("{}", probe(&first, &["-show_entries", "stream=codec_name,width,height,avg_frame_rate"]));
    println!("first connection {}", probe(&first, &["-select_streams", "v", "-show_entries", "packet=pts_time"]).lines().last().unwrap());
    let seen = [2.5, 6.5, 10.5].map(|t| pixel(&first, t, 640, 360));
    println!("red, lime, hidden: {seen:?}; second connection {}", length(&second));
    assert!(near(seen[0], RED) && near(seen[1], LIME) && near(seen[2], [0; 3]));
    assert!(length(&second) > 1.0);
    assert!(r.errors.lock().unwrap().is_empty());
}

#[test]
#[ignore]
fn trimming_makes_a_new_file() {
    let r = rig();
    std::fs::create_dir_all(&r.s.folder).unwrap();
    let f = r.s.folder.join("a.mp4");
    assert!(Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "testsrc=s=320x240:r=30:d=8", "-f", "lavfi", "-i", "sine=d=8", "-c:v", "libx264", "-g", "60"]).arg(&f).status().unwrap().success());
    let out = wss_lib::library::trim(&r.s.folder, "a.mp4", 3.0, 6.0).unwrap();
    println!("{} {}", out.display(), length(&out));
    assert!((2.8..3.2).contains(&length(&out)) && f.exists() && out.ends_with("a trimmed.mp4"));
    assert!(wss_lib::library::trim(&r.s.folder, "a.mp4", 5.0, 2.0).is_err());
}
