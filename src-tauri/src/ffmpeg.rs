//! Finds FFmpeg, builds its commands and looks after its processes.

use std::fs::File;
use std::io::{Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_OUTBOUND};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Pipes::*;
use windows::core::HSTRING;

use crate::audio::{Hub, MIC, PC};
use crate::camera;
use crate::capture::{Capture, Control};
use crate::settings::{Overlay, Settings};
use crate::targets::{Source, Target};

const NO_WINDOW: u32 = 0x0800_0000;
const ABOVE_NORMAL: u32 = 0x0000_8000;

/// FFmpeg beside WSS, or else the installed one.
pub fn tool(name: &str) -> Option<PathBuf> {
    let file = format!("{name}.exe");
    let beside = std::env::current_exe().ok()?.with_file_name(&file);
    std::iter::once(beside).chain(std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(&file))).find(|p| p.is_file())
}

pub fn command(name: &str) -> Result<Command, String> {
    let mut c = Command::new(tool(name).ok_or("WSS needs FFmpeg. Install it with: winget install Gyan.FFmpeg.Essentials, then open WSS again.")?);
    c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    Ok(c)
}

/// Runs FFmpeg to the end; the error is the last thing it said.
pub fn run(args: &[String], dir: &Path) -> Result<(), String> {
    let mut c = command("ffmpeg")?;
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]).args(args).current_dir(dir).stderr(Stdio::piped());
    let child = c.spawn().map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
    tie(&child);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(last_line(&String::from_utf8_lossy(&out.stderr))) }
}

fn last_line(log: &str) -> String {
    log.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("FFmpeg stopped without saying why.").trim().to_string()
}

/// Ends the process with WSS, even if WSS crashes.
pub fn tie(child: &Child) {
    static JOB: OnceLock<Option<usize>> = OnceLock::new();
    let job = JOB.get_or_init(|| unsafe {
        let job = CreateJobObjectW(None, None).ok()?;
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(job, JobObjectExtendedLimitInformation, &info as *const _ as _, size_of_val(&info) as u32).ok()?;
        Some(job.0 as usize)
    });
    if let Some(job) = job {
        unsafe {
            let _ = AssignProcessToJobObject(HANDLE(*job as _), HANDLE(child.as_raw_handle()));
        }
    }
}

/// The encoders that work on this PC, best first: the graphics card's, then the processor's.
pub fn encoders() -> &'static [String] {
    static FOUND: OnceLock<Vec<String>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let names = ["nvenc", "amf", "qsv"].iter().flat_map(|hw| ["h264", "hevc", "av1"].map(|c| format!("{c}_{hw}")));
        let tries: Vec<_> = names
            .map(|n| {
                std::thread::spawn(move || {
                    let args = ["-f", "lavfi", "-i", "color=s=640x360", "-frames:v", "1", "-c:v", &n, "-f", "null", "-"].map(String::from);
                    run(&args, Path::new(".")).is_ok().then_some(n)
                })
            })
            .collect();
        let mut found: Vec<String> = tries.into_iter().filter_map(|t| t.join().ok().flatten()).collect();
        found.push("libx264".into());
        found
    })
}

fn pick<'a>(encoders: &'a [String], codec: &str) -> &'a str {
    encoders.iter().find(|e| e.starts_with(codec)).or(encoders.iter().find(|e| e.starts_with("h264"))).map_or("libx264", |e| e)
}

/// The part of the target to record, in pixels: left, top, width and height. Encoders need even sizes.
fn area(t: &Target, s: &Settings) -> [u32; 4] {
    let [x, y, w, h] = s.area.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    // Hardware encoders refuse very small pictures.
    let part = |at: f64, size: f64, of: u32, least: u32| {
        let size = ((size * of as f64).round() as u32).clamp(least.min(of), of) & !1;
        [((at * of as f64).round() as u32).min(of - size), size]
    };
    let ([x, w], [y, h]) = (part(x, w, t.width, 160), part(y, h, t.height, 128));
    [x, y, w, h]
}

