pub mod audio;
pub mod camera;
pub mod capture;
pub mod ffmpeg;
pub mod library;
mod look;
pub mod recorder;
pub mod settings;
pub mod stream;
pub mod targets;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

use crate::recorder::{Event, Kind, Recorder};
use crate::settings::Settings;

static BACKDROP: OnceLock<look::Backdrop> = OnceLock::new();

struct App {
    recorder: Arc<Recorder>,
    settings: Mutex<Settings>,
    file: PathBuf,
    preview: Mutex<Option<ffmpeg::Preview>>,
    /// Counts up whenever the webcam's preview has to end.
    webcam: Arc<AtomicU32>,
    metering: AtomicBool,
}

impl App {
    fn settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }
}

type Done<T = ()> = Result<T, String>;

#[derive(Clone, Serialize)]
struct Note {
    text: String,
    error: bool,
}

/// Shows a message in WSS, and from Windows too when something else is in front.
fn note(app: &AppHandle, text: String, error: bool) {
    let away = app.get_webview_window("main").is_none_or(|w| !w.is_focused().unwrap_or(false));
    if away && app.state::<App>().settings().notifications {
        let _ = app.notification().builder().title("WSS").body(&text).show();
    }
    let _ = app.emit("note", Note { text, error });
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window("main")
}

/// Puts settings to work that aren't just read when a recording starts.
fn apply(app: &AppHandle, s: &Settings) {
    let hub = &app.state::<App>().recorder.hub;
    hub.apply(audio::PC, &s.pc);
    hub.apply(audio::MIC, &s.mic);
    if let Some(w) = window(app) {
        let _ = w.set_content_protected(s.hide_self);
    }
    // What the page may show: recordings being trimmed, and the image on top.
    let _ = app.asset_protocol_scope().allow_directory(&s.folder, false);
    if !s.logo.what.is_empty() {
        let _ = app.asset_protocol_scope().allow_file(&s.logo.what);
    }
}

#[derive(Clone, Copy)]
enum Action {
    Record,
    Pause,
    Replay,
    Mute,
    Cover,
}

/// Registers the shortcuts. The error names the ones that can't be used.
fn bind(app: &AppHandle, keys: &settings::Shortcuts) -> Done {
    let all = app.global_shortcut();
    let _ = all.unregister_all();
    let mut failed = Vec::new();
    for (key, action) in [(&keys.record, Action::Record), (&keys.pause, Action::Pause), (&keys.replay, Action::Replay), (&keys.mute, Action::Mute), (&keys.cover, Action::Cover)] {
        if key.is_empty() {
            continue;
        }
        let done = all.on_shortcut(key.as_str(), move |app, _, e| {
            if e.state == ShortcutState::Pressed {
                let app = app.clone();
                std::thread::spawn(move || {
                    if let Err(e) = act(&app, action) {
                        note(&app, e, true);
                    }
                });
            }
        });
        if done.is_err() {
            failed.push(key.as_str());
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("Another program already uses {}. Choose something else in Settings.", failed.join(" and "))) }
}

fn act(app: &AppHandle, action: Action) -> Done {
    let me = app.state::<App>();
    let s = me.settings();
    match action {
        Action::Record if me.recorder.state().recording() => me.recorder.stop(),
        Action::Record => me.recorder.start(Kind::Video, s),
        Action::Pause => me.recorder.pause(),
        Action::Replay => me.recorder.replay_save(),
        Action::Cover => me.recorder.live_cover(),
        Action::Mute => {
            let mut s = me.settings.lock().unwrap();
            s.mic.muted = !s.mic.muted;
            me.recorder.hub.apply(audio::MIC, &s.mic);
            settings::save(&me.file, &s)?;
            let _ = app.emit("settings", s.clone());
            Ok(())
        }
    }
}

#[tauri::command]
fn get_accent_color() -> String {
    look::system_accent().unwrap_or_else(|| "#0067C0".to_string())
}

#[tauri::command]
fn get_backdrop() -> &'static str {
    BACKDROP.get().copied().unwrap_or(look::Backdrop::Solid).as_str()
}

#[tauri::command]
fn settings_get(app: State<App>) -> Settings {
    app.settings()
}

