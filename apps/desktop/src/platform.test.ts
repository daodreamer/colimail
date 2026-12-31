import { afterEach, expect, test, vi } from "vitest";

import { platform } from "./platform";
import { ariaKey, attachKey, composeKey, deleteKey, searchKey, settingsKey, shortcutFor } from "./shortcuts";

const AGENTS = {
  windows: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/143.0 Edg/143.0",
  macos: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
  linux: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0",
} as const;
const runOn = (name: keyof typeof AGENTS) =>
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(AGENTS[name]);

afterEach(() => vi.restoreAllMocks());

test("the system is known from the browser", () => {
  for (const name of ["windows", "macos", "linux"] as const) {
    runOn(name);
    expect(platform()).toBe(name);
  }
});

test("shortcuts and their names follow the system", () => {
  const press = (init: KeyboardEventInit) => shortcutFor(new KeyboardEvent("keydown", init));
  runOn("windows");
  expect([searchKey(), composeKey(), settingsKey(), deleteKey()]).toEqual([
    "Ctrl+F",
    "Ctrl+N",
    "Ctrl+,",
    "Del",
  ]);
  expect([ariaKey(searchKey()), ariaKey(attachKey())]).toEqual(["Control+F", "Control+Shift+A"]);
  expect(press({ key: "f", ctrlKey: true })).toBe("search");
  expect(press({ key: "f", metaKey: true })).toBeUndefined();
  expect(press({ key: "Backspace" })).toBeUndefined();
  runOn("macos");
  expect([searchKey(), composeKey(), settingsKey(), deleteKey()]).toEqual(["⌘F", "⌘N", "⌘,", "⌫"]);
  expect([ariaKey(searchKey()), ariaKey(attachKey())]).toEqual(["Meta+F", "Shift+Meta+A"]);
  expect(press({ key: "f", metaKey: true })).toBe("search");
  expect(press({ key: "f", ctrlKey: true })).toBeUndefined();
  // macOS takes this one for full screen.
  expect(press({ key: "f", metaKey: true, ctrlKey: true })).toBeUndefined();
  expect(press({ key: "Backspace" })).toBe("delete");
});
