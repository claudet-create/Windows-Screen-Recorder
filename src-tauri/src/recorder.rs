//! Recording, pausing, instant replay, and putting the files together.

use std::ffi::OsStr;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::audio::Hub;
use crate::capture::{Capture, Control};
use crate::ffmpeg::{self, Output, Recording, View};
use crate::settings::Settings;
use crate::{stream, targets};

/// Where unfinished recordings wait, inside the recordings folder.
const UNFINISHED: &str = ".wss-unfinished";

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Video,
    Audio,
}

/// Kept beside the parts, so a recording can be finished after a crash.
#[derive(Clone, Serialize, Deserialize)]
struct Job {
    kind: Kind,
    /// The file's name without its ending.
    name: String,
    ext: String,
}

struct Current {
    job: Job,
    dir: PathBuf,
    settings: Settings,
    sources: Vec<usize>,
    parts: usize,
    /// None while paused.
    run: Option<Recording>,
    before: Duration,
}

struct Replay {
    run: Recording,
    settings: Settings,
}

/// A stream to one service. Each has its own FFmpeg, so trouble with one leaves the others alone.
struct Live {
    id: String,
    settings: Settings,
    control: Arc<Control>,
    run: Option<Recording>,
    since: Instant,
    /// Tries since it last worked.
    tries: u32,
    next_try: Instant,
    worked: bool,
}

#[derive(Clone, Serialize)]
struct LiveState {
    id: String,
    /// connecting, live or reconnecting
    status: &'static str,
    kbps: u32,
    elapsed_ms: u64,
}

#[derive(Clone, Serialize)]
pub struct State {
    kind: Option<Kind>,
    paused: bool,
    elapsed_ms: u64,
    replay: bool,
    /// Files being put together.
    finishing: usize,
    live: Vec<LiveState>,
    /// Viewers see black and hear nothing.
    cover: bool,
}

impl State {
    pub fn recording(&self) -> bool {
        self.kind.is_some()
    }
}

pub enum Event {
    State,
    /// A file is ready.
    Saved(PathBuf),
    Error(String),
}

pub struct Recorder {
    pub hub: Arc<Hub>,
    data: PathBuf,
    current: Mutex<Option<Current>>,
    replay: Mutex<Option<Replay>>,
    finishing: AtomicUsize,
    live: Mutex<Vec<Live>>,
    cover: Arc<AtomicBool>,
    tell: Box<dyn Fn(Event) + Send + Sync>,
}

impl Recorder {
    /// `data` is WSS's own folder, for logs and the replay's pieces.
    pub fn new(data: &Path, tell: impl Fn(Event) + Send + Sync + 'static) -> Arc<Recorder> {
        let me = Arc::new(Recorder { hub: Hub::start(), data: data.into(), current: Mutex::default(), replay: Mutex::default(), finishing: AtomicUsize::new(0), live: Mutex::default(), cover: Arc::default(), tell: Box::new(tell) });
        let watch = Arc::downgrade(&me);
        std::thread::spawn(move || {
            for n in 0u32.. {
                let Some(me) = watch.upgrade() else { return };
                me.check();
                me.check_live(n % 4 == 0);
                drop(me);
                std::thread::sleep(Duration::from_millis(250));
            }
        });
        me
    }

    pub fn state(&self) -> State {
        let c = self.current.lock().unwrap();
        State {
            kind: c.as_ref().map(|c| c.job.kind),
            paused: c.as_ref().is_some_and(|c| c.run.is_none()),
            elapsed_ms: c.as_ref().map_or(0, |c| (c.before + c.run.as_ref().map_or(Duration::ZERO, |r| r.started.elapsed())).as_millis() as u64),
            replay: self.replay.lock().unwrap().is_some(),
            finishing: self.finishing.load(Relaxed),
            live: self.live.lock().unwrap().iter().map(Live::state).collect(),
            cover: self.cover.load(Relaxed),
        }
    }

