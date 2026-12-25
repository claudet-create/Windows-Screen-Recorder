import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, type Area, type Settings, type Target } from "../api";
import { onState, recordControls, run, state } from "../live";
import { navigate } from "../router";
import { areaIn } from "../format";
import { dropdown } from "./dropdown";
import { button, card, errText, h, icon, ICONS, saveSettings, toggleSwitch, type PageRender } from "./page";
import { overlayCards, overlayPreview } from "./overlays";
import { soundCards } from "./sound";
import { sourcePicker } from "./source";

export const LENGTHS: [string, string][] = [["15", "15 seconds"], ["30", "30 seconds"], ["60", "1 minute"], ["120", "2 minutes"], ["300", "5 minutes"], ["600", "10 minutes"]];

/** Shows FFmpeg's absence once, where recording starts. */
export function needsFfmpeg(el: HTMLElement): void {
  api.encoders().catch((e) => el.prepend(card({ icon: icon(ICONS.error, "icon card-icon"), primary: "WSS can't record yet", secondary: errText(e), extraClass: "error" })));
}

export const renderRecord: PageRender = (el) => {
  const offs: (() => void)[] = [];
  let gone = false;
  const body = h("div", { class: "cards" });
  el.append(h("h1", {}, "Record"), body);

  function draw(s: Settings, targets: Target[]): void {
    const picture = h("img", { alt: "Preview of what will be recorded", draggable: "false" }) as HTMLImageElement;
    const message = h("div", { class: "preview-note" });
    const preview = h("div", { class: "preview" }, message);
    let url = "";
    let asked = 0;
    const look = () => {
      const mine = ++asked;
      message.textContent = "";
      api
        .previewStart((jpeg) => {
          if (mine !== asked) return;
          const next = URL.createObjectURL(new Blob([jpeg], { type: "image/jpeg" }));
          picture.src = next;
          URL.revokeObjectURL(url);
          url = next;
          preview.classList.add("on");
        })
        .catch((e) => {
          if (mine !== asked) return;
          preview.classList.remove("on");
          message.textContent = errText(e);
        });
    };
    const blind = () => {
      asked++;
      void api.previewStop();
    };
    look();
    // Nobody sees it while WSS is minimised, and a game can use the graphics card better.
    let small = false;
    const un = getCurrentWindow().onResized(async () => {
      const now = await getCurrentWindow().isMinimized();
      if (now === small || gone) return;
      small = now;
      if (small) blind();
      else look();
    });
    offs.push(() => (blind(), URL.revokeObjectURL(url)), () => void un.then((f) => f()));

    const source = sourcePicker(s, targets, () => (setArea(null, false), look()));
    offs.push(source.stop);

    // The part to record: dragged on the preview.
    const frame = h("div", { class: "area" });
    const onTop = overlayPreview(s);
    offs.push(onTop.stop);
    const stage = h("div", { class: "stage" }, picture, frame, onTop.el);
    preview.prepend(stage);
    /** Puts the stage right over the picture, which keeps its shape inside the preview. */
    const settle = () => {
      const [w, h] = [picture.naturalWidth || 16, picture.naturalHeight || 9];
      const scale = Math.min(preview.clientWidth / w, preview.clientHeight / h);
      stage.style.width = `${w * scale}px`;
      stage.style.height = `${h * scale}px`;
      const [x, y, aw, ah] = s.area ?? [0, 0, 1, 1];
      for (const el of [frame, onTop.el]) Object.assign(el.style, { left: `${x * 100}%`, top: `${y * 100}%`, width: `${aw * 100}%`, height: `${ah * 100}%` });
      frame.classList.toggle("on", !!s.area);
    };
    picture.addEventListener("load", settle);
    const watch = new ResizeObserver(settle);
    watch.observe(preview);
    offs.push(() => watch.disconnect());
    const setArea = (area: Area | null, save = true) => {
      s.area = area;
      settle();
      areaBtn.replaceChildren(area ? "Whole picture" : "Select an area");
      if (save) void saveSettings((n) => (n.area = area));
    };
    const choosing = (on: boolean) => {
      preview.classList.toggle("choosing", on);
      areaBtn.replaceChildren(on ? "Cancel" : s.area ? "Whole picture" : "Select an area");
    };
    const areaBtn = button("", () => {
      if (preview.classList.contains("choosing")) choosing(false);
      else if (s.area) setArea(null);
      else choosing(true);
    });
    areaBtn.title = "Drag over the preview to record only that part";
    stage.addEventListener("pointerdown", (e) => {
      if (!preview.classList.contains("choosing")) return;
      e.preventDefault();
      stage.setPointerCapture(e.pointerId);
      const box = stage.getBoundingClientRect();
      const from: [number, number] = [e.clientX, e.clientY];
      const before = s.area;
      const move = (m: PointerEvent) => {
        s.area = areaIn(box, from, [m.clientX, m.clientY]);
        settle();
      };
      const up = () => {
        stage.removeEventListener("pointermove", move);
        choosing(false);
        // A click, or a sliver, isn't an area.
        if (s.area && s.area[2] > 0.03 && s.area[3] > 0.03) setArea(s.area);
        else setArea(before, false);
      };
      stage.addEventListener("pointermove", move);
      stage.addEventListener("lostpointercapture", up, { once: true });
    });
    setArea(s.area, false);

    const controls = recordControls("video", s.countdown);
    const sound = soundCards(s);
    offs.push(controls.stop, sound.stop);

    const save = button("Save replay", () => void run(api.replaySave()));
    const length = LENGTHS.some(([v]) => v === String(s.replay_secs)) ? String(s.replay_secs) : "60";
    const replay = card({
      icon: icon("\uE777", "icon card-icon"),
      primary: "Instant replay",
      secondary: `Keeps the last moments ready while WSS is open. ${s.shortcuts.replay ? `${s.shortcuts.replay} saves them.` : ""}`,
      right: [
        save,
        dropdown(LENGTHS, length, (v) => void saveSettings((n) => (n.replay_secs = Number(v))), "Replay length"),
        toggleSwitch(s.replay_on, (on) => void saveSettings((n) => (n.replay_on = on)), "Instant replay"),
      ],
    });
    offs.push(
      onState(() => {
        save.disabled = !state.replay;
        areaBtn.disabled = state.kind !== null;
      }),
    );

    body.replaceChildren(
      preview,
      h("div", { class: "rec-bar" }, controls.el, h("div", { class: "spacer" }), areaBtn, source.el),
      h("div", { class: "section-title" }, "Sound"),
      sound.el,
      h("div", { class: "section-title" }, "On top of the picture"),
      overlayCards(s, onTop.draw),
      h("div", { class: "section-title" }, "Replay"),
      replay,
      card({
        icon: icon(ICONS.tune, "icon card-icon"),
        primary: "Quality and format",
        secondary: [s.height ? `${s.height}p` : "Full size", `${s.fps} fps`, { h264: "H.264", hevc: "HEVC", av1: "AV1" }[s.codec], s.container.toUpperCase()].join(" · "),
        right: [icon(ICONS.chevron, "icon chevron")],
        onClick: () => navigate({ page: "settings" }),
      }),
    );
    needsFfmpeg(body);
  }

  Promise.all([api.settings(), api.targets()]).then(([s, t]) => gone || draw(s, t), (e) => body.replaceChildren(h("p", { class: "empty" }, errText(e))));
  return () => {
    gone = true;
    offs.forEach((f) => f());
  };
};
