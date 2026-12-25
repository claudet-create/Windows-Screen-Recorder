import { api, events, type State } from "./api";
import { time } from "./format";
import { button, errText, h, icon, iconButton, ICONS, toast } from "./pages/page";

/** What's being recorded now, for every page. */
export let state: State = { kind: null, paused: false, elapsed_ms: 0, replay: false, finishing: 0, live: [], cover: false };
let at = 0;
const listeners = new Set<() => void>();

/** Calls `fn` now and whenever the state changes, until the returned function is called. */
export function onState(fn: () => void): () => void {
  listeners.add(fn);
  fn();
  return () => void listeners.delete(fn);
}

/** How long the stream has been on. */
export function liveFor(): number {
  return state.live.length ? Math.max(...state.live.map((l) => l.elapsed_ms)) + performance.now() - at : 0;
}

export function elapsed(): number {
  return state.elapsed_ms + (state.kind && !state.paused ? performance.now() - at : 0);
}

/** Runs a command; a failure shows as a message. */
export function run(work: Promise<unknown>): Promise<unknown> {
  return work.catch((e) => toast(errText(e), true));
}

/** The pill in the title bar while something records. */
export async function wireLive(): Promise<void> {
  const el = document.getElementById("live")!;
  const clock = h("span", { class: "live-time" });
  const airtime = h("span", { class: "live-time" });
  const tick = () => ((clock.textContent = time(elapsed())), (airtime.textContent = time(liveFor())));
  setInterval(tick, 200);
  let shown = "";
  onState(() => {
    tick();
    // The state comes every second while live; only what changed is drawn again.
    const now = JSON.stringify([state.kind, state.paused, !!state.finishing, state.live.map((l) => l.status), state.cover]);
    if (now === shown) return;
    shown = now;
    el.classList.toggle("paused", state.paused);
    const parts: (Node | string)[] = [];
    if (state.live.length) {
      parts.push(
        h("span", { class: `on-air${state.cover ? " covered" : ""}` }, state.cover ? "HIDDEN" : state.live.every((l) => l.status === "live") ? "LIVE" : state.live.some((l) => l.status === "reconnecting") ? "RECONNECTING" : "CONNECTING"),
        airtime,
        iconButton(state.cover ? "\uE7B3" : "\uED1A", state.cover ? "Show the picture and sound again" : "Hide the picture and sound from viewers", () => run(api.liveCover())),
      );
    }
    if (state.kind) {
      parts.push(
        h("span", { class: "rec-dot" }),
        h("span", {}, state.paused ? "Paused" : "Recording"),
        clock,
        iconButton(state.paused ? ICONS.play : ICONS.pause, state.paused ? "Resume" : "Pause", () => run(api.pause())),
        iconButton(ICONS.stop, "Stop and save", () => run(api.stop())),
      );
    } else if (state.finishing) parts.push(h("span", { class: "spinner" }), "Saving…");
    el.replaceChildren(...parts);
  });
  const set = (s: State) => {
    state = s;
    at = performance.now();
    listeners.forEach((l) => l());
  };
  events.state(set);
  set(await api.state());
}

/** The round button that starts and stops, with pause beside it. */
export function recordControls(kind: "video" | "audio", countdown = 0): { el: HTMLElement; stop: () => void } {
  const el = h("div", { class: "rec-controls" });
  const clock = h("div", { class: "rec-time" });
  const tick = () => (clock.textContent = time(state.kind === kind ? elapsed() : 0));
  const timer = setInterval(() => waiting || tick(), 200);
  let waiting = 0; // the countdown's timer
  const endWait = () => {
    clearInterval(waiting);
    waiting = 0;
    clock.classList.remove("counting");
    tick();
  };
  /** Counts down, then starts. Pressing the button again calls it off. */
  const start = async () => {
    let left = countdown;
    if (!left) return api.start(kind);
    clock.classList.add("counting");
    clock.textContent = String(left);
    waiting = window.setInterval(() => {
      if (--left > 0) return void (clock.textContent = String(left));
      endWait();
      void run(api.start(kind));
    }, 1000);
  };
  let shown = "";
  const off = onState(() => {
    if (!waiting) tick();
    const now = JSON.stringify([state.kind, state.paused]);
    if (now === shown) return;
    shown = now;
    if (waiting && state.kind) endWait(); // a shortcut was quicker
    const mine = state.kind === kind;
    const label = mine ? "Stop and save" : "Start recording";
    const main = button(mine ? h("span", { class: "rec-square" }) : h("span", { class: "rec-circle" }), () => {
      if (waiting) return endWait();
      main.disabled = true;
      void run(mine ? api.stop() : start()).finally(() => (main.disabled = false));
    }, "rec-btn");
    main.title = label;
    main.setAttribute("aria-label", label);
    main.disabled = state.kind !== null && !mine;
    const pause = button(h("span", { class: "with-icon" }, icon(state.paused ? ICONS.play : ICONS.pause), state.paused ? "Resume" : "Pause"), () => {
      pause.disabled = true;
      void run(api.pause());
    });
    pause.disabled = !mine;
    el.replaceChildren(main, clock, pause);
  });
  return { el, stop: () => (clearInterval(timer), clearInterval(waiting), off()) };
}
