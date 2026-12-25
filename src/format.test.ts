import { expect, test } from "vitest";
import { areaIn, meter, shortcut, size, time } from "./format";
import { parseHash } from "./router";

test("times and sizes", () => {
  expect(time(65_900)).toBe("01:05");
  expect(time(3_725_000)).toBe("1:02:05");
  expect(size(2048)).toBe("2 KB");
  expect(size(1.5 * 1024 ** 3)).toBe("1.5 GB");
});

test("meters run from -60 dB to 0 dB", () => {
  expect(meter(0)).toBe(0);
  expect(meter(0.0001)).toBe(0);
  expect(meter(1.5)).toBe(1);
  expect(meter(0.1)).toBeCloseTo(2 / 3);
});

test("shortcuts need Ctrl or Alt, or a function key", () => {
  const key = (code: string, mods = {}) => shortcut({ code, ctrlKey: false, altKey: false, shiftKey: false, ...mods });
  expect(key("KeyR", { ctrlKey: true, altKey: true })).toBe("Ctrl+Alt+R");
  expect(key("KeyR", { shiftKey: true })).toBeNull();
  expect(key("F9")).toBe("F9");
  expect(key("ControlLeft", { ctrlKey: true })).toBeNull();
});

test("unknown pages show Record", () => {
  expect(parseHash("#/audio").page).toBe("audio");
  expect(parseHash("#/nope").page).toBe("record");
});

test("an area can be dragged any way and stays inside", () => {
  const box = { left: 100, top: 50, width: 200, height: 100 };
  expect(areaIn(box, [150, 75], [250, 125])).toEqual([0.25, 0.25, 0.5, 0.5]);
  expect(areaIn(box, [250, 125], [0, 0])).toEqual([0, 0, 0.75, 0.75]);
});
