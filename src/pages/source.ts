import { api, type Settings, type Target } from "../api";
import { onState, run, state } from "../live";
import { dropdown } from "./dropdown";
import { h, iconButton, ICONS, saveSettings } from "./page";

/** Chooses the screen or window. While live it changes what viewers see; while recording it's locked. */
export function sourcePicker(s: Settings, targets: Target[], changed: () => void): { el: HTMLElement; stop: () => void } {
  const picker = h("span", {});
  const choose = (v: string) => {
    s.target = v;
    s.area = null; // it belonged to the other picture
    return saveSettings((n) => ((n.target = v), (n.area = null))).then(changed);
  };
  const pick = (all: Target[]) => {
    const short = (n: string) => (n.length > 60 ? `${n.slice(0, 57)}…` : n);
    const known = all.some((t) => t.id === s.target);
    // Never on its own while live: that would show viewers something nobody chose.
    if (!known && !state.live.length) void choose(all[0]?.id ?? "");
    const options = all.map((t): [string, string] => [t.id, short(t.name)]);
    if (!known && state.live.length) options.unshift([s.target, "Closed window"]);
    picker.replaceChildren(dropdown(options, s.target, (v) => void choose(v), "What to record"));
  };
  pick(targets);
  const again = iconButton(ICONS.refresh, "Look for windows again", () => void run(api.targets().then((t) => (pick(t), changed()))));
  const stop = onState(() => {
    picker.inert = again.disabled = state.kind !== null;
    picker.classList.toggle("off", state.kind !== null);
  });
  return { el: h("span", { class: "source" }, picker, again), stop };
}
