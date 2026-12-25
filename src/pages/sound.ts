import { api, events, type Settings } from "../api";
import { meter } from "../format";
import { dropdown } from "./dropdown";
import { card, h, icon, iconButton, saveSettings } from "./page";

const SOURCES = [
  { key: "pc", name: "PC sound", glyph: "\uE767", off: "\uE74F", none: "Windows found no speakers or headphones" },
  { key: "mic", name: "Microphone", glyph: "\uE720", off: "\uF781", none: "Windows found no microphone. Plug one in and it shows up here." },
] as const;

/** A card for each source, with its device, live level, volume and mute. */
export function soundCards(s: Settings): { el: HTMLElement; stop: () => void } {
  const el = h("div", { class: "cards" });
  const bars: HTMLElement[] = [];
  const shown = [0, 0];
  let known = "";
  const rows = SOURCES.map(({ key, name, glyph, off, none }, i) => {
    const mute = iconButton(glyph, "", () => {
      s[key].muted = !s[key].muted;
      draw();
      void saveSettings((n) => (n[key].muted = s[key].muted));
    });
    const volume = h("input", { type: "range", min: "0", max: "200", step: "5", "aria-label": `${name} volume` }) as HTMLInputElement;
    const percent = h("span", { class: "percent" });
    volume.addEventListener("input", () => {
      s[key].volume = Number(volume.value);
      draw();
    });
    volume.addEventListener("change", () => void saveSettings((n) => (n[key].volume = s[key].volume)));
    const draw = () => {
      const { muted, volume: v } = s[key];
      mute.replaceChildren(icon(muted ? off : glyph));
      mute.title = muted ? `Unmute ${name}` : `Mute ${name}`;
      mute.setAttribute("aria-label", mute.title);
      mute.setAttribute("aria-pressed", String(muted));
      mute.classList.toggle("muted", muted);
      volume.value = String(v);
      volume.style.setProperty("--at", `${v / 2}%`);
      percent.textContent = `${v}%`;
    };
    draw();
    const bar = h("div", { class: "level-fill" });
    bars.push(bar);
    const device = h("span", { class: "device" });
    const row = card({ icon: icon(glyph, "icon card-icon"), primary: name, secondary: h("div", { class: "level" }, bar), right: [device, volume, percent, mute], extraClass: "sound" });
    const setDevices = (all: { id: string; name: string }[]) => {
      row.classList.toggle("missing", !all.length);
      if (!all.length) return device.replaceChildren(h("span", { class: "secondary" }, none));
      const options: [string, string][] = [["", "Windows' default"], ...all.map((d): [string, string] => [d.id, d.name])];
      const now = all.some((d) => d.id === s[key].device) ? s[key].device : "";
      device.replaceChildren(dropdown(options, now, (v) => {
        s[key].device = v;
        void saveSettings((n) => (n[key].device = v));
      }, `${name} device`));
    };
    el.append(row);
    return { i, draw, setDevices, key };
  });

  // Devices come and go; the lists are only drawn again when they did.
  const look = async () => {
    const all = await api.devices();
    if (JSON.stringify(all) === known) return;
    known = JSON.stringify(all);
    rows.forEach((r) => r.setDevices(all[r.i]));
  };
  void look();
  const timer = setInterval(look, 3000);
  void api.meter(true);
  const offs = [
    events.levels((l) =>
      l.forEach((peak, i) => {
        shown[i] = Math.max(meter(peak), shown[i] - 0.03); // jumps up, sinks slowly
        bars[i].style.transform = `scaleX(${shown[i]})`;
        bars[i].classList.toggle("hot", peak >= 0.98);
      }),
    ),
    events.settings((n) => {
      rows.forEach((r) => {
        s[r.key] = n[r.key];
        r.draw();
      });
    }),
  ];
  return {
    el,
    stop: () => {
      clearInterval(timer);
      void api.meter(false);
      offs.forEach((f) => f());
    },
  };
}