/// Width and height of a picture made from `w`×`h`, `height` high (0 keeps the size). Never larger than the source, always even.
fn size(w: u32, h: u32, height: u32) -> (u32, u32) {
    if height == 0 || height >= h {
        return (w & !1, h & !1);
    }
    ((w * height / h) & !1, height)
}

/// What a recording shows.
pub struct View<'a> {
    pub target: &'a Target,
    pub settings: &'a Settings,
    /// Set for a stream: always as wide as services expect, and changeable while it runs.
    pub live: Option<Arc<Control>>,
}

impl View<'_> {
    pub fn size(&self) -> (u32, u32) {
        let height = self.settings.height;
        if self.live.is_some() {
            return (height * 16 / 9, height);
        }
        let [_, _, w, h] = area(self.target, self.settings);
        size(w, h, height)
    }

    /// Whether FFmpeg takes the picture straight from the screen. It can't for windows and a second graphics card's screens.
    fn direct(&self) -> bool {
        self.live.is_none() && matches!(self.target.source, Source::Screen { adapter: 0, .. })
    }

    /// The filters that make the picture, ending in [v]. `input` is the first one after the sound.
    /// Its times count from `t0` on the PC's clock, like the sound's.
    fn graph(&self, mut input: usize, gpu: bool, t0: f64) -> String {
        let s = self.settings;
        let (w, h) = self.size();
        let bt709 = "setparams=colorspace=bt709:range=tv:color_primaries=bt709:color_trc=bt709";
        let plain = !s.webcam.shown() && !s.logo.shown();
        let mut f = match self.target.source {
            Source::Screen { output, .. } if self.direct() => {
                let [x, y, aw, ah] = area(self.target, s);
                let f = format!("ddagrab=output_idx={output}:framerate={}:draw_mouse={}:offset_x={x}:offset_y={y}:video_size={aw}x{ah},setpts='PTS+if(eq(N,0),st(0,(time(0)-{t0:.6})/TB),ld(0))'", s.fps, s.cursor as u8);
                if gpu && plain && (w, h) == (aw, ah) {
                    // NVIDIA's encoder turns RGB into BT.601 but doesn't say so in the file; colours would shift.
                    f + ",setparams=colorspace=bt470bg:range=tv:color_primaries=bt709:color_trc=bt709"
                } else {
                    // shortcut: smaller pictures, overlays and other cards' encoders go through main memory, which costs some processor time; go direct once FFmpeg can do these on the card.
                    f + &format!(",hwdownload,format=bgra,scale={w}:{h}:flags=bilinear:out_color_matrix=bt709:out_range=tv,format=nv12,{bt709}")
                }
            }
            _ => {
                input += 1;
                format!("[{}:v]setpts='PTS-{t0:.6}/TB',{bt709}", input - 1)
            }
        };
        let mut n = 0;
        for (o, times) in [(&s.webcam, format!("setpts='PTS-{t0:.6}/TB',")), (&s.logo, String::new())] {
            if o.shown() {
                f += &format!("[b{n}];[{input}:v]{times}scale={}:-2:out_color_matrix=bt709:out_range=tv,format=yuva420p[o{n}];[b{n}][o{n}]overlay={}:eof_action=repeat,{bt709}", (w * o.size / 100) & !1, place(o, w));
                input += 1;
                n += 1;
            }
        }
        f + "[v]"
    }
}

/// Where an overlay goes, a little off the edge.
fn place(o: &Overlay, w: u32) -> String {
    let edge = w / 60;
    let x = if o.corner.ends_with('l') { format!("{edge}") } else { format!("W-w-{edge}") };
    let y = if o.corner.starts_with('t') { format!("{edge}") } else { format!("H-h-{edge}") };
    format!("{x}:{y}")
}

