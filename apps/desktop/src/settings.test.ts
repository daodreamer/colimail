import { afterEach, expect, test } from "vitest";

import { defaults, getSettings, parseSettings, reloadSettings, updateSettings } from "./settings";

afterEach(() => {
  localStorage.clear();
  reloadSettings();
});

test("damaged or unknown stored settings fall back to the defaults", () => {
  expect(parseSettings(null)).toEqual(defaults);
  expect(parseSettings("not json")).toEqual(defaults);
  expect(parseSettings("[1]")).toEqual(defaults);
  expect(
    parseSettings(JSON.stringify({ theme: "blue", language: "zh", sidebarWidth: -5, listWidth: 500 })),
  ).toEqual({ ...defaults, language: "zh", listWidth: 500 });
});

test("only what differs from the defaults is stored", () => {
  const stored = () => JSON.parse(localStorage.getItem("colimail.settings") ?? "null");
  updateSettings({ theme: "dark" });
  expect(stored()).toEqual({ theme: "dark" });
  // A width that is dragged there is a choice, whatever it is.
  updateSettings({ listWidth: 372, collapsedAccounts: [2] });
  expect(stored()).toEqual({ theme: "dark", listWidth: 372, collapsedAccounts: [2] });
  reloadSettings();
  expect(getSettings()).toEqual({ ...defaults, theme: "dark", listWidth: 372, collapsedAccounts: [2] });
  updateSettings({ theme: "system", listWidth: defaults.listWidth, collapsedAccounts: [] });
  expect(stored()).toEqual({});
});

test("the former width of the list is not a choice if it was stored with everything else", () => {
  const before = { ...defaults, conversations: false, listWidth: 372 };
  expect(parseSettings(JSON.stringify(before))).toEqual({ ...defaults, conversations: false });
  expect(parseSettings(JSON.stringify({ ...before, listWidth: 400 })).listWidth).toBe(400);
});

test("folded accounts are a list of IDs or nothing", () => {
  const stored = (collapsedAccounts: unknown) =>
    parseSettings(JSON.stringify({ collapsedAccounts })).collapsedAccounts;
  expect(stored([3, 1])).toEqual([3, 1]);
  for (const bad of [undefined, 3, "1", {}, [1, "2"], [null], [1.5]]) {
    expect(stored(bad)).toEqual([]);
  }
});