    pub fn start(&self, kind: Kind, settings: Settings) -> Result<(), String> {
        let mut current = self.current.lock().unwrap();
        if current.is_some() {
            return Err("WSS is already recording.".into());
        }
        let sources = ffmpeg::sources(if kind == Kind::Video { "both" } else { &settings.audio_from });
        if kind == Kind::Audio && sources.is_empty() {
            return Err("Windows found nothing to record sound from. Plug in or turn on a device first.".into());
        }
        let ext = if kind == Kind::Video { &settings.container } else { &settings.audio_format };
        let job = Job { kind, name: format!("WSS {}", now()), ext: ext.clone() };
        let dir = free(&settings.folder.join(UNFINISHED), &job.name, "");
        let made = fs::create_dir_all(&dir).and_then(|_| fs::write(dir.join("job.json"), serde_json::to_vec(&job)?));
        made.map_err(|e| format!("Couldn't save in {}: {e}", settings.folder.display()))?;
        let mut c = Current { job, dir, settings, sources, parts: 0, run: None, before: Duration::ZERO };
        if let Err(e) = self.next_part(&mut c) {
            clear(&c.dir);
            return Err(e);
        }
        *current = Some(c);
        drop(current);
        (self.tell)(Event::State);
        Ok(())
    }

    fn next_part(&self, c: &mut Current) -> Result<(), String> {
        let file = c.dir.join(format!("{:03}.mkv", c.parts));
        let log = self.data.join("recording.log");
        let run = match c.job.kind {
            Kind::Audio => Recording::start(&self.hub, &c.sources, None, &log, |_| ffmpeg::audio_args(&c.sources, c.settings.denoise, &file))?,
            Kind::Video => {
                let t = targets::find(&c.settings.target)?;
                let encoders = ffmpeg::encoders();
                let view = View { target: &t, settings: &c.settings, live: None };
                Recording::start(&self.hub, &c.sources, Some(&view), &log, |t0| ffmpeg::video_args(&view, &c.sources, encoders, t0, &Output::File(&file)))?
            }
        };
        c.parts += 1;
        c.run = Some(run);
        Ok(())
    }

    pub fn pause(&self) -> Result<(), String> {
        let mut current = self.current.lock().unwrap();
        let c = current.as_mut().ok_or("Nothing is recording.")?;
        match c.run.take() {
            Some(run) => {
                c.before += run.started.elapsed();
                run.stop(c.job.kind == Kind::Video);
            }
            None => self.next_part(c)?,
        }
        drop(current);
        (self.tell)(Event::State);
        Ok(())
    }

    /// Ends the recording; its file is put together in the background.
    pub fn stop(self: &Arc<Self>) -> Result<(), String> {
        let c = self.current.lock().unwrap().take().ok_or("Nothing is recording.")?;
        self.finish(c);
        Ok(())
    }

    fn finish(self: &Arc<Self>, c: Current) {
        self.background(move || {
            if let Some(run) = c.run {
                run.stop(c.job.kind == Kind::Video);
            }
            assemble(&c.dir, &c.settings.folder)
        });
    }

    fn background(self: &Arc<Self>, work: impl FnOnce() -> Result<PathBuf, String> + Send + 'static) {
        self.finishing.fetch_add(1, Relaxed);
        (self.tell)(Event::State);
        let me = self.clone();
        std::thread::spawn(move || {
            let done = work();
            me.finishing.fetch_sub(1, Relaxed);
            (me.tell)(match done {
                Ok(file) => Event::Saved(file),
                Err(e) => Event::Error(e),
            });
            (me.tell)(Event::State);
        });
    }

    /// Finishes recordings a crash or power cut left behind.
    pub fn recover(self: &Arc<Self>, folder: &Path) {
        let Ok(left) = fs::read_dir(folder.join(UNFINISHED)) else { return };
        for dir in left.flatten().map(|d| d.path()).filter(|d| d.join("job.json").is_file()) {
            let folder = folder.to_path_buf();
            self.background(move || assemble(&dir, &folder));
        }
    }

