import { version } from "../../package.json";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type Settings, type Shortcuts, type Theme } from "../api";
import { shortcut } from "../format";
import { button, card, errText, h, icon, ICONS, saveSettings, swap, toggleSwitch, type PageRender } from "./page";
import { dropdown } from "./dropdown";
import { setSmoothScroll } from "../smoothScroll";

/** Every theme, and whether it builds on Windows' light or dark look. The colours are in tokens.css. */
const THEMES: [theme: Theme, name: string, base: "light" | "dark" | null][] = [
  ["system", "Use system setting", null],
  ["light", "Light", "light"],
  ["dark", "Dark", "dark"],
  ["black", "Black", "dark"],
  ["slate", "Slate", "dark"],
  ["forest", "Forest", "dark"],
  ["plum", "Plum", "dark"],
  ["mist", "Mist", "light"],
  ["sand", "Sand", "light"],
  ["blossom", "Blossom", "light"],
];

export function applyLook(s: Settings): void {
  const root = document.documentElement;
  const base = THEMES.find(([t]) => t === s.theme)?.[2] ?? null;
  root.classList.toggle("light", base === "light");
  root.classList.toggle("dark", base === "dark");
  root.dataset.theme = s.theme;
  // The Mica backdrop follows the window's theme, so a forced light/dark page needs a matching window.
  getCurrentWindow().setTheme(base).catch(() => {});
  setSmoothScroll(s.smooth_scrolling);
  root.classList.toggle("still", !s.animations);
}

type Switches = "denoise" | "cursor" | "hide_self" | "separate_tracks" | "notifications" | "animations" | "smooth_scrolling";