fn quality(encoder: &str, quality: &str) -> Vec<String> {
    let q = match quality {
        "small" => 30,
        "high" => 19,
        "best" => 14,
        _ => 24,
    } + if encoder.starts_with("av1") { 8 } else { 0 };
    let q = q.to_string();
    let args: &[&str] = match encoder.rsplit('_').next().unwrap_or_default() {
        "nvenc" => &["-preset", "p4", "-rc", "vbr", "-cq", &q, "-b:v", "0"],
        "amf" => &["-quality", "balanced", "-rc", "cqp", "-qp_i", &q, "-qp_p", &q],
        "qsv" => &["-global_quality", &q],
        _ => &["-preset", "veryfast", "-crf", &q],
    };
    args.iter().map(|a| a.to_string()).collect()
}

/// A steady data rate, which streaming services ask for.
fn steady(encoder: &str, kbps: u32) -> Vec<String> {
    let args: &[&str] = match encoder.rsplit('_').next().unwrap_or_default() {
        "nvenc" => &["-preset", "p5", "-rc", "cbr"],
        "amf" => &["-quality", "balanced", "-rc", "cbr"],
        "qsv" => &[],
        _ => &["-preset", "veryfast"],
    };
    let rate = |k: u32| format!("{k}k");
    let mut a: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    a.extend(["-b:v".into(), rate(kbps), "-maxrate".into(), rate(kbps), "-bufsize".into(), rate(kbps * 2)]);
    a
}

/// Mixes the sound inputs, and keeps each as a track of its own when `separate`.
fn sound(sources: &[usize], separate: bool, denoise: bool) -> (Option<String>, Vec<String>) {
    let name = |i: usize| if i == PC { "PC sound" } else { "Microphone" };
    let mut tracks = Vec::new();
    let mut graph = Vec::new();
    let own = sources.len() == 1 || separate;
    // The microphone is cleaned up once, for the mix and its own track.
    let mut mixed: Vec<String> = (0..sources.len()).map(|n| format!("[{n}:a]")).collect();
    let mut single: Vec<String> = (0..sources.len()).map(|n| format!("{n}:a")).collect();
    if let Some(n) = sources.iter().position(|&i| i == MIC).filter(|_| denoise) {
        let clean = format!("[{n}:a]highpass=f=80,afftdn=nr=20:nf=-40:tn=1");
        graph.push(if own && sources.len() > 1 { clean + ",asplit[mic][mic2]" } else { clean + "[mic]" });
        mixed[n] = "[mic]".into();
        single[n] = if sources.len() > 1 { "[mic2]" } else { "[mic]" }.into();
    }
    if sources.len() > 1 {
        graph.push(format!("{}amix=inputs={}:normalize=0,alimiter=level=0:latency=1[mix]", mixed.concat(), sources.len()));
        tracks.push(("[mix]".to_string(), "Everything"));
    }
    if own {
        tracks.extend(single.into_iter().zip(sources).map(|(map, &i)| (map, name(i))));
    }
    let mix = (!graph.is_empty()).then(|| graph.join(";"));
    let mut args = Vec::new();
    for (n, (map, title)) in tracks.into_iter().enumerate() {
        args.extend(["-map".into(), map]);
        args.extend([format!("-metadata:s:a:{n}"), format!("title={title}"), format!("-disposition:a:{n}"), if n == 0 { "default" } else { "0" }.into()]);
    }
    (mix, args)
}

/// Has everything but the last second on disk at any time.
const CRASH_SAFE: [&str; 4] = ["-cluster_time_limit", "1000", "-flush_packets", "1"];