    pub fn replay_on(&self, settings: Settings) -> Result<(), String> {
        let mut replay = self.replay.lock().unwrap();
        *replay = None;
        let done = self.start_replay(settings).map(|r| *replay = Some(r));
        drop(replay);
        (self.tell)(Event::State);
        done
    }

    fn start_replay(&self, settings: Settings) -> Result<Replay, String> {
        let dir = self.data.join("replay");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("Couldn't keep a replay: {e}"))?;
        let t = targets::find(&settings.target)?;
        let sources = ffmpeg::sources("both");
        let encoders = ffmpeg::encoders();
        let view = View { target: &t, settings: &settings, live: None };
        let run = Recording::start(&self.hub, &sources, Some(&view), &self.data.join("replay.log"), |t0| ffmpeg::video_args(&view, &sources, encoders, t0, &Output::Loop(&dir, settings.replay_secs)))?;
        Ok(Replay { run, settings })
    }

    pub fn replay_off(&self) {
        let was = self.replay.lock().unwrap().take();
        drop(was);
        let _ = fs::remove_dir_all(self.data.join("replay"));
        (self.tell)(Event::State);
    }

    /// Saves the last seconds, up to now.
    pub fn replay_save(self: &Arc<Self>) -> Result<(), String> {
        let settings = self.replay.lock().unwrap().as_ref().map(|r| r.settings.clone()).ok_or("Instant replay is off. Turn it on first.")?;
        let asked = SystemTime::now();
        let dir = self.data.join("replay");
        self.background(move || {
            // The piece being written now holds the last moment: wait until the next one begins.
            let since = Instant::now();
            let pieces = loop {
                let mut all = pieces(&dir);
                if all.len() > 1 && all[all.len() - 2].0 >= asked {
                    all.pop();
                    break all;
                }
                if since.elapsed() > Duration::from_secs(8) {
                    return Err("There's no replay to save yet. Try again in a few seconds.".into());
                }
                std::thread::sleep(Duration::from_millis(50));
            };
            let keep = settings.replay_secs.div_ceil(2) as usize;
            let pieces = &pieces[pieces.len().saturating_sub(keep)..];
            // Pieces of one MPEG-TS stream simply follow each other.
            let fail = |e: std::io::Error| format!("Couldn't save the replay: {e}");
            fs::create_dir_all(&settings.folder).map_err(fail)?;
            let joined = free(&dir, "joined", "tmp");
            let mut all = fs::File::create(&joined).map_err(fail)?;
            for (_, piece) in pieces {
                all.write_all(&fs::read(piece).map_err(fail)?).map_err(fail)?;
            }
            drop(all);
            let out = free(&settings.folder, &format!("WSS Replay {}", now()), &settings.container);
            let done = remux(&["-i".into(), text(&joined)], &out, &dir);
            let _ = fs::remove_file(&joined);
            done.map(|_| out)
        });
        Ok(())
    }

    /// Notices an FFmpeg that ended by itself: a window that closed, a full disk, a changed screen.
    fn check(self: &Arc<Self>) {
        let mut current = self.current.lock().unwrap();
        if current.as_mut().is_some_and(|c| c.run.as_mut().is_some_and(|r| r.ended() || c.job.kind == Kind::Video && targets::closed(&c.settings.target))) {
            let c = current.take().unwrap();
            drop(current);
            // The window closing is a normal end.
            if !targets::closed(&c.settings.target) {
                let why = c.run.as_ref().map(|r| r.why()).unwrap_or_default();
                (self.tell)(Event::Error(format!("The recording stopped by itself. This happens when the screen's resolution changes or the disk is full. WSS keeps what it has. ({why})")));
            }
            self.finish(c);
        } else {
            drop(current);
        }
        let mut replay = self.replay.lock().unwrap();
        if replay.as_mut().is_some_and(|r| r.run.ended() || targets::closed(&r.settings.target)) {
            let r = replay.take().unwrap();
            let why = r.run.why();
            // A game that changes the resolution ends it too; start again unless it can't even begin.
            let again = if r.run.started.elapsed() > Duration::from_secs(10) { self.start_replay(r.settings).ok() } else { None };
            let failed = again.is_none();
            *replay = again;
            drop(replay);
            if failed {
                (self.tell)(Event::Error(format!("Instant replay turned off, because the screen or window couldn't be recorded any more. ({why})")));
            }
            (self.tell)(Event::State);
        }
    }

    /// Goes live on every service that's turned on. Nothing starts unless all of them can.
    pub fn live_start(&self, s: &Settings) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        if !live.is_empty() {
            return Err("You're already live.".into());
        }
        if s.services.is_empty() {
            return Err("Turn on a service to stream to first.".into());
        }
        self.cover.store(false, Relaxed);
        for id in &s.services {
            let now = Instant::now();
            let mut l = Live { id: id.clone(), settings: s.for_stream(), control: Arc::new(Control { cover: self.cover.clone(), ..Default::default() }), run: None, since: now, tries: 0, next_try: now, worked: false };
            if let Err(e) = self.connect(&mut l) {
                live.clear();
                return Err(e);
            }
            live.push(l);
        }
        drop(live);
        (self.tell)(Event::State);
        Ok(())
    }

    fn connect(&self, l: &mut Live) -> Result<(), String> {
        let key = stream::key(&l.id).ok_or(format!("Add your stream key for {} first.", name(&l.id)))?;
        let to = stream::address(&l.id, &l.settings.custom_server, &key)?;
        let t = targets::find(&l.settings.target)?;
        let sources = ffmpeg::sources("both");
        let view = View { target: &t, settings: &l.settings, live: Some(l.control.clone()) };
        let out = Output::Live(&to, l.settings.stream_kbps);
        let encoders = ffmpeg::encoders(); // slow the first time, so before the clock starts
        l.run = Some(Recording::start(&self.hub, &sources, Some(&view), &self.live_log(&l.id), |t0| ffmpeg::video_args(&view, &sources, encoders, t0, &out))?);
        Ok(())
    }

    fn live_log(&self, id: &str) -> PathBuf {
        self.data.join(format!("stream-{id}.log"))
    }

    pub fn live_stop(&self) {
        let all = std::mem::take(&mut *self.live.lock().unwrap());
        std::thread::scope(|s| {
            for l in all {
                s.spawn(move || {
                    if let Some(run) = l.run {
                        run.stop(true);
                    }
                    let _ = fs::remove_file(self.live_log(&l.id)); // FFmpeg may have written the key in there
                });
            }
        });
        self.cover.store(false, Relaxed);
        (self.tell)(Event::State);
    }

    /// Shows viewers another screen, window or area without a break.
    pub fn live_switch(&self, s: &Settings) -> Result<(), String> {
        let mut live = self.live.lock().unwrap();
        for l in live.iter_mut() {
            let t = targets::find(&s.target)?;
            let new = Settings { target: s.target.clone(), area: s.area, ..l.settings.clone() };
            let (w, h) = View { target: &t, settings: &new, live: Some(l.control.clone()) }.size();
            *l.control.next.lock().unwrap() = Some(Capture::start(t.source, w, h, new.cursor, new.area)?);
            l.settings = new;
        }
        Ok(())
    }

    /// Hides the picture and sound from viewers, or shows them again.
    pub fn live_cover(&self) -> Result<(), String> {
        if self.live.lock().unwrap().is_empty() {
            return Err("You're not live, so there's nothing to hide.".into());
        }
        self.cover.fetch_xor(true, Relaxed);
        (self.tell)(Event::State);
        Ok(())
    }

    /// Connects again after a break, for a few minutes.
    fn check_live(&self, tell: bool) {
        let mut live = self.live.lock().unwrap();
        if live.is_empty() {
            return;
        }
        let mut lost = Vec::new();
        live.retain_mut(|l| {
            if let Some(run) = &mut l.run {
                let sent = run.progress().sent;
                if sent > Duration::from_secs(10) {
                    (l.worked, l.tries) = (true, 0);
                }
                // Too far behind to catch up: a fresh start beats a picture from half a minute ago.
                let stuck = run.started.elapsed() > sent + Duration::from_secs(20);
                if !run.ended() && !stuck {
                    return true;
                }
            } else if Instant::now() < l.next_try {
                return true;
            }
            let mut why = l.run.take().map(|run| run.why());
            if why.is_none() {
                match self.connect(l) {
                    Ok(()) => return true,
                    Err(e) => why = Some(e),
                }
            }
            l.tries += 1;
            // A wrong key never works; a lost connection usually comes back.
            if l.tries < if l.worked { 12 } else { 3 } {
                l.next_try = Instant::now() + Duration::from_secs((1 << l.tries.min(5)).min(30));
                return true;
            }
            let key = stream::key(&l.id).unwrap_or_default();
            let why = hide(&why.unwrap_or_default(), &key);
            let hint = if l.worked { "The connection was lost." } else { "Check the stream key, and that streaming is allowed on your account." };
            lost.push(format!("The stream to {} ended. {hint} ({why})", name(&l.id)));
            let _ = fs::remove_file(self.live_log(&l.id));
            false
        });
        drop(live);
        let any = !lost.is_empty();
        for e in lost {
            (self.tell)(Event::Error(e));
        }
        if tell || any {
            (self.tell)(Event::State);
        }
    }

    /// Before WSS closes.
    pub fn shut_down(self: &Arc<Self>) {
        self.live_stop();
        let _ = self.stop();
        self.replay_off();
        while self.finishing.load(Relaxed) > 0 {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Live {
    fn state(&self) -> LiveState {
        let p = self.run.as_ref().map(|r| r.progress()).unwrap_or_default();
        let status = match self.run {
            Some(_) if p.sent > Duration::ZERO => "live",
            Some(_) if self.tries == 0 && !self.worked => "connecting",
            _ => "reconnecting",
        };
        LiveState { id: self.id.clone(), status, kbps: p.kbps, elapsed_ms: self.since.elapsed().as_millis() as u64 }
    }
}

fn name(id: &str) -> &str {
    match id {
        "twitch" => "Twitch",
        "youtube" => "YouTube",
        "facebook" => "Facebook",
        _ => "your other service",
    }
}

/// Takes a stream key out of a message.
fn hide(text: &str, key: &str) -> String {
    if key.is_empty() { text.into() } else { text.replace(key, "•••") }
}

/// The replay's pieces with when they were last written, oldest first.
fn pieces(dir: &Path) -> Vec<(SystemTime, PathBuf)> {
    let mut all: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|f| f.path().extension() == Some(OsStr::new("ts")))
        // Asked from the file itself: Windows' folder lists are late for files being written.
        .filter_map(|f| Some((fs::metadata(f.path()).ok()?.modified().ok()?, f.path())))
        .collect();
    all.sort();
    all
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into()
}

/// Copies every track into a new file. Nothing half-done is left behind.
fn remux(input: &[String], out: &Path, dir: &Path) -> Result<(), String> {
    let mut a = input.to_vec();
    a.extend(["-map", "0", "-c", "copy"].map(String::from));
    if out.extension() == Some(OsStr::new("mp4")) {
        a.extend(["-movflags", "+faststart"].map(String::from));
    }
    a.push(text(out));
    ffmpeg::run(&a, dir).inspect_err(|_| drop(fs::remove_file(out)))
}

/// Turns a recording's parts into its file, and only then removes them.
fn assemble(dir: &Path, folder: &Path) -> Result<PathBuf, String> {
    let job: Job = fs::read(dir.join("job.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or_else(|| format!("WSS can't tell what's in {}.", dir.display()))?;
    // Job files are read back from disk: a name must stay a name.
    if job.name.contains(['/', '\\', ':']) || !["mkv", "mp4", "wav", "flac", "mp3"].contains(&job.ext.as_str()) {
        return Err(format!("WSS can't tell what's in {}.", dir.display()));
    }
    let mut parts: Vec<PathBuf> = fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().filter(|f| f.path().extension() == Some(OsStr::new("mkv")) && f.metadata().is_ok_and(|m| m.len() > 0)).map(|f| f.path()).collect();
    parts.sort();
    if parts.is_empty() {
        clear(dir);
        return Err("Nothing was recorded.".into());
    }
    let list: String = parts.iter().map(|p| format!("file '{}'\n", p.file_name().unwrap().to_string_lossy())).collect();
    fs::write(dir.join("parts.txt"), list).map_err(|e| format!("Couldn't finish the recording: {e}. Its parts are in {}.", dir.display()))?;
    let input = ["-f", "concat", "-i", "parts.txt"].map(String::from);
    let out = free(folder, &job.name, &job.ext);
    let done = match job.kind {
        // Kept whole by FFmpeg already; copying it again would only take time.
        Kind::Video if job.ext == "mkv" && parts.len() == 1 => fs::rename(&parts[0], &out).map_err(|e| e.to_string()),
        Kind::Video => remux(&input, &out, dir),
        Kind::Audio => {
            let mut a = input.to_vec();
            a.extend(match job.ext.as_str() {
                "mp3" => vec!["-c:a", "libmp3lame", "-b:a", "320k"],
                "flac" => vec!["-c:a", "flac"],
                _ => vec!["-c:a", "pcm_s16le", "-rf64", "auto"],
            }.into_iter().map(String::from));
            a.push(text(&out));
            ffmpeg::run(&a, dir).inspect_err(|_| drop(fs::remove_file(&out)))
        }
    };
    match done {
        Ok(()) => {
            clear(dir);
            Ok(out)
        }
        // An MP4 needs room for a second copy. The MKV it comes from is just as good.
        Err(_) if parts.len() == 1 => {
            let out = free(folder, &job.name, "mkv");
            fs::rename(&parts[0], &out).map_err(|e| format!("Couldn't finish the recording: {e}. Its parts are in {}.", dir.display()))?;
            clear(dir);
            Ok(out)
        }
        Err(e) => Err(format!("Couldn't finish the recording: {e}. Its parts are in {}; WSS tries again when it opens.", dir.display())),
    }
}

/// Removes a finished recording's folder, and the one around it when it's the last.
fn clear(dir: &Path) {
    let _ = fs::remove_dir_all(dir);
    if let Some(p) = dir.parent() {
        let _ = fs::remove_dir(p); // only works when it's empty
    }
}

/// A path nothing has yet.
pub fn free(dir: &Path, name: &str, ext: &str) -> PathBuf {
    let dot = if ext.is_empty() { "" } else { "." };
    (1..).map(|n| dir.join(if n == 1 { format!("{name}{dot}{ext}") } else { format!("{name} ({n}){dot}{ext}") })).find(|p| !p.exists()).unwrap()
}

fn now() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{}-{:02}-{:02} {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_overwrites_and_leaves_no_empty_folders() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a.mp4"), "").unwrap();
        assert_eq!(free(d.path(), "a", "mp4"), d.path().join("a (2).mp4"));
        let dir = d.path().join(UNFINISHED).join("x");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("job.json"), r#"{"kind":"video","name":"x","ext":"mp4"}"#).unwrap();
        assert!(assemble(&dir, d.path()).is_err());
        assert!(!d.path().join(UNFINISHED).exists());
    }

    #[test]
    fn messages_never_show_the_key() {
        assert_eq!(hide("Error opening rtmp://x/app/s3cret: refused", "s3cret"), "Error opening rtmp://x/app/•••: refused");
    }

    #[test]
    fn a_job_file_cant_point_outside_the_folder() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("job.json"), r#"{"kind":"video","name":"..\\x","ext":"mp4"}"#).unwrap();
        fs::write(d.path().join("000.mkv"), "x").unwrap();
        assert!(assemble(d.path(), d.path()).is_err());
        assert!(d.path().join("000.mkv").exists());
    }
}
