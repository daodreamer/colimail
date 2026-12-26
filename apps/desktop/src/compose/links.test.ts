// @vitest-environment node
import { readFileSync } from "node:fs";

import { expect, test } from "vitest";

import { realLink, realText, safeLink, typedLink } from "./links";

/** `links.rs` reads the same ones. */
const cases = JSON.parse(
  readFileSync(new URL("../../../../crates/mail-render/tests/links.json", import.meta.url), "utf8"),
) as [string, string | null][];

test("links that were copied out of a message are found as in Rust", () => {
  expect(cases.length).toBeGreaterThan(30);
  for (const [address, wanted] of cases) {
    expect(realLink(address), address).toBe(wanted);
    // Nothing else can get into the text either.
    expect(safeLink(address), address).toBe(wanted);
  }
});

const LINK = "http://mail.localhost/link?https%3A%2F%2Fexample%2Ecom%2Fa";

test("only a text that is such an address becomes the real one", () => {
  expect(realText(`${LINK}\n`)).toBe("https://example.com/a");
  expect(typedLink(LINK)).toBe("https://example.com/a");
  expect(typedLink(LINK.replace("http://", ""))).toBe("https://example.com/a");
  for (const text of [`See ${LINK}`, "http://mail.localhost/message/1", " https://x.example ", "", " "]) {
    expect(realText(text)).toBe(text);
  }
});
