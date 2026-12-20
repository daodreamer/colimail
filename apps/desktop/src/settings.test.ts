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
