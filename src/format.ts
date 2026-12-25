/** 3725000 ms → "1:02:05" */
export function time(ms: number): string {
  const s = Math.floor(ms / 1000);
  const two = (n: number) => String(n).padStart(2, "0");
  const [h, m] = [Math.floor(s / 3600), Math.floor(s / 60) % 60];
  return h ? `${h}:${two(m)}:${two(s % 60)}` : `${two(m)}:${two(s % 60)}`;
}

export function size(bytes: number): string {
  const units = ["KB", "MB", "GB", "TB"];
  let n = bytes / 1024;
  let u = 0;
  while (n >= 1000 && u < units.length - 1) [n, u] = [n / 1024, u + 1];
  return `${n.toFixed(n < 10 && u > 0 ? 1 : 0)} ${units[u]}`;
}

/** How full a level meter is, 0 to 1: -60 dB is empty, 0 dB is full. */
export function meter(peak: number): number {
  return peak <= 0 ? 0 : Math.min(1, Math.max(0, 1 + (20 * Math.log10(peak)) / 60));
}

/** The shortcut a key press makes, like "Ctrl+Alt+R". Null until there's a key that works as one. */
export function shortcut(e: Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey">): string | null {
  const key = /^(?:Key([A-Z])|Digit([0-9])|(F[0-9]{1,2}))$/.exec(e.code);
  if (!key) return null;
  const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift"].filter(Boolean);
  // A plain letter, or one with Shift, would no longer type anywhere.
  if (!key[3] && !e.ctrlKey && !e.altKey) return null;
  return [...mods, key[1] ?? key[2] ?? key[3]].join("+");
}

/** The area between two points, as parts (0 to 1) of the box they're in. */
export function areaIn(box: { left: number; top: number; width: number; height: number }, a: [number, number], b: [number, number]): [number, number, number, number] {
  const part = (v: number, from: number, size: number) => Math.min(1, Math.max(0, (v - from) / size));
  const [x1, x2] = [part(a[0], box.left, box.width), part(b[0], box.left, box.width)].sort((p, q) => p - q);
  const [y1, y2] = [part(a[1], box.top, box.height), part(b[1], box.top, box.height)].sort((p, q) => p - q);
  return [x1, y1, x2 - x1, y2 - y1];
}
