import { open } from "@tauri-apps/plugin-dialog";
import { api, type Overlay, type Settings } from "../api";
import { onState, state } from "../live";
import { dropdown } from "./dropdown";
import { button, card, errText, h, icon, saveSettings, toast, toggleSwitch } from "./page";

const CORNERS: [string, string][] = [["tl", "Top left"], ["tr", "Top right"], ["bl", "Bottom left"], ["br", "Bottom right"]];
const SIZES: [string, string][] = [["10", "Small"], ["20", "Medium"], ["30", "Large"], ["40", "Very large"]];

/** The webcam and image as they'll sit in the recording, shown over the preview. */
export function overlayPreview(s: Settings): { el: HTMLElement; draw: () => void; stop: () => void } {
  const camera = h("canvas", { width: "640", height: "360" }) as HTMLCanvasElement;
  const logo = h("img", { alt: "" }) as HTMLImageElement;
  const el = h("div", { class: "on-top" }, camera, logo);
  let watching = "";
  const draw = () => {
    for (const [box, o] of [[camera, s.webcam], [logo, s.logo]] as [HTMLElement, Overlay][]) {
      box.hidden = !o.on || !o.what;
      box.className = o.corner;
      box.style.width = `${o.size}%`;
    }
    if (!logo.hidden) logo.src = api.file(s.logo.what);
    const want = camera.hidden ? "" : s.webcam.what;
    if (want === watching) return;
    watching = want;
    if (!want) return void api.webcamPreviewStop();
    const to = camera.getContext("2d")!;
    api.webcamPreview((rgba) => rgba.length === 640 * 360 * 4 && to.putImageData(new ImageData(rgba, 640, 360), 0, 0)).catch((e) => toast(errText(e), true));
  };
  draw();
  return { el, draw, stop: () => void api.webcamPreviewStop() };
}

/** Cards for the webcam and an image. */
export function overlayCards(s: Settings, changed: () => void): HTMLElement {
  const el = h("div", { class: "cards" });
  const save = (key: "webcam" | "logo") => void saveSettings((n) => (n[key] = s[key])).then(changed);
  const place = (key: "webcam" | "logo", name: string) => [
    dropdown(CORNERS, s[key].corner, (v) => ((s[key].corner = v), save(key)), `${name} position`),
    dropdown(SIZES, SIZES.some(([v]) => v === String(s[key].size)) ? String(s[key].size) : "20", (v) => ((s[key].size = Number(v)), save(key)), `${name} size`),
  ];

  const about = h("span", {}, "Looking for cameras…");
  const cameras = h("span", {});
  const webcam = card({ icon: icon("\uE8B8", "icon card-icon"), primary: "Webcam", secondary: about, right: [cameras], extraClass: "overlay" });
  void api.cameras().then((all) => {
    if (!all.length) return void (about.textContent = "WSS found no camera. Plug one in and come back to this page.");
    about.textContent = "Shows your camera in a corner";
    if (!all.includes(s.webcam.what)) s.webcam.what = all[0];
    if (all.length > 1) cameras.replaceChildren(dropdown(all.map((c): [string, string] => [c, c]), s.webcam.what, (v) => ((s.webcam.what = v), save("webcam")), "Camera"));
    webcam.append(...place("webcam", "Webcam"), toggleSwitch(s.webcam.on, (on) => ((s.webcam.on = on), save("webcam")), "Webcam"));
  });

  const file = () => s.logo.what.split(/[\\/]/).pop() || "Shows a picture or logo in a corner";
  const name = h("span", {}, file());
  const toggle = h("span", {});
  const drawToggle = () => toggle.replaceChildren(toggleSwitch(s.logo.on, (on) => {
    s.logo.on = on;
    if (on && !s.logo.what) void browse();
    else save("logo");
  }, "Image"));
  const browse = async () => {
    const picked = await open({ multiple: false, title: "Image to show on top", filters: [{ name: "Images", extensions: ["png", "jpg", "jpeg", "webp", "bmp"] }] });
    if (typeof picked === "string") Object.assign(s.logo, { what: picked, on: true });
    else if (!s.logo.what) s.logo.on = false;
    name.textContent = file();
    drawToggle();
    save("logo");
  };
  drawToggle();
  const logo = card({ icon: icon("\uEB9F", "icon card-icon"), primary: "Image", secondary: name, right: [button("Browse", () => void browse()), ...place("logo", "Image"), toggle], extraClass: "overlay" });
  el.append(webcam, logo);
  const off = onState(() => {
    if (!el.isConnected && el.dataset.shown) return off();
    if (el.isConnected) el.dataset.shown = "1";
    // They're built into what's running; a change would need a restart.
    el.inert = state.kind !== null || state.live.length > 0;
    el.classList.toggle("off", el.inert);
  });
  return el;
}
