import { api, events, type Recording } from "../api";
import { size, time } from "../format";
import { run } from "../live";
import { button, card, dialog, errText, h, icon, iconButton, ICONS, swap, type PageRender } from "./page";

const lengths = new Map<string, number>();

export const renderRecordings: PageRender = (el) => {
  const list = h("div", { class: "cards" });
  el.append(h("h1", {}, "Recordings"), h("div", { class: "toolbar" }, button("Open folder", () => void run(api.show(null)))), list);

  async function rename(r: Recording): Promise<void> {
    const dot = r.name.lastIndexOf(".");
    const box = h("input", { type: "text", class: "wide", "aria-label": "New name", maxlength: "150" }) as HTMLInputElement;
    box.value = r.name.slice(0, dot);
    const enter = new AbortController();
    let typed = false;
    box.addEventListener("keydown", (e) => {
      if (e.key !== "Enter") return;
      typed = true;
      enter.abort();
    });
    const answer = dialog({ title: "Rename recording", body: box, primary: "Rename", done: enter.signal });
    box.select();
    box.focus();
    if ((await answer) || typed) await run(api.rename(r.name, box.value).then(load));
  }

  async function trim(r: Recording): Promise<void> {
    const folder = (await api.settings()).folder;
    const video = h("video", { src: api.file(`${folder}\\${r.name}`), controls: "", preload: "metadata" }) as HTMLVideoElement;
    const length = await api.length(r.name).catch(() => 0);
    const field = (label: string, value: number) => {
      const input = h("input", { type: "number", min: "0", max: String(length), step: "0.1", "aria-label": `${label}, in seconds` }) as HTMLInputElement;
      input.value = value.toFixed(1);
      input.addEventListener("change", () => (video.currentTime = Number(input.value)));
      const here = button("Use this moment", () => (input.value = video.currentTime.toFixed(1)));
      return { input, row: h("div", { class: "path-row" }, h("span", { class: "trim-label" }, label), input, h("span", {}, "s"), here) };
    };
    const [from, to] = [field("Start", 0), field("End", Math.floor(length * 10) / 10)];
    const note = h("p", { class: "secondary-text" }, "Saves the part in between as a new file and keeps this one. No quality is lost; it may begin up to two seconds early in some players.");
    video.addEventListener("error", () => video.replaceWith(h("p", { class: "secondary-text" }, "WSS can't play this kind of file here. You can still type the times.")), { once: true });
    const yes = await dialog({ title: "Trim recording", body: h("div", { class: "trim" }, video, from.row, to.row, note), primary: "Save part" });
    video.removeAttribute("src"); // lets go of the file
    video.load();
    if (yes) await run(api.trim(r.name, Number(from.input.value), Number(to.input.value)).then(load));
  }

  async function remove(r: Recording): Promise<void> {
    if (await dialog({ title: "Delete this recording?", body: `“${r.name}” goes to the Recycle Bin.`, primary: "Delete" })) await run(api.remove(r.name).then(load));
  }

  function row(r: Recording): HTMLElement {
    const video = /\.(mp4|mkv)$/i.test(r.name);
    const about = h("span", {});
    const date = new Date(r.modified).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
    const id = `${r.name} ${r.modified}`;
    const say = () => (about.textContent = [lengths.has(id) && time(lengths.get(id)! * 1000), size(r.size), date].filter(Boolean).join(" · "));
    say();
    if (!lengths.has(id)) waiting.push({ id, name: r.name, say });
    const c = card({
      icon: icon(video ? "\uE714" : "\uE8D6", "icon card-icon"),
      primary: r.name,
      secondary: about,
      right: [
        h(
          "div",
          { class: "controls" },
          iconButton(ICONS.play, "Play", () => void run(api.open(r.name))),
          iconButton(ICONS.folder, "Show in folder", () => void run(api.show(r.name))),
          iconButton("\uE8C6", "Trim", () => void run(trim(r))),
          iconButton("\uE8AC", "Rename", () => void rename(r)),
          iconButton(ICONS.delete, "Delete", () => void remove(r)),
        ),
      ],
    });
    c.dataset.key = id;
    return c;
  }

  let waiting: { id: string; name: string; say: () => void }[] = [];
  let round = 0;
  async function load(): Promise<void> {
    const mine = ++round;
    try {
      const all = await api.recordings();
      if (mine !== round) return;
      waiting = [];
      swap(list, ...(all.length ? all.map(row) : [h("p", { class: "empty" }, "Nothing here yet. What you record shows up on this page.")]));
      // One at a time: each length takes a look inside the file.
      for (const w of [...waiting]) {
        if (mine !== round) return;
        await api.length(w.name).then((s) => lengths.set(w.id, s), () => {});
        w.say();
      }
    } catch (e) {
      list.replaceChildren(h("p", { class: "empty" }, errText(e)));
    }
  }
  void load();
  const off = events.saved(() => void load());
  return () => {
    round++;
    off();
  };
};
