use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Source {
    /// Windows' id of the device; empty follows the default one.
    pub device: String,
    /// 0 to 200 percent.
    pub volume: u32,
    pub muted: bool,
}

impl Default for Source {
    fn default() -> Self {
        Self { device: String::new(), volume: 100, muted: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Shortcuts {
    pub record: String,
    pub pause: String,
    pub replay: String,
    pub mute: String,
    pub cover: String,
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self { record: "Ctrl+Alt+R".into(), pause: "Ctrl+Alt+E".into(), replay: "Ctrl+Alt+S".into(), mute: "Ctrl+Alt+M".into(), cover: "Ctrl+Alt+H".into() }
    }
}

/// Something on top of the picture.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Overlay {
    pub on: bool,
    /// The camera's name, or the image's path.
    pub what: String,
    /// tl, tr, bl or br
    pub corner: String,
    /// Percent of the picture's width.
    pub size: u32,
}

impl Default for Overlay {
    fn default() -> Self {
        Self { on: false, what: String::new(), corner: "br".into(), size: 20 }
    }
}

impl Overlay {
    pub fn shown(&self) -> bool {
        self.on && !self.what.is_empty()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub theme: String,
    pub animations: bool,
    pub smooth_scrolling: bool,
    pub notifications: bool,
    pub folder: PathBuf,
    pub target: String,
    pub fps: u32,
    /// small, good, high or best
    pub quality: String,
    /// h264, hevc or av1
    pub codec: String,
    /// Height of the picture; 0 keeps the source's.
    pub height: u32,
    /// mkv or mp4
    pub container: String,
    pub cursor: bool,
    /// Keeps WSS's own window out of recordings.
    pub hide_self: bool,
    pub separate_tracks: bool,
    pub pc: Source,
    pub mic: Source,
    /// both, pc or mic
    pub audio_from: String,
    /// wav, flac or mp3
    pub audio_format: String,
    pub replay_on: bool,
    pub replay_secs: u32,
    /// The part of the target to record: left, top, width and height, each 0 to 1.
    pub area: Option<[f64; 4]>,
    pub webcam: Overlay,
    pub logo: Overlay,
    /// Takes steady noise out of the microphone.
    pub denoise: bool,
    /// Seconds before a recording started in the window begins.
    pub countdown: u32,
    /// The services to stream to.
    pub services: Vec<String>,
    pub custom_server: String,
    pub stream_height: u32,
    pub stream_fps: u32,
    pub stream_kbps: u32,
    pub shortcuts: Shortcuts,
}

impl Default for Settings {
    fn default() -> Self {
        let videos = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Videos");
        Self {
            theme: "system".into(),
            animations: true,
            smooth_scrolling: true,
            notifications: true,
            folder: videos.join("WSS"),
            target: String::new(),
            fps: 60,
            quality: "good".into(),
            codec: "h264".into(),
            height: 0,
            container: "mp4".into(),
            cursor: true,
            hide_self: true,
            separate_tracks: true,
            pc: Source::default(),
            mic: Source::default(),
            audio_from: "both".into(),
            audio_format: "wav".into(),
            replay_on: false,
            replay_secs: 60,
            area: None,
            webcam: Overlay::default(),
            logo: Overlay { corner: "tl".into(), size: 10, ..Default::default() },
            denoise: false,
            countdown: 0,
            services: vec![],
            custom_server: String::new(),
            stream_height: 1080,
            stream_fps: 60,
            stream_kbps: 6000,
            shortcuts: Shortcuts::default(),
        }
    }
}

impl Settings {
    /// The same, for a stream.
    pub fn for_stream(&self) -> Settings {
        Settings { fps: self.stream_fps, height: self.stream_height, codec: "h264".into(), separate_tracks: false, ..self.clone() }
    }

    /// Values end up in FFmpeg's arguments and in file names, so only known ones get through.
    pub fn check(&self) -> Result<(), String> {
        let overlay = |o: &Overlay| ["tl", "tr", "bl", "br"].contains(&o.corner.as_str()) && (5..=50).contains(&o.size);
        let area = |[x, y, w, h]: [f64; 4]| x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0 && x + w <= 1.0001 && y + h <= 1.0001;
        let ok = [30, 60, 120].contains(&self.fps)
            && ["small", "good", "high", "best"].contains(&self.quality.as_str())
            && ["h264", "hevc", "av1"].contains(&self.codec.as_str())
            && [0, 720, 1080, 1440].contains(&self.height)
            && ["mkv", "mp4"].contains(&self.container.as_str())
            && ["both", "pc", "mic"].contains(&self.audio_from.as_str())
            && ["wav", "flac", "mp3"].contains(&self.audio_format.as_str())
            && (10..=600).contains(&self.replay_secs)
            && self.pc.volume <= 200
            && self.mic.volume <= 200
            && self.area.is_none_or(area)
            && overlay(&self.webcam)
            && overlay(&self.logo)
            && self.countdown <= 10
            && self.services.iter().all(|s| crate::stream::SERVICES.contains(&s.as_str()))
            && [720, 1080, 1440].contains(&self.stream_height)
            && [30, 60].contains(&self.stream_fps)
            && (500..=51_000).contains(&self.stream_kbps);
        if !ok {
            return Err("One of the settings has a value WSS doesn't know.".into());
        }
        if !self.folder.is_absolute() {
            return Err("Choose a full folder path for recordings.".into());
        }
        Ok(())
    }
}

/// The saved settings, or the defaults when there are none or they can't be used.
pub fn load(file: &Path) -> Settings {
    std::fs::read(file).ok().and_then(|b| serde_json::from_slice::<Settings>(&b).ok()).filter(|s| s.check().is_ok()).unwrap_or_default()
}

pub fn save(file: &Path, s: &Settings) -> Result<(), String> {
    let tmp = file.with_extension("tmp");
    let json = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, file)).map_err(|e| format!("Couldn't save the settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survives_a_round_trip_and_refuses_bad_values() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let mut s = Settings { fps: 120, ..Default::default() };
        save(&file, &s).unwrap();
        assert_eq!(load(&file), s);
        s.container = "mp4 -y evil".into();
        assert!(s.check().is_err());
        s = Settings { area: Some([0.5, 0.0, 0.6, 1.0]), ..Default::default() };
        assert!(s.check().is_err(), "an area can't stick out");
        std::fs::write(&file, "{\"fps\": 30}").unwrap(); // an older file, with settings missing
        assert_eq!(load(&file).fps, 30);
        std::fs::write(&file, "broken").unwrap();
        assert_eq!(load(&file), Settings::default());
    }
}
