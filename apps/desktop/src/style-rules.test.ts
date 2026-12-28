// @vitest-environment node
// Rules for the look that are easy to break without noticing (DESIGN.md section 15.2).
import { readdirSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

import { expect, test } from "vitest";

import { INKS, MARKERS } from "./compose/palette";

const root = fileURLToPath(new URL(".", import.meta.url));
const sources = readdirSync(root, { recursive: true, encoding: "utf8" })
  .map((name) => name.replaceAll("\\", "/"))
  .filter((name) => /\.tsx?$/.test(name) && !/\.test\.tsx?$/.test(name) && !/^bindings\//.test(name))
  .map((name) => ({ name, text: readFileSync(`${root}/${name}`, "utf8") }));

const UTILITY =
  "bg|text|border(?:-[xytrbles])?|fill|stroke|ring|ring-offset|outline|shadow|inset-shadow|drop-shadow|accent|caret|decoration|divide(?:-[xy])?|placeholder|from|via|to";
const PALETTE =
  "slate|gray|zinc|neutral|stone|mauve|olive|mist|taupe|red|orange|amber|yellow|lime|green|emerald|teal|cyan|sky|blue|indigo|violet|purple|fuchsia|pink|rose";

const FORBIDDEN = {
  // The Chinese font of Windows has no such weight and shows it as normal.
  "a weight of 500": /\bfont-(?:medium|\[500\])|font-?weight["']?\s*:\s*["']?500/i,
  "a colour of Tailwind": new RegExp(
    `(?<![\\w-])(?:${UTILITY})-(?:(?:${PALETTE})-\\d{2,3}|black|white)(?![\\w-])`,
  ),
  "a fixed colour":
    /(?<![\w&/])#(?:[0-9a-f]{8}|[0-9a-f]{6}|[0-9a-f]{3,4})\b|\b(?:rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(\s*[\d.]/i,
};

const breaks = (text: string) =>
  Object.entries(FORBIDDEN)
    .filter(([, pattern]) => pattern.test(text))
    .map(([rule]) => rule);

test("no source uses a weight of 500, a colour of Tailwind or a fixed colour", () => {
  expect(sources.length).toBeGreaterThan(60);
  // What recipients see on white, which has nothing to do with the theme.
  const own = sources.filter(({ name }) => name !== "compose/palette.ts");
  const found = own.flatMap(({ name, text }) =>
    text
      .split("\n")
      .flatMap((line, index) => breaks(line).map((rule) => `${name}:${index + 1}: ${rule}`)),
  );
  expect(found).toEqual([]);
});

test("the light theme shows the colours of text as they are sent", () => {
  const css = readFileSync(`${root}/styles.css`, "utf8");
  const light = css.slice(0, css.indexOf("\n}\n"));
  for (const [kind, colors] of Object.entries({ ink: INKS, marker: MARKERS })) {
    for (const [name, value] of Object.entries(colors)) {
      expect(light).toContain(`--${kind}-${name}: ${value};`);
      expect(css).toContain(`[data-${kind}="${name}"]`);
    }
  }
});

test("only `motion.ts` moves things frame by frame", () => {
  const found = sources.filter(({ text }) => /\brequestAnimationFrame\b|\.animate\??\.?\(/.test(text));
  expect(found.map(({ name }) => name)).toEqual(["motion.ts"]);
});

test("there is only one modal dialog, which has the buttons of the window", () => {
  const found = sources.filter(({ text }) => /<dialog\b|\bshowModal\b/.test(text.replace(/^\s*(\/\/|\*).*$/gm, "")));
  expect(found.map(({ name }) => name)).toEqual(["components/dialog.tsx"]);
});

// WebKit scrolled it to the first focus while a sheet was still below the window, so the sheet went
// past its place and jumped back. There is no layout in these tests that could show that.
test("the dialog around a sheet cannot be scrolled, not even by the focus", () => {
  const dialog = sources.find(({ name }) => name === "components/dialog.tsx");
  const classes = /<dialog\s[\s\S]*?className="([^"]*)"/.exec(dialog?.text ?? "")?.[1]?.split(" ");
  expect(classes).toContain("overflow-clip");
  expect(classes?.filter((one) => /^overflow-/.test(one))).toEqual(["overflow-clip"]);
});

test("dialogs leave scrolling to `Dialog`, except for the list of folders", () => {
  const users = sources.filter(({ text }) => /<(?:Account)?Dialog\b/.test(text));
  expect(users.length).toBeGreaterThan(12);
  const found = users.filter(({ text }) => /\bsticky\b|\bscroll-p[bty]?-/.test(text));
  expect(found.map(({ name }) => name)).toEqual([]);
  // `Compose.tsx` is also the page around its dialogs.
  const scrolling = users.filter(({ text }) => /overflow-(?:y-)?(?:auto|scroll)/.test(text));
  expect(scrolling.map(({ name }) => name).sort()).toEqual([
    "components/move-dialog.tsx",
    "compose/Compose.tsx",
  ]);
});

test("notices do not scroll for themselves, because the area around them does", () => {
  const users = sources.filter(({ text }) => /<Notice>/.test(text));
  expect(users.map(({ name }) => name).sort()).toEqual([
    "components/failures.tsx",
    "components/notices.tsx",
    "components/outbox.tsx",
    "components/stray-drafts.tsx",
    "components/unsaved-files.tsx",
    "components/updates.tsx",
  ]);
  const area = /overflow-y-auto/g;
  expect(users.flatMap(({ name, text }) => (text.match(area) ?? []).map(() => name))).toEqual([
    "components/notices.tsx",
  ]);
  expect(users.filter(({ text }) => /(?<!@container flex )\bmax-h-/.test(text))).toEqual([]);
});

test("the styles only have fixed colours where the variables are defined", () => {
  const css = readFileSync(`${root}/styles.css`, "utf8");
  const rules = css.slice(css.indexOf("@theme inline"));
  expect(rules.length).toBeLessThan(css.length);
  expect(rules.split("\n").filter((line) => breaks(line).length > 0)).toEqual([]);
});

test("these rules find what they are for", () => {
  for (const text of [
    'className="font-medium"',
    "font-weight: 500;",
    "hover:text-amber-500",
    "backdrop:bg-black/40",
    "bg-white",
    "border-l-red-200",
    'color: "#fff"',
    "bg-[#0f3b45]",
    "rgb(3 16 20 / 0.45)",
  ]) {
    expect(breaks(text), text).toHaveLength(1);
  }
  for (const text of [
    "bg-primary/90 text-ground-muted font-semibold",
    'className="whitespace-nowrap"',
    "https://example.com/#added",
    "colimail/issues/#123",
  ]) {
    expect(breaks(text), text).toEqual([]);
  }
});

// The browser writes titles and addresses of pages to its history, which is not encrypted
// (DESIGN.md section 7). What the user reads and writes must not get there.
test("no page changes its title or its address", () => {
  const changes = /document\s*\.\s*title|<title\b|\bhistory\s*\.|\.(?:push|replace)State\b|\blocation\s*\.\s*(?:hash|search|href|assign|replace)\b/;
  expect(sources.filter(({ text }) => changes.test(text)).map(({ name }) => name)).toEqual([]);
  for (const page of ["index.html", "compose.html"]) {
    const html = readFileSync(`${root}/../${page}`, "utf8");
    expect(html).toMatch(/<title>Colimail( v2 Dev)?<\/title>/);
  }
});