pub enum Output<'a> {
    /// One file.
    File(&'a Path),
    /// A streaming server's address, at this many kilobits a second.
    Live(&'a str, u32),
    /// Short pieces in a folder, of which the last `secs` seconds are kept.
    Loop(&'a Path, u32),
}

/// Everything after the inputs.
pub fn video_args(v: &View, sources: &[usize], encoders: &[String], t0: f64, out: &Output) -> Vec<String> {
    let s = v.settings;
    // MPEG-TS, which the pieces of a replay use, can't hold AV1.
    let codec = if matches!(out, Output::Loop(..)) && s.codec == "av1" { "hevc" } else { &s.codec };
    let encoder = pick(encoders, codec);
    let (mix, audio) = sound(sources, s.separate_tracks, s.denoise);
    let graph = std::iter::once(v.graph(sources.len(), encoder.ends_with("nvenc"), t0)).chain(mix).collect::<Vec<_>>().join(";");
    let mut a: Vec<String> = vec!["-filter_complex".into(), graph, "-map".into(), "[v]".into()];
    a.extend(audio);
    a.extend(["-c:v".into(), encoder.into()]);
    a.extend(match out {
        Output::Live(_, kbps) => steady(encoder, *kbps),
        _ => quality(encoder, &s.quality),
    });
    a.extend(["-g".into(), (s.fps * 2).to_string()]);
    a.extend(["-fps_mode".into(), "cfr".into(), "-r".into(), s.fps.to_string()]);
    a.extend(["-c:a", "aac", "-b:a", "192k"].map(String::from));
    match out {
        Output::File(f) => {
            a.extend(CRASH_SAFE.map(String::from));
            a.push(f.to_string_lossy().into());
        }
        // shortcut: other programs can read the key off FFmpeg's command line; FFmpeg has no other way to take it.
        Output::Live(to, _) => a.extend(["-progress", "pipe:1", "-stats_period", "1", "-flvflags", "no_duration_filesize", "-f", "flv", to].map(String::from)),
        Output::Loop(dir, secs) => {
            a.extend(["-force_key_frames", "expr:gte(t,n_forced*2)", "-f", "segment", "-segment_time", "2", "-segment_format", "mpegts", "-segment_wrap"].map(String::from));
            a.push((secs / 2 + 12).to_string()); // the spare ones are safe from being overwritten while a replay is saved
            a.push(dir.join("%04d.ts").to_string_lossy().into());
        }
    }
    a
}

pub fn audio_args(sources: &[usize], denoise: bool, out: &Path) -> Vec<String> {
    let (mix, audio) = sound(sources, false, denoise);
    let mut a = Vec::new();
    if let Some(mix) = mix {
        a.extend(["-filter_complex".into(), mix]);
    }
    a.extend(audio);
    a.extend(["-c:a", "pcm_s16le"].map(String::from));
    a.extend(CRASH_SAFE.map(String::from));
    a.push(out.to_string_lossy().into());
    a
}

/// Which sources a recording takes: the asked ones this PC has.
pub fn sources(from: &str) -> Vec<usize> {
    [PC, MIC].into_iter().filter(|&i| from == "both" || (from == "pc") == (i == PC)).filter(|&i| crate::audio::has_device(i)).collect()
}

/// How a stream is doing.
#[derive(Clone, Copy, Default)]
pub struct Progress {
    pub kbps: u32,
    /// How much of the stream has been sent.
    pub sent: Duration,
}

/// Reads what `-progress` writes: blocks of key=value lines, about one a second.
fn follow(out: impl Read, to: &Mutex<Progress>) {
    use std::io::{BufRead, BufReader};
    let (mut bytes, mut before, mut at) = (0u64, 0u64, Instant::now());
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        let Some((key, value)) = line.split_once('=') else { continue };
        match key {
            "total_size" => bytes = value.trim().parse().unwrap_or(bytes),
            "out_time_us" => to.lock().unwrap().sent = Duration::from_micros(value.trim().parse().unwrap_or(0)),
            "progress" => {
                let secs = at.elapsed().as_secs_f64().max(0.001);
                to.lock().unwrap().kbps = (bytes.saturating_sub(before) as f64 * 8.0 / 1000.0 / secs) as u32;
                (before, at) = (bytes, Instant::now());
            }
            _ => {}
        }
    }
}

/// An FFmpeg that records, with the sound it's fed.
pub struct Recording {
    child: Child,
    hub: Arc<Hub>,
    feeds: Vec<(u64, String)>,
    /// Ends the threads that send pictures, and the pipes they send into.
    stop: Arc<AtomicBool>,
    eyes: Vec<String>,
    progress: Arc<Mutex<Progress>>,
    log: PathBuf,
    pub started: Instant,
}

impl Recording {
    /// `rest` gets the moment the recording's clock starts, in seconds since 1970.
    pub fn start(hub: &Arc<Hub>, sources: &[usize], view: Option<&View>, log: &Path, rest: impl FnOnce(f64) -> Vec<String>) -> Result<Recording, String> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = || format!(r"\\.\pipe\wss-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed));
        let control = view.and_then(|v| v.live.clone()).unwrap_or_default();
        let mut capture = None;
        if let Some(v) = view.filter(|v| !v.direct()) {
            let (w, h) = v.size();
            capture = Some((Capture::start(v.target.source, w, h, v.settings.cursor, v.settings.area)?, w, h, v.settings.fps));
        }
        let webcam = view.map(|v| &v.settings.webcam).filter(|o| o.shown()).map(|o| camera::open(&o.what)).transpose()?;
        let logo = view.map(|v| &v.settings.logo).filter(|o| o.shown());
        if logo.is_some_and(|o| !Path::new(&o.what).is_file()) {
            return Err("The image to show on top isn't there any more. Choose another, or turn it off.".into());
        }
        let started = Instant::now();
        let t0 = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs_f64();
        let mut c = command("ffmpeg")?;
        c.args(["-hide_banner", "-loglevel", "warning", "-nostats", "-y"]);
        let mut pipes = Vec::new();
        for &i in sources {
            let name = name();
            pipes.push((i, pipe(&name)?, name.clone()));
            c.args(["-thread_queue_size", "4096", "-probesize", "32", "-analyzeduration", "0", "-f", "f32le", "-ar", "48000", "-ch_layout", "stereo", "-i", &name]);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let mut eyes = Vec::new();
        if capture.is_some() || webcam.is_some() {
            c.arg("-copyts"); // their times are the PC's clock, and stay that way
        }
        let mut raw = |format: &str, w: u32, h: u32, fps: u32| {
            let name = name();
            c.args(["-f", "rawvideo", "-pix_fmt", format, "-video_size", &format!("{w}x{h}"), "-framerate", &fps.to_string(), "-use_wallclock_as_timestamps", "1", "-i", &name]);
            eyes.push(name.clone());
            pipe(&name)
        };
        if let Some((capture, w, h, fps)) = capture {
            let mut to = raw("nv12", w, h, fps)?;
            let (stop, control) = (stop.clone(), control.clone());
            std::thread::spawn(move || {
                if connected(&to) {
                    capture.send(&mut to, fps, stop, &control);
                }
            });
        }
        if let Some(webcam) = webcam {
            let mut to = raw("rgba", camera::W, camera::H, 30)?;
            let (stop, control) = (stop.clone(), control.clone());
            std::thread::spawn(move || {
                if connected(&to) {
                    webcam.send(&mut to, &stop, &control.cover);
                }
            });
        }
        if let Some(o) = logo {
            c.args(["-i", &o.what]);
        }
        if view.is_some_and(|v| v.live.is_some()) {
            c.stdout(Stdio::piped());
        }
        c.args(rest(t0)).stdin(Stdio::piped()).stderr(File::create(log).map_err(|e| format!("Couldn't write to {}: {e}", log.display()))?);
        c.creation_flags(NO_WINDOW | ABOVE_NORMAL);
        let mut child = c.spawn().map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
        tie(&child);
        let progress = Arc::new(Mutex::new(Progress::default()));
        if let Some(out) = child.stdout.take() {
            let to = progress.clone();
            std::thread::spawn(move || follow(out, &to));
        }
        let feeds = pipes
            .into_iter()
            .map(|(i, mut to, name)| {
                let (tx, rx) = mpsc::channel::<Vec<u8>>();
                std::thread::spawn(move || {
                    if !connected(&to) {
                        return;
                    }
                    while let Ok(bit) = rx.recv() {
                        if to.write_all(&bit).is_err() {
                            return;
                        }
                    }
                    let _ = to.sync_all(); // closing it would throw away what FFmpeg hasn't read yet
                });
                (hub.send(i, tx, started, control.cover.clone()), name)
            })
            .collect();
        Ok(Recording { child, hub: hub.clone(), feeds, stop, eyes, progress, log: log.into(), started })
    }

    pub fn progress(&self) -> Progress {
        *self.progress.lock().unwrap()
    }

    /// Whether FFmpeg ended by itself.
    pub fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    pub fn why(&self) -> String {
        last_line(&std::fs::read_to_string(&self.log).unwrap_or_default())
    }

    /// Lets FFmpeg finish its file. What it wrote stays usable even if it has to be killed.
    /// Sound alone ends by itself with its feeds, down to the last sample; a picture has to be told.
    pub fn stop(mut self, picture: bool) {
        if let (true, Some(to)) = (picture, self.child.stdin.as_mut()) {
            let _ = to.write_all(b"q");
        }
        self.unfeed();
        let since = Instant::now();
        while !self.ended() && since.elapsed() < Duration::from_secs(15) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // Drop kills what's left.
    }

    fn unfeed(&mut self) {
        self.stop.store(true, Relaxed);
        for name in self.eyes.drain(..) {
            let _ = File::open(name);
        }
        for (id, name) in self.feeds.drain(..) {
            self.hub.stop(id);
            let _ = File::open(name); // frees a thread FFmpeg never got back to
        }
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.unfeed();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Waits until FFmpeg opens its end.
fn connected(pipe: &File) -> bool {
    match unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) } {
        Ok(()) => true,
        Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(), // it was quicker than us
    }
}

/// A pipe only this PC can read, once.
fn pipe(name: &str) -> Result<File, String> {
    unsafe {
        let h = CreateNamedPipeW(&HSTRING::from(name), PIPE_ACCESS_OUTBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS, 1, 8 << 20, 0, 0, None);
        if h.is_invalid() {
            return Err(format!("Couldn't pass sound to FFmpeg: {}", windows::core::Error::from_win32()));
        }
        Ok(File::from_raw_handle(h.0))
    }
}

/// Small pictures of a target, one JPEG at a time, until `show` says no or it's dropped.
pub struct Preview(Child);

impl Preview {
    pub fn start(t: &Target, cursor: bool, show: impl Fn(Vec<u8>) -> bool + Send + 'static) -> Result<Preview, String> {
        let from = match t.source {
            Source::Screen { hmonitor, .. } => format!("hmonitor={hmonitor}"),
            Source::Window { hwnd } => format!("hwnd={hwnd}"),
        };
        let (w, h) = size(t.width, t.height, 540);
        let graph = format!("gfxcapture={from}:max_framerate=20:capture_cursor={}:width={w}:height={h}:resize_mode=scale_aspect,hwdownload,format=bgra,format=yuvj420p", cursor as u8);
        let mut c = command("ffmpeg")?;
        c.args(["-loglevel", "error", "-nostdin", "-filter_complex", &graph, "-fps_mode", "vfr", "-c:v", "mjpeg", "-q:v", "4", "-flush_packets", "1", "-f", "image2pipe", "-"]).stdout(Stdio::piped());
        let mut child = c.spawn().map_err(|e| format!("Couldn't start FFmpeg: {e}"))?;
        tie(&child);
        let mut out = child.stdout.take().ok_or("No preview")?;
        std::thread::spawn(move || {
            let (mut buf, mut bit) = (Vec::new(), vec![0; 1 << 16]);
            while let Ok(n @ 1..) = out.read(&mut bit) {
                buf.extend_from_slice(&bit[..n]);
                while let Some(jpeg) = next_jpeg(&mut buf) {
                    if !show(jpeg) {
                        return;
                    }
                }
            }
        });
        Ok(Preview(child))
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Takes the first whole JPEG off `buf`. Its end marker can't appear inside the picture data.
fn next_jpeg(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let end = buf.windows(2).position(|w| w == [0xFF, 0xD9])? + 2;
    let rest = buf.split_off(end);
    Some(std::mem::replace(buf, rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Target {
        Target { id: "m:0:0".into(), name: String::new(), width: 3840, height: 2160, source: Source::Screen { adapter: 0, output: 0, hmonitor: 7 }, primary: true }
    }

    #[test]
    fn takes_the_codec_asked_for_or_h264() {
        let have = ["h264_nvenc", "hevc_nvenc", "libx264"].map(String::from);
        assert_eq!(pick(&have, "hevc"), "hevc_nvenc");
        assert_eq!(pick(&have, "av1"), "h264_nvenc");
        assert_eq!(pick(&["libx264".into()], "hevc"), "libx264");
    }

    #[test]
    fn sizes_are_even_and_never_grow() {
        assert_eq!(size(3840, 2160, 1080), (1920, 1080));
        assert_eq!(size(1001, 701, 0), (1000, 700));
        assert_eq!(size(1001, 701, 1080), (1000, 700));
    }

    #[test]
    fn two_sources_make_a_mix_and_their_own_tracks() {
        let maps = |a: &[String]| a.iter().filter(|x| *x == "-map").count();
        assert_eq!(maps(&sound(&[PC, MIC], true, true).1), 3);
        assert_eq!(maps(&sound(&[PC, MIC], false, false).1), 1);
        let (mix, args) = sound(&[MIC], true, false);
        assert!(mix.is_none() && maps(&args) == 1 && args.contains(&"title=Microphone".to_string()));
        assert!(sound(&[], true, true).1.is_empty());
    }

    #[test]
    fn an_area_stays_inside_the_screen() {
        let at = |area| super::area(&screen(), &Settings { area, ..Default::default() });
        assert_eq!(at(None), [0, 0, 3840, 2160]);
        assert_eq!(at(Some([0.5, 0.5, 0.5, 0.5])), [1920, 1080, 1920, 1080]);
        assert_eq!(at(Some([0.999, 0.999, 0.001, 0.001])), [3680, 2032, 160, 128]);
    }

    #[test]
    fn overlays_use_the_inputs_after_the_sound() {
        let on = |what: &str| Overlay { on: true, what: what.into(), ..Default::default() };
        let (t, s) = (screen(), Settings { webcam: on("cam"), logo: on("x.png"), ..Default::default() });
        let g = View { target: &t, settings: &s, live: None }.graph(2, true, 0.0);
        assert!(g.contains("[2:v]setpts") && g.contains("[3:v]scale=768") && g.contains("hwdownload") && g.ends_with("[v]"), "{g}");
        let g = View { target: &t, settings: &s.for_stream(), live: Some(Default::default()) }.graph(2, true, 0.0);
        assert!(g.starts_with("[2:v]") && g.contains("[4:v]scale=384") && !g.contains("ddagrab"), "{g}");
    }

    #[test]
    fn follows_how_a_stream_is_doing() {
        let p = Mutex::new(Progress::default());
        follow("total_size=N/A\nout_time_us=N/A\nprogress=continue\ntotal_size=1000\nout_time_us=2500000\nprogress=end\n".as_bytes(), &p);
        assert_eq!(p.lock().unwrap().sent, Duration::from_millis(2500));
        assert!(p.lock().unwrap().kbps > 0);
    }

    #[test]
    fn cuts_the_stream_into_jpegs() {
        let mut buf = vec![0xFF, 0xD8, 1, 0xFF, 0xD9, 0xFF, 0xD8, 2];
        assert_eq!(next_jpeg(&mut buf).unwrap(), [0xFF, 0xD8, 1, 0xFF, 0xD9]);
        assert_eq!(next_jpeg(&mut buf), None);
        assert_eq!(buf, [0xFF, 0xD8, 2]);
    }
}
