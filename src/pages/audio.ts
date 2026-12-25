import { api, type Settings } from "../api";
import { recordControls } from "../live";
import { dropdown } from "./dropdown";
import { card, errText, h, icon, saveSettings, type PageRender } from "./page";
import { needsFfmpeg } from "./record";
import { soundCards } from "./sound";

export const renderAudio: PageRender = (el) => {
  const offs: (() => void)[] = [];
  let gone = false;
  const body = h("div", { class: "cards" });
  el.append(h("h1", {}, "Audio recorder"), body);

  function draw(s: Settings): void {
    const controls = recordControls("audio");
    const sound = soundCards(s);
    offs.push(controls.stop, sound.stop);
    const row = (glyph: string, primary: string, secondary: string, right: Node) => card({ icon: icon(glyph, "icon card-icon"), primary, secondary, right: [right] });
    body.replaceChildren(
      h("div", { class: "rec-bar big" }, controls.el),
      h("div", { class: "section-title" }, "Sound"),
      sound.el,
      h("div", { class: "section-title" }, "File"),
      row("\uE8D6", "Record", "Only sound, without a video", dropdown([["both", "PC sound and microphone"], ["pc", "PC sound"], ["mic", "Microphone"]], s.audio_from, (v) => void saveSettings((n) => (n.audio_from = v)), "What to record")),
      row("\uE8A5", "Format", "WAV and FLAC keep everything; FLAC files are about half the size. MP3 is the smallest.", dropdown([["wav", "WAV"], ["flac", "FLAC"], ["mp3", "MP3"]], s.audio_format, (v) => void saveSettings((n) => (n.audio_format = v)), "Format")),
    );
    needsFfmpeg(body);
  }

  api.settings().then((s) => gone || draw(s), (e) => body.replaceChildren(h("p", { class: "empty" }, errText(e))));
  return () => {
    gone = true;
    offs.forEach((f) => f());
  };
};
