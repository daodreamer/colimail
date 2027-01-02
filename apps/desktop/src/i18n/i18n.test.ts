// @vitest-environment node
import { readFileSync } from "node:fs";

import { describe, expect, test } from "vitest";

import { en } from "./en";
import { errorMessage, resolveLocale, translator, type MessageKey } from "./index";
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
  const inCrate = (name: string) => {
    const source = readFileSync(
      new URL(`../../../../crates/${name}/src/error.rs`, import.meta.url),
      "utf8",
    ).replaceAll("\r\n", "\n");
    // Every string in `fn code`, wherever rustfmt puts it.
    const body = source.slice(source.indexOf("pub fn code("));
    return [...body.slice(0, body.indexOf("\n    }\n")).matchAll(/"([a-z_]+)"/g)];
  };
  const updates = readFileSync(
    new URL("../../src-tauri/src/updates.rs", import.meta.url),
    "utf8",
  );
  const strings = [
    ...inCrate("mail-engine"),
    ...inCrate("user-session"),
    ...updates.matchAll(/"(update_[a-z_]+)"/g),
  ];
  const codes = strings.map((match) => match[1] as string);
  expect(codes).toContain("update_untrusted");
  expect(codes).toContain("server_unreachable");
  expect(codes).toContain("sign_in_code_rejected");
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
  expect(errorMessage(t, "no_such_code")).toBe("Unknown error");
  expect(errorMessage(t, { code: "login_refused" })).toBe("Authentication failed");
  expect(errorMessage(t, new Error("x"))).toBe("Unknown error");
});

/** This one never goes into another text. */
const WITH_ADVICE = "error.sign_in_too_often";

/** What Google and Microsoft give access to takes two sentences. */
const WITH_SENTENCES = "add.access";

/** Warnings that must never be shortened away. */
const LOSSES: Record<"en" | "zh", Partial<Record<MessageKey, RegExp>>> = {
  en: {
    "confirm.text": /cannot be undone/,
    "folder.messages.gone": /cannot be restored/,
    "template.gone": /restored once deleted/,
    "discard.text": /forever/,
    "account.removeHint": /forever/,
    "startOver.text": /forever/,
    "close.text": /will be lost/,
    "master.warnForgotten": /Cannot be recovered/,
    "outbox.repeatHint": /twice/,
    "oldDrafts.text": /restored once deleted/,
    "oldDrafts.unreadable": /restored once deleted/,
    "outbox.searching": /Not sure if sent/,
    "outbox.notFound": /Not sure if sent/,
    "outbox.unknown": /Not sure if sent/,
  },
  zh: {
    "confirm.text": /无法恢复/,
    "folder.messages.gone": /无法恢复/,
    "template.gone": /无法恢复/,
    "discard.text": /永久删除/,
    "account.removeHint": /永久删除/,
    "startOver.text": /永久删除/,
    "close.text": /将丢失/,
    "master.warnForgotten": /无法找回/,
    "outbox.repeatHint": /两封/,
    "oldDrafts.text": /无法恢复/,
    "oldDrafts.unreadable": /无法恢复/,
    "outbox.searching": /不确定是否已发出/,
    "outbox.notFound": /不确定是否已发出/,
    "outbox.unknown": /不确定是否已发出/,
  },
};

/** The rules for the texts of the interface. */
describe.each(Object.entries({ en, zh }))("the texts in %s", (language, texts) => {
  test("are phrases or one sentence without a full stop, and a reason is the end", () => {
    for (const [key, text] of Object.entries(texts)) {
      // Placeholders, ellipses, versions and addresses are not sentences.
      const words = text.replace(/\{\w+\}/g, "x").replace(/\.{3}/g, "…");
      if (key !== WITH_SENTENCES) {
        expect(words, key).not.toMatch(/。|\.(\s|$)/);
      }
      expect(text, key).not.toMatch(/\{reason\}[^]/);
    }
  });

  test("has the same values as the other language", () => {
    const values = (text: string) => (text.match(/\{\w+\}/g) ?? []).sort();
    expect(Object.keys(texts).sort()).toEqual(Object.keys(en).sort());
    for (const [key, text] of Object.entries(texts)) {
      expect([key, values(text)]).toEqual([key, values(en[key as MessageKey])]);
    }
  });

  test("reasons are phrases, because they go into other texts", () => {
    for (const [key, text] of Object.entries(texts)) {
      if (key.startsWith("error.") && key !== WITH_ADVICE) {
        expect(text, key).not.toMatch(/[，。；！？!?…]|[,:] |\{reason\}/);
      }
    }
  });

  test("what would be lost is still said", () => {
    const words = language === "zh" ? LOSSES.zh : LOSSES.en;
    for (const [key, word] of Object.entries(words)) {
      expect(texts[key as MessageKey], key).toMatch(word);
    }
  });
});
