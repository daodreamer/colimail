import { afterEach, expect, test, vi } from "vitest";

import { hidePointerFocus } from "./pointer-focus";

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/143.0 Edg/143.0";
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0";

let stop = () => {};
afterEach(() => {
  stop();
  vi.restoreAllMocks();
});

const start = (userAgent: string) => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);
  stop = hidePointerFocus();
};
const isMarked = () => document.documentElement.hasAttribute("data-pointer");
const click = () => document.body.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
const press = (key: string, more?: KeyboardEventInit) =>
  document.body.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, ...more }));

test("on macOS, the focus has no frame while the mouse is used", () => {
  start(MAC);
  expect(isMarked()).toBe(false);
  click();
  expect(isMarked()).toBe(true);
  press(",", { metaKey: true });
  expect(isMarked()).toBe(true);
  press("Tab");
  expect(isMarked()).toBe(false);
});

test.each([WINDOWS, LINUX])("the other systems are left alone: %s", (userAgent) => {
  start(userAgent);
  click();
  expect(isMarked()).toBe(false);
});
