import { api, type Settings, type Target } from "../api";
import { time } from "../format";
import { liveFor, onState, run, state } from "../live";
import { dropdown } from "./dropdown";
import { button, card, dialog, errText, h, icon, ICONS, saveSettings, toast, toggleSwitch, type PageRender } from "./page";
import { needsFfmpeg } from "./record";
import { soundCards } from "./sound";
import { sourcePicker } from "./source";

const SERVICES = [
  { id: "twitch", name: "Twitch", where: "Creator Dashboard → Settings → Stream" },
  { id: "youtube", name: "YouTube", where: "YouTube Studio → Create → Go live → Stream" },
  { id: "facebook", name: "Facebook", where: "Live Producer → Streaming software" },
  { id: "custom", name: "Kick or another service", where: "Copy the server address and the key from the service's stream settings" },
];
const RATES: [string, string][] = [["2500", "2,500 kbps"], ["4500", "4,500 kbps"], ["6000", "6,000 kbps"], ["8000", "8,000 kbps"], ["12000", "12,000 kbps"], ["20000", "20,000 kbps"]];

export const renderStream: PageRender = (el) => {
  const offs: (() => void)[] = [];
  let gone = false;
  const body = h("div", { class: "cards" });
  el.append(h("h1", {}, "Stream"), body);

  function draw(s: Settings, targets: Target[], keys: string[]): void {
    const clock = h("div", { class: "rec-time" });
    const go = button("", async () => {
      go.disabled = true;
      if (state.live.length) await run(api.liveStop());
      else {
        const names = SERVICES.filter((v) => s.services.includes(v.id)).map((v) => v.name);
        const what = [...source.el.querySelectorAll(".dd-text")].map((d) => d.textContent)[0];
        // Going live can't be taken back, so it says to whom and with what.
        if (!names.length) toast("Turn on a service to stream to first.", true);
        else if (await dialog({ title: "Go live?", body: `Viewers on ${names.join(" and ")} will see “${what}” and hear your PC${s.mic.muted ? "" : " and microphone"}.`, primary: "Go live" })) await run(api.liveStart());
      }
      go.disabled = false;
    }, "btn accent go-live");
    const cover = button("", () => void run(api.liveCover()));
    const source = sourcePicker(s, targets, () => {});
    const sound = soundCards(s);
    offs.push(source.stop, sound.stop);
    const tick = setInterval(() => (clock.textContent = time(liveFor())), 200);
    offs.push(() => clearInterval(tick));

    const says: Record<string, HTMLElement> = {};
    const services = SERVICES.map(({ id, name, where }) => {
      const status = (says[id] = h("span", { class: "tag" }));
      const key = h("input", { type: "password", "aria-label": `${name} stream key`, autocomplete: "off", spellcheck: "false", placeholder: keys.includes(id) ? "Key saved" : "Stream key" }) as HTMLInputElement;
      key.addEventListener("change", () => {
        const typed = key.value;
        key.value = "";
        if (typed) void run(api.streamKeySet(id, typed).then(() => {
          key.placeholder = "Key saved";
          forget.hidden = false;
          toast(`${name}: key saved`);
        }));
      });
      const forget = button("Forget", () => void run(api.streamKeySet(id, "").then(() => {
        key.placeholder = "Stream key";
        forget.hidden = true;
      })));
      forget.hidden = !keys.includes(id);
      const right: HTMLElement[] = [key, forget];
      if (id === "custom") {
        const server = h("input", { type: "text", "aria-label": "Server address", spellcheck: "false", placeholder: "rtmps://…" }) as HTMLInputElement;
        server.value = s.custom_server;
        server.addEventListener("change", () => void saveSettings((n) => (n.custom_server = s.custom_server = server.value.trim())));
        right.unshift(server);
      }
      const toggle = toggleSwitch(s.services.includes(id), (on) => {
        s.services = SERVICES.map((v) => v.id).filter((v) => (v === id ? on : s.services.includes(v)));
        void saveSettings((n) => (n.services = s.services));
      }, `Stream to ${name}`);
      return card({ icon: icon("\uE93E", "icon card-icon"), primary: h("span", { class: "with-icon" }, name, status), secondary: where, right: [...right, toggle], extraClass: "service" });
    });
    const choice = (glyph: string, primary: string, secondary: string, options: [string, string][], now: number, set: (s: Settings, v: number) => void) =>
      card({ icon: icon(glyph, "icon card-icon"), primary, secondary, right: [dropdown(options, String(now), (v) => void saveSettings((n) => set(n, Number(v))), primary)] });
    const quality = [
      choice(ICONS.expand, "Size", "Always sent in 16:9, with black bars if the source has another shape", [["720", "720p"], ["1080", "1080p"], ["1440", "1440p"]], s.stream_height, (n, v) => (n.stream_height = v)),
      choice(ICONS.speed, "Frame rate", "Frames per second", [["30", "30"], ["60", "60"]], s.stream_fps, (n, v) => (n.stream_fps = v)),
      choice(ICONS.tune, "Bitrate", "For each service. Your upload speed should be about one and a half times the total. Twitch suggests up to 6,000.", RATES, s.stream_kbps, (n, v) => (n.stream_kbps = v)),
    ];
    const fixed = [h("div", { class: "cards" }, ...services), h("div", { class: "cards" }, ...quality)];

    offs.push(onState(() => {
      const live = state.live.length > 0;
      go.textContent = live ? "End stream" : "Go live";
      go.classList.toggle("accent", !live);
      cover.disabled = !live;
      cover.textContent = state.cover ? "Show again" : "Hide from viewers";
      cover.setAttribute("aria-pressed", String(state.cover));
      for (const f of fixed) (f.inert = live), f.classList.toggle("off", live);
      for (const { id } of SERVICES) {
        const l = state.live.find((l) => l.id === id);
        says[id].hidden = !l;
        if (l) says[id].textContent = l.status === "live" ? `Live · ${l.kbps.toLocaleString()} kbps` : l.status === "connecting" ? "Connecting…" : "Reconnecting…";
      }
    }));

    body.replaceChildren(
      h("div", { class: "rec-bar" }, go, clock, cover, h("div", { class: "spacer" }), source.el),
      h("p", { class: "secondary-text hint" }, `Hiding shows viewers black and mutes everything${s.shortcuts.cover ? `; ${s.shortcuts.cover} does it from anywhere` : ""}. Change the screen or window while live and viewers see it right away. The webcam, image and area come from the Record page.`),
      h("div", { class: "section-title" }, "Services"),
      fixed[0],
      h("div", { class: "section-title" }, "Sound"),
      sound.el,
      h("div", { class: "section-title" }, "Quality"),
      fixed[1],
    );
    needsFfmpeg(body);
  }

  Promise.all([api.settings(), api.targets(), api.streamKeys()]).then(([s, t, k]) => gone || draw(s, t, k), (e) => body.replaceChildren(h("p", { class: "empty" }, errText(e))));
  return () => {
    gone = true;
    offs.forEach((f) => f());
  };
};
