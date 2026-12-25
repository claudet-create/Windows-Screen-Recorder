import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Theme = "system" | "light" | "dark" | "black" | "slate" | "forest" | "plum" | "mist" | "sand" | "blossom";
export type Source = { device: string; volume: number; muted: boolean };
export type Shortcuts = { record: string; pause: string; replay: string; mute: string; cover: string };
export type Overlay = { on: boolean; what: string; corner: string; size: number };
export type Area = [x: number, y: number, w: number, h: number];
export type LiveState = { id: string; status: "connecting" | "live" | "reconnecting"; kbps: number; elapsed_ms: number };
export type Settings = {
  theme: Theme;
  animations: boolean;
  smooth_scrolling: boolean;
  notifications: boolean;
  folder: string;
  target: string;
  fps: number;
  quality: string;
  codec: string;
  height: number;
  container: string;
  cursor: boolean;
  hide_self: boolean;
  separate_tracks: boolean;
  pc: Source;
  mic: Source;
  audio_from: string;
  audio_format: string;
  replay_on: boolean;
  replay_secs: number;
  area: Area | null;
  webcam: Overlay;
  logo: Overlay;
  denoise: boolean;
  countdown: number;
  services: string[];
  custom_server: string;
  stream_height: number;
  stream_fps: number;
  stream_kbps: number;
  shortcuts: Shortcuts;
};
export type Kind = "video" | "audio";
export type State = { kind: Kind | null; paused: boolean; elapsed_ms: number; replay: boolean; finishing: number; live: LiveState[]; cover: boolean };
export type Target = { id: string; name: string; width: number; height: number };
export type Device = { id: string; name: string };
export type Recording = { name: string; size: number; modified: number };

export const api = {
  settings: () => invoke<Settings>("settings_get"),
  shortcutsPause: (paused: boolean) => invoke<void>("shortcuts_pause", { paused }),
  targets: () => invoke<Target[]>("targets_list"),
  devices: () => invoke<[Device[], Device[]]>("devices"),
  encoders: () => invoke<string[]>("encoders"),
  state: () => invoke<State>("state"),
  start: (kind: Kind) => invoke<void>("record_start", { kind }),
  pause: () => invoke<void>("record_pause"),
  stop: () => invoke<void>("record_stop"),
  replaySave: () => invoke<void>("replay_save"),
  liveStart: () => invoke<void>("live_start"),
  liveStop: () => invoke<void>("live_stop"),
  liveCover: () => invoke<void>("live_cover"),
  streamKeys: () => invoke<string[]>("stream_keys"),
  streamKeySet: (id: string, key: string) => invoke<void>("stream_key_set", { id, key }),
  cameras: () => invoke<string[]>("cameras"),
  webcamPreview: (show: (rgba: Uint8ClampedArray<ArrayBuffer>) => void) => {
    const frames = new Channel<ArrayBuffer>();
    frames.onmessage = (f) => show(new Uint8ClampedArray(f));
    return invoke<void>("webcam_preview", { frames });
  },
  webcamPreviewStop: () => invoke<void>("webcam_preview_stop"),
  /** An address the page can show a file from. */
  file: (path: string) => convertFileSrc(path),
  trim: (name: string, from: number, to: number) => invoke<void>("recording_trim", { name, from, to }),
  meter: (on: boolean) => invoke<void>("meter", { on }),
  previewStart: (show: (jpeg: Uint8Array<ArrayBuffer>) => void) => {
    const frames = new Channel<ArrayBuffer | number[]>();
    frames.onmessage = (f) => show(new Uint8Array(f as ArrayBuffer));
    return invoke<void>("preview_start", { frames });
  },
  previewStop: () => invoke<void>("preview_stop"),
  recordings: () => invoke<Recording[]>("recordings"),
  length: (name: string) => invoke<number>("recording_length", { name }),
  rename: (name: string, to: string) => invoke<void>("recording_rename", { name, to }),
  remove: (name: string) => invoke<void>("recording_delete", { name }),
  open: (name: string) => invoke<void>("recording_open", { name }),
  show: (name: string | null) => invoke<void>("recording_show", { name }),
};

/** Listens until the returned function is called. */
function on<T>(event: string, fn: (v: T) => void): () => void {
  const un: Promise<UnlistenFn> = listen<T>(event, (e) => fn(e.payload));
  return () => void un.then((f) => f());
}

export const events = {
  state: (fn: (s: State) => void) => on("state", fn),
  settings: (fn: (s: Settings) => void) => on("settings", fn),
  levels: (fn: (l: [number, number]) => void) => on("levels", fn),
  saved: (fn: () => void) => on("saved", fn),
  note: (fn: (n: { text: string; error: boolean }) => void) => on("note", fn),
};

let saving: Promise<unknown> = Promise.resolve();

/** Changes the settings as they are now. One change at a time, so none is lost. */
export function changeSettings(edit: (s: Settings) => void): Promise<void> {
  const next = saving.then(async () => {
    const settings = await api.settings();
    edit(settings);
    await invoke<void>("settings_set", { settings });
  });
  saving = next.catch(() => {});
  return next;
}