export const renderSettings: PageRender = (el) => {
  const list = h("div", { class: "cards" });
  el.append(h("h1", {}, "Settings"), list);
  let typing: (() => void) | null = null; // ends the shortcut being typed

  function draw(s: Settings, encoders: string[]): void {
    const section = (name: string) => h("div", { class: "section-title" }, name);
    const row = (glyph: string, primary: string, secondary: string | Node, ...right: Node[]) => card({ icon: icon(glyph, "icon card-icon"), primary, secondary, right });
    const change = (edit: (s: Settings) => void) => {
      edit(s);
      applyLook(s);
      void saveSettings(edit);
    };
    const onOff = (glyph: string, key: Switches, primary: string, secondary: string) => row(glyph, primary, secondary, toggleSwitch(s[key], (on) => change((s) => (s[key] = on)), primary));
    const choice = (glyph: string, primary: string, secondary: string, options: [string, string][], now: string, set: (s: Settings, v: string) => void) =>
      row(glyph, primary, secondary, dropdown(options, now, (v) => change((s) => set(s, v)), primary));

    const keys = (key: keyof Shortcuts, primary: string, secondary: string) => {
      const b = button("", () => {
        if (typing) return typing();
        void api.shortcutsPause(true);
        b.textContent = "Press keys…";
        const end = (v?: string) => {
          document.removeEventListener("keydown", onKey, true);
          b.removeEventListener("blur", cancel);
          typing = null;
          if (v === undefined || v === s.shortcuts[key]) void api.shortcutsPause(false);
          else change((s) => (s.shortcuts[key] = v));
          say();
        };
        const cancel = () => end();
        const onKey = (e: KeyboardEvent) => {
          e.preventDefault();
          e.stopPropagation();
          if (e.key === "Escape") return end();
          if (e.key === "Backspace" || e.key === "Delete") return end("");
          const v = shortcut(e);
          if (v) end(v);
        };
        typing = cancel;
        document.addEventListener("keydown", onKey, true);
        b.addEventListener("blur", cancel);
      }, "btn keys");
      const say = () => (b.textContent = s.shortcuts[key] || "None");
      say();
      b.setAttribute("aria-label", `Change the shortcut for: ${primary}`);
      return row("\uE765", primary, secondary, b);
    };

    const codecs = ([["h264", "H.264"], ["hevc", "HEVC"], ["av1", "AV1"]] as [string, string][]).filter(([c]) => c === "h264" || encoders.some((e) => e.startsWith(c)));
    const codec = codecs.some(([c]) => c === s.codec) ? s.codec : "h264";
    const gpu = encoders.some((e) => e !== "libx264");
    const folder = h("span", { class: "path" }, s.folder);

    swap(
      list,
      section("Video"),
      choice(ICONS.tune, "Quality", "Higher quality makes larger files", [["small", "Small files"], ["good", "Good"], ["high", "High"], ["best", "Nearly lossless"]], s.quality, (s, v) => (s.quality = v)),
      choice(ICONS.speed, "Frame rate", "Frames per second. 120 needs a fast graphics card.", [["30", "30"], ["60", "60"], ["120", "120"]], String(s.fps), (s, v) => (s.fps = Number(v))),
      choice(ICONS.expand, "Size", "Smaller pictures make smaller files", [["0", "Same as the source"], ["1440", "1440p"], ["1080", "1080p"], ["720", "720p"]], String(s.height), (s, v) => (s.height = Number(v))),
      choice(ICONS.bolt, "Codec", gpu ? "Your graphics card does the work. H.264 plays everywhere; HEVC and AV1 make smaller files." : "Your processor does the work, because WSS found no graphics card that can.", codecs, codec, (s, v) => (s.codec = v)),
      choice("\uE8A5", "File type", "MP4 plays and uploads everywhere. MKV is ready sooner after long recordings.", [["mp4", "MP4"], ["mkv", "MKV"]], s.container, (s, v) => (s.container = v)),
      onOff("\uE8B0", "cursor", "Show the mouse pointer", "Record the pointer with the picture"),
      onOff(ICONS.screen, "hide_self", "Keep WSS out of recordings", "WSS's own window doesn't show in recordings, screenshots or screen sharing"),
      onOff(ICONS.stack, "separate_tracks", "Separate sound tracks", "Adds PC sound and microphone as tracks of their own after the mixed one, to edit apart"),
      onOff("\uE720", "denoise", "Clean up the microphone", "Takes out steady noise like fans and hum, in recordings and streams"),
      choice("\uE916", "Countdown", "Before a recording you start in WSS. Shortcuts start at once.", [["0", "None"], ["3", "3 seconds"], ["5", "5 seconds"], ["10", "10 seconds"]], String(s.countdown), (s, v) => (s.countdown = Number(v))),
      section("Files"),
      row(ICONS.folder, "Recordings folder", folder, button("Browse", async () => {
        const picked = await open({ directory: true, multiple: false, defaultPath: s.folder, title: "Recordings folder" });
        if (typeof picked !== "string") return;
        folder.textContent = picked;
        change((s) => (s.folder = picked));
      })),
      section("Shortcuts"),
      keys("record", "Start and stop recording", "These work in games too. Click one and press the new keys; Backspace turns it off."),
      keys("pause", "Pause and resume", "The paused part is left out"),
      keys("replay", "Save replay", "When instant replay is on"),
      keys("mute", "Mute the microphone", "And unmute it"),
      keys("cover", "Hide from viewers", "Shows black and mutes everything while you're live, or shows it again"),
      section("Appearance"),
      choice(ICONS.theme, "Theme", "The first three use your Windows accent colour. The others have their own.", THEMES.map(([t, name]): [string, string] => [t, name]), s.theme, (s, v) => (s.theme = v as Theme)),
      onOff(ICONS.bell, "notifications", "Notifications", "Tell me when a recording is saved or runs into trouble while WSS isn't in front"),
      onOff(ICONS.sync, "animations", "Animations", "Pages, cards, buttons and messages move and fade"),
      onOff(ICONS.list, "smooth_scrolling", "Smooth scrolling", "The mouse wheel glides through pages instead of jumping"),
      section("About"),
      row(ICONS.info, `WSS (Windows Screen Recorder) ${version}`, "Free software under the GNU GPL v3 or later. Records with FFmpeg."),
    );
  }

  Promise.all([api.settings(), api.encoders().catch(() => [])]).then(([s, e]) => draw(s, e), (e) => list.replaceChildren(h("p", { class: "empty" }, errText(e))));
  return () => typing?.();
};
