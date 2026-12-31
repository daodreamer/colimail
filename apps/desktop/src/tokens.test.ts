// @vitest-environment node
// The colours in `styles.css` are readable on everything they are used on. Add new pairs here.
import { readFileSync } from "node:fs";

import { describe, expect, test } from "vitest";

const css = readFileSync(new URL("./styles.css", import.meta.url), "utf8").replace(
  /\/\*[\s\S]*?\*\//g,
  "",
);

/** The variables in the block with exactly these selectors. */
function block(...selectors: string[]): Map<string, string> {
  const found = [...css.matchAll(/([^{}]+)\{([^{}]*)\}/g)].filter(([, head = ""]) => {
    const list = (head.split(";").at(-1) ?? "").split(",").map((selector) => selector.trim());
    return list.join() === selectors.join();
  });
  const bodies = found.map(([, , body = ""]) => body).filter((body) => body.includes("--"));
  expect(bodies, `blocks for ${selectors.join()}`).toHaveLength(1);
  return new Map(
    [...(bodies[0] ?? "").matchAll(/--([\w-]+):\s*([^;]+);/g)].map(([, name = "", value = ""]) => [
      name,
      value.trim(),
    ]),
  );
}

const light = block(":root", ".on-card");
const dark = block(".dark", ".dark .on-card");
const ground = block(".on-ground", ".dark .on-ground");

function luminance(color: string): number {
  const [r = 0, g = 0, b = 0] = [1, 3, 5].map((at) => {
    const part = Number.parseInt(color.slice(at, at + 2), 16) / 255;
    return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(first: string, second: string): number {
  const [low = 0, high = 0] = [luminance(first), luminance(second)].sort((a, b) => a - b);
  return (high + 0.05) / (low + 0.05);
}

const each = (names: string[], surfaces: string[]) =>
  names.flatMap((name) => surfaces.map((surface) => [name, surface] as const));
const INKS = ["gray", "red", "orange", "gold", "green", "teal", "blue", "purple", "pink"].map(
  (name) => `ink-${name}`,
);
const MARKERS = ["yellow", "green", "teal", "blue", "pink"].map((name) => `marker-${name}`);
const TAGS = [1, 2, 3, 4, 5, 6].map((number) => `tag-${number}`);

const TEXT = [
  ...each(
    ["ground-foreground", "ground-muted", "ground-destructive"],
    ["ground", "ground-accent", "ground-selected"],
  ),
  ...each(["ground-primary-foreground"], ["ground-primary"]),
  ...each(["primary-foreground"], ["primary"]),
  ...each(["destructive-foreground"], ["destructive"]),
  ...each(["close-foreground"], ["close"]),
  ...each(
    ["foreground", "accent-foreground", "muted-foreground", "link", "destructive"],
    ["background", "list", "group", "accent", "muted", "selected"],
  ),
  ...each(TAGS, ["list", "group", "accent", "selected"]),
  // What the user can choose for text, in every combination, also on what is selected.
  ...each(["foreground", ...INKS], ["background", ...MARKERS]),
  // What was searched for.
  ...each(["foreground"], ["match"]),
];
const SHAPES = [
  ...each(["input"], ["background", "list", "group"]),
  ...each(["star", "unread-from", "unread-to"], ["list", "accent", "selected"]),
  ...each(["star"], ["background"]),
  ...each(["ground-star", "ground-muted", "ground-foreground"], ["ground", "ground-accent"]),
  ...each(["ring"], ["background", "list", "group", "selected"]),
];

describe.each([
  ["light", light],
  ["dark", dark],
])("in the %s theme", (_, colors) => {
  const color = (name: string) => {
    const value = colors.get(name);
    expect(value, `--${name}`).toMatch(/^#[0-9a-f]{6}$/);
    return value as string;
  };
  test.each(TEXT)("%s can be read as text on %s", (text, surface) => {
    expect(contrast(color(text), color(surface))).toBeGreaterThanOrEqual(4.5);
  });
  test.each(SHAPES)("%s can be seen on %s", (shape, surface) => {
    expect(contrast(color(shape), color(surface))).toBeGreaterThanOrEqual(3);
  });
});

test("both themes define the same colours, and components can use all of them", () => {
  expect([...dark.keys()]).toEqual([...light.keys()]);
  const theme = block("@theme inline");
  for (const [name, value] of light) {
    if (value.startsWith("#")) {
      expect(theme.get(`color-${name}`)).toBe(`var(--${name})`);
    }
  }
});

test("the ground only gives other variables the colours that are checked above", () => {
  const checked = new Set(["ground"]);
  for (const pair of [...TEXT, ...SHAPES]) {
    for (const name of pair.filter((item) => item.startsWith("ground"))) {
      checked.add(name);
    }
  }
  expect(ground.size).toBeGreaterThan(0);
  for (const [name, value] of ground) {
    expect(light.has(name), `--${name}`).toBe(true);
    expect(checked).toContain(/^var\(--([\w-]+)\)$/.exec(value)?.[1]);
  }
});

test("the contrast is calculated as WCAG defines it", () => {
  expect(contrast("#000000", "#ffffff")).toBeCloseTo(21);
  expect(contrast("#777777", "#ffffff")).toBeCloseTo(4.48, 2);
});