#[tauri::command(async)]
fn settings_set(handle: AppHandle, app: State<App>, settings: Settings) -> Done {
    settings.check()?;
    settings::save(&app.file, &settings)?;
    let old = std::mem::replace(&mut *app.settings.lock().unwrap(), settings.clone());
    apply(&handle, &settings);
    // What a running replay was started with.
    let recipe = |s: &Settings| {
        let (codec, quality, target) = (s.codec.clone(), s.quality.clone(), s.target.clone());
        let picture = (s.area.map(|a| a.map(f64::to_bits)), s.webcam.clone(), s.logo.clone(), s.denoise);
        (picture, s.replay_on, s.replay_secs, s.fps, s.height, s.cursor, s.separate_tracks, codec, quality, target, s.container.clone(), s.folder.clone())
    };
    let keys = if old.shortcuts != settings.shortcuts { bind(&handle, &settings.shortcuts) } else { Ok(()) };
    if (&old.target, old.area) != (&settings.target, settings.area) {
        app.recorder.live_switch(&settings)?;
    }
    if recipe(&old) != recipe(&settings) {
        if settings.replay_on {
            app.recorder.replay_on(settings)?;
        } else if old.replay_on {
            app.recorder.replay_off();
        }
    }
    keys
}

/// Shortcuts are off while a new one is being typed.
#[tauri::command(async)]
fn shortcuts_pause(handle: AppHandle, app: State<App>, paused: bool) -> Done {
    if paused { handle.global_shortcut().unregister_all().map_err(|e| e.to_string()) } else { bind(&handle, &app.settings().shortcuts) }
}

#[tauri::command(async)]
fn targets_list() -> Vec<targets::Target> {
    targets::list()
}

#[tauri::command(async)]
fn devices() -> [Vec<audio::Device>; 2] {
    [audio::devices(audio::PC), audio::devices(audio::MIC)]
}

/// The encoders on this PC; an error says FFmpeg is missing.
#[tauri::command(async)]
fn encoders() -> Done<Vec<String>> {
    ffmpeg::command("ffmpeg")?;
    Ok(ffmpeg::encoders().to_vec())
}

#[tauri::command(async)]
fn state(app: State<App>) -> recorder::State {
    app.recorder.state()
}

#[tauri::command(async)]
fn record_start(app: State<App>, kind: Kind) -> Done {
    app.recorder.start(kind, app.settings())
}

#[tauri::command(async)]
fn record_pause(app: State<App>) -> Done {
    app.recorder.pause()
}

#[tauri::command(async)]
fn record_stop(app: State<App>) -> Done {
    app.recorder.stop()
}

#[tauri::command(async)]
fn replay_save(app: State<App>) -> Done {
    app.recorder.replay_save()
}

#[tauri::command(async)]
fn live_start(app: State<App>) -> Done {
    app.recorder.live_start(&app.settings())
}

#[tauri::command(async)]
fn live_stop(app: State<App>) {
    app.recorder.live_stop();
}

#[tauri::command(async)]
fn live_cover(app: State<App>) -> Done {
    app.recorder.live_cover()
}

/// The services that have a key. The page never gets the keys themselves back.
#[tauri::command(async)]
fn stream_keys() -> Vec<&'static str> {
    stream::SERVICES.into_iter().filter(|id| stream::key(id).is_some()).collect()
}

#[tauri::command(async)]
fn stream_key_set(id: String, key: String) -> Done {
    stream::set_key(&id, &key)
}

#[tauri::command(async)]
fn cameras() -> Vec<String> {
    camera::list()
}

#[tauri::command]
fn webcam_preview_stop(app: State<App>) {
    app.webcam.fetch_add(1, Relaxed);
}

/// Sends the webcam's pictures as RGBA until it's stopped or started again.
#[tauri::command(async)]
fn webcam_preview(app: State<App>, frames: Channel<InvokeResponseBody>) -> Done {
    let mine = app.webcam.fetch_add(1, Relaxed) + 1;
    let (now, camera) = (app.webcam.clone(), camera::open(&app.settings().webcam.what)?);
    std::thread::spawn(move || {
        while now.load(Relaxed) == mine && frames.send(InvokeResponseBody::Raw(camera.picture())).is_ok() {
            std::thread::sleep(Duration::from_millis(66));
        }
    });
    Ok(())
}

#[tauri::command]
fn meter(app: State<App>, on: bool) {
    app.metering.store(on, Relaxed);
    app.recorder.hub.meter(on);
}

