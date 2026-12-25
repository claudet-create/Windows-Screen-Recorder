import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api, events } from "./api";
import { wireLive } from "./live";
import { NavHistory } from "./navHistory";
import { renderAudio } from "./pages/audio";
import { toast, type PageRender } from "./pages/page";
import { renderRecord } from "./pages/record";
import { renderRecordings } from "./pages/recordings";
import { renderStream } from "./pages/stream";
import { applyLook, renderSettings } from "./pages/settings";
import { navigate, startRouter, type Page, type Route } from "./router";
import { stopScroll, wireSmoothScroll } from "./smoothScroll";

const PAGES: Record<Page, PageRender> = { record: renderRecord, stream: renderStream, audio: renderAudio, recordings: renderRecordings, settings: renderSettings };

let cleanup: void | (() => void);
const history = new NavHistory();

function show(route: Route): void {
  if (cleanup) cleanup();
  stopScroll();
  const content = document.getElementById("content")!;
  content.replaceChildren();
  content.scrollTop = 0;
  cleanup = PAGES[route.page](content, route);
  document.querySelectorAll<HTMLAnchorElement>(".nav-item").forEach((a) => {
    const here = a.hash === `#/${route.page}`;
    a.classList.toggle("selected", here);
    if (here) a.setAttribute("aria-current", "page");
    else a.removeAttribute("aria-current");
  });
  history.visit(route);
  (document.getElementById("back") as HTMLButtonElement).disabled = !history.canGoBack;
  (document.getElementById("forward") as HTMLButtonElement).disabled = !history.canGoForward;
}

window.addEventListener("DOMContentLoaded", async () => {
  document.documentElement.style.setProperty("--accent", await invoke<string>("get_accent_color"));
  document.body.classList.toggle("solid", (await invoke<string>("get_backdrop")) !== "mica");
  applyLook(await api.settings());
  const win = getCurrentWindow();
  document.getElementById("win-min")!.addEventListener("click", () => win.minimize());
  document.getElementById("win-close")!.addEventListener("click", () => win.close());
  const go = (r: Route | undefined) => r && navigate(r);
  document.getElementById("back")!.addEventListener("click", () => go(history.back()));
  document.getElementById("forward")!.addEventListener("click", () => go(history.forward()));
  wireSmoothScroll(document.getElementById("content")!);
  events.note((n) => toast(n.text, n.error));
  await wireLive();
  startRouter(show);
});
