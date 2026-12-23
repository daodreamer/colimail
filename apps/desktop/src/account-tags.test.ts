import { expect, test } from "vitest";

import { accountTags } from "./account-tags";

/** The names for accounts with the IDs 1, 2, 3 and so on. */
const names = (...emails: string[]) =>
  [...accountTags(emails.map((email, index) => ({ id: index + 1, email }))).values()].map(
    ({ name }) => name,
  );

test("different domains give the names", () => {
  expect(names("zhixia@northquay.example", "lin@postbox.example")).toEqual([
    "northquay",
    "postbox",
  ]);
});

test("accounts of the same domain are called like the part before the @", () => {
  expect(names("ann@gmail.com", "ben@GMAIL.com", "ann@postbox.example")).toEqual([
    "ann",
    "ben",
    "postbox",
  ]);
});

test("accounts with the same domain and the same first part show the whole address", () => {
  expect(names("ann@mail.example", "ann@mail.test", "ben@mail.example")).toEqual([
    "ann@mail.example",
    "ann@mail.test",
    "ben",
  ]);
});

test("a longer name never becomes the name of another account", () => {
  expect(names("postbox@mail.example", "ann@mail.example", "ben@postbox.example")).toEqual([
    "postbox@mail.example",
    "ann",
    "postbox",
  ]);
});

test("colours follow the IDs and start over after the sixth account", () => {
  const ids = [70, 10, 30, 20, 50, 40, 60];
  const tags = accountTags(ids.map((id) => ({ id, email: `a@domain${id}.example` })));
  expect([10, 20, 30, 40, 50, 60, 70].map((id) => tags.get(id)?.color)).toEqual([
    1, 2, 3, 4, 5, 6, 1,
  ]);
  expect(tags.get(70)?.name).toBe("domain70");
});

test("Chinese domains work like others", () => {
  expect(names("lin@例子.中国", "wang@邮局.example", "li@邮局.中国")).toEqual([
    "例子",
    "wang",
    "li",
  ]);
});

test("there may be no accounts, and an address may be damaged", () => {
  expect(names()).toEqual([]);
  expect(names("", "ann")).toEqual(["", "ann"]);
});
