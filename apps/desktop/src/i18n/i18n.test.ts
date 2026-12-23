// @vitest-environment node
import { readFileSync } from "node:fs";

import { expect, test } from "vitest";

import { en } from "./en";
import { errorMessage, resolveLocale, translator } from "./index";
import { zh } from "./zh";

test("the language follows the setting, or else the first known system language", () => {
  expect(resolveLocale("zh", ["en-US"])).toBe("zh");
  expect(resolveLocale("system", ["de-DE", "zh-TW", "en"])).toBe("zh");
  expect(resolveLocale("system", ["EN-gb"])).toBe("en");
  expect(resolveLocale("system", ["fr"])).toBe("en");
  expect(resolveLocale("system", [])).toBe("en");
});

test("values are put into the text, and missing ones stay visible", () => {
  const t = translator("zh");
  expect(t("folders.unread", { count: 3 })).toBe("3 封未读");
  expect(translator("en")("app.version")).toBe("Version {version}");
});

test("every error code that Rust can send has a text in each language", () => {
  const source = readFileSync(
    new URL("../../../../crates/mail-engine/src/error.rs", import.meta.url),
    "utf8",
  );
  // Every string in `fn code`, wherever rustfmt puts it.
  const body = source.slice(source.indexOf("pub fn code("));
  const end = body.indexOf("\n    }\n");
  const updates = readFileSync(
    new URL("../../src-tauri/src/updates.rs", import.meta.url),
    "utf8",
  );
  const strings = [
    ...body.slice(0, end).matchAll(/"([a-z_]+)"/g),
    ...updates.matchAll(/"(update_[a-z_]+)"/g),
  ];
  const codes = strings.map((match) => match[1] as string);
  expect(codes).toContain("update_untrusted");
  expect(codes).toContain("server_unreachable");
  expect(codes.length).toBeGreaterThan(20);
  for (const code of codes) {
    expect(Object.keys(en)).toContain(`error.${code}`);
  }
  // `zh` must have the same keys, which TypeScript checks; this also catches empty texts.
  for (const text of [...Object.values(en), ...Object.values(zh)]) {
    expect(text.trim()).not.toBe("");
  }
});

test("unknown error codes get a general text", () => {
  const t = translator("en");
  expect(errorMessage(t, "no_such_code")).toBe("Something went wrong.");
  expect(errorMessage(t, { code: "login_refused" })).toBe("The server refused the sign-in.");
  expect(errorMessage(t, new Error("x"))).toBe("Something went wrong.");
});
