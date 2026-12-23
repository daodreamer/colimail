import { expect, test } from "vitest";

import { defaults, parseSettings } from "./settings";

test("damaged or unknown stored settings fall back to the defaults", () => {
  expect(parseSettings(null)).toEqual(defaults);
  expect(parseSettings("not json")).toEqual(defaults);
  expect(parseSettings("[1]")).toEqual(defaults);
  expect(
    parseSettings(JSON.stringify({ theme: "blue", language: "zh", sidebarWidth: -5, listWidth: 500 })),
  ).toEqual({ ...defaults, language: "zh", listWidth: 500 });
});

test("folded accounts are a list of IDs or nothing", () => {
  const stored = (collapsedAccounts: unknown) =>
    parseSettings(JSON.stringify({ collapsedAccounts })).collapsedAccounts;
  expect(stored([3, 1])).toEqual([3, 1]);
  for (const bad of [undefined, 3, "1", {}, [1, "2"], [null], [1.5]]) {
    expect(stored(bad)).toEqual([]);
  }
});