#[tauri::command(async)]
fn preview_start(app: State<App>, frames: Channel<InvokeResponseBody>) -> Done {
    let s = app.settings();
    let mut now = app.preview.lock().unwrap();
    *now = None;
    let t = targets::find(&s.target)?;
    *now = Some(ffmpeg::Preview::start(&t, s.cursor, move |jpeg| frames.send(InvokeResponseBody::Raw(jpeg)).is_ok())?);
    Ok(())
}

#[tauri::command(async)]
fn preview_stop(app: State<App>) {
    *app.preview.lock().unwrap() = None;
}

#[tauri::command(async)]
fn recordings(app: State<App>) -> Vec<library::Item> {
    library::list(&app.settings().folder)
}

#[tauri::command(async)]
fn recording_length(app: State<App>, name: String) -> Done<f64> {
    library::length(&app.settings().folder, &name)
}

#[tauri::command(async)]
fn recording_rename(app: State<App>, name: String, to: String) -> Done {
    library::rename(&app.settings().folder, &name, &to)
}

#[tauri::command(async)]
fn recording_delete(app: State<App>, name: String) -> Done {
    library::delete(&app.settings().folder, &name)
}

#[tauri::command(async)]
fn recording_trim(app: State<App>, name: String, from: f64, to: f64) -> Done {
    library::trim(&app.settings().folder, &name, from, to).map(|_| ())
}

#[tauri::command(async)]
fn recording_open(handle: AppHandle, app: State<App>, name: String) -> Done {
    let p = library::path(&app.settings().folder, &name)?;
    handle.opener().open_path(p.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

/// Shows a recording in Explorer, or the folder when no name is given.
#[tauri::command(async)]
fn recording_show(handle: AppHandle, app: State<App>, name: Option<String>) -> Done {
    let folder = app.settings().folder;
    match name {
        Some(n) => handle.opener().reveal_item_in_dir(library::path(&folder, &n)?),
        None => {
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            handle.opener().open_path(folder.to_string_lossy(), None::<&str>)
        }
    }
    .map_err(|e| e.to_string())
}

fn set_up(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let _ = BACKDROP.set(look::apply_backdrop(&window(&handle).ok_or("no window")?));
    let data = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA isn't set")?).join("WSS");
    std::fs::create_dir_all(&data)?;
    let file = data.join("settings.json");
    let s = settings::load(&file);
    let tell = handle.clone();
    let recorder = Recorder::new(&data, move |e| match e {
        Event::State => {
            let _ = tell.emit("state", tell.state::<App>().recorder.state());
        }
        Event::Saved(f) => {
            note(&tell, format!("Saved {}", f.file_name().unwrap_or_default().to_string_lossy()), false);
            let _ = tell.emit("saved", ());
        }
        Event::Error(e) => note(&tell, e, true),
    });
    app.manage(App { recorder: recorder.clone(), settings: Mutex::new(s.clone()), file, preview: Mutex::default(), webcam: Arc::default(), metering: AtomicBool::new(false) });
    apply(&handle, &s);
    std::thread::spawn(move || {
        recorder.recover(&s.folder);
        if let Err(e) = bind(&handle, &s.shortcuts) {
            note(&handle, e, true);
        }
        ffmpeg::encoders();
        if s.replay_on {
            if let Err(e) = recorder.replay_on(s) {
                note(&handle, e, true);
            }
        }
        loop {
            std::thread::sleep(Duration::from_millis(50));
            if handle.state::<App>().metering.load(Relaxed) {
                let _ = handle.emit("levels", recorder.hub.levels());
            }
        }
    });
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        // First, per the plugin docs. A second WSS would fight over the unfinished recordings.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(w) = window(app) {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(set_up)
        .on_window_event(|window, event| {
            // Closing finishes the recording first; the window is out of the way meanwhile.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
                let app = window.app_handle().clone();
                std::thread::spawn(move || {
                    *app.state::<App>().preview.lock().unwrap() = None;
                    app.state::<App>().recorder.shut_down();
                    app.exit(0);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_accent_color,
            get_backdrop,
            settings_get,
            settings_set,
            shortcuts_pause,
            targets_list,
            devices,
            encoders,
            state,
            record_start,
            record_pause,
            record_stop,
            replay_save,
            live_start,
            live_stop,
            live_cover,
            stream_keys,
            stream_key_set,
            cameras,
            webcam_preview,
            webcam_preview_stop,
            recording_trim,
            meter,
            preview_start,
            preview_stop,
            recordings,
            recording_length,
            recording_rename,
            recording_delete,
            recording_open,
            recording_show,
        ])
        .run(tauri::generate_context!())
        .expect("error while running WSS");
}
