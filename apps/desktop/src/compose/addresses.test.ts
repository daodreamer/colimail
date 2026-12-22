// @vitest-environment node
import { expect, test } from "vitest";

import { addRecipients, formatRecipient, isValidAddress, parseRecipients } from "./addresses";

const short = (text: string) =>
  parseRecipients(text).map(({ name, address, isValid }) =>
    [name, address, ...(isValid ? [] : ["invalid"])].filter((item) => item !== null).join("|"),
  );

test("one address in every usual form", () => {
  expect(short("a@example.com")).toEqual(["a@example.com"]);
  expect(short("<a@example.com>")).toEqual(["a@example.com"]);
  expect(short("mailto:a@example.com")).toEqual(["a@example.com"]);
  expect(short("Ann Lee <a@example.com>")).toEqual(["Ann Lee|a@example.com"]);
  expect(short('"Lee, Ann" <a@example.com>')).toEqual(["Lee, Ann|a@example.com"]);
  expect(short('"Ann \\"Al\\" Lee" <a@example.com>')).toEqual(['Ann "Al" Lee|a@example.com']);
  expect(short("张三 <zhang@example.com>")).toEqual(["张三|zhang@example.com"]);
  expect(short("张三\tzhang@example.com")).toEqual(["张三|zhang@example.com"]);
  expect(short("a@example.com <a@example.com>")).toEqual(["a@example.com"]);
});

test("several addresses, however they are separated", () => {
  const both = ["a@example.com", "b@example.com"];
  for (const text of [
    "a@example.com, b@example.com",
    "a@example.com;b@example.com;",
    "a@example.com\r\n\r\nb@example.com\n",
    "a@example.com b@example.com",
    "<a@example.com><b@example.com>",
    "a@example.com，b@example.com",
    "a@example.com；b@example.com",
    "a@example.com、b@example.com",
  ]) {
    expect(short(text), text).toEqual(both);
  }
  expect(short('"Lee, Ann" <a@example.com>, 李四 <b@example.com>\nc@example.com')).toEqual([
    "Lee, Ann|a@example.com",
    "李四|b@example.com",
    "c@example.com",
  ]);
  expect(short(" ,;\n")).toEqual([]);
});

test("full-width characters from an input method", () => {
  expect(short("ａｎｎ＠ｅｘａｍｐｌｅ．ｃｏｍ")).toEqual(["ann@example.com"]);
  expect(short("张三＜a＠example。com＞")).toEqual(["张三|a@example.com"]);
  expect(short("“李，四”<b@example.com>")).toEqual(["李，四|b@example.com"]);
});

test("what is not an address stays visible as such", () => {
  expect(short("Ann, b@example.com")).toEqual(["Ann|invalid", "b@example.com"]);
  expect(short("Ann <nowhere>")).toEqual(["Ann|nowhere|invalid"]);
  // A quote without its end does not swallow the rest.
  expect(short('"Ann, b@example.com')).toEqual(['"Ann|invalid', "b@example.com"]);
});

test("valid addresses", () => {
  for (const good of ["a.b+c@sub.example.com", "o'neil@example.co", "x@例子.中国", "a@xn--fsq.com"]) {
    expect(isValidAddress(good), good).toBe(true);
  }
  for (const bad of [
    "",
    "a",
    "@example.com",
    "a@",
    "a@example",
    "a@b@example.com",
    "a..b@example.com",
    ".a@example.com",
    "a b@example.com",
    "a@-example.com",
    "a@example..com",
    "a@127.0.0.1",
    "张三@example.com",
    `${"a".repeat(65)}@example.com`,
  ]) {
    expect(isValidAddress(bad), bad).toBe(false);
  }
});

test("a recipient survives being edited", () => {
  const text = 'Ann <a@example.com>, "Lee, \\"B\\"" <b@example.com>, 王五 <c@example.com>, wrong';
  for (const recipient of parseRecipients(text)) {
    expect(parseRecipients(formatRecipient(recipient))).toEqual([recipient]);
  }
});

test("nobody is added twice", () => {
  const list = parseRecipients("Ann <a@example.com>");
  const result = addRecipients(list, parseRecipients("A@Example.com, b@example.com"));
  expect(result.map(({ address }) => address)).toEqual(["a@example.com", "b@example.com"]);
});
