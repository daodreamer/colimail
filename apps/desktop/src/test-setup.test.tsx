// @vitest-environment happy-dom
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";

afterEach(cleanup);

const seen: string[] = [];

/** What a test does that is given up because it takes too long. */
async function goOn(text: string) {
  await screen.findByText(text, {}, { timeout: 4000 });
  seen.push("found");
}

test("a test that is over", () => {
  void goOn("The next page");
  void waitFor(() => expect(seen).toContain("ready"), { timeout: 4000 }).then(() => seen.push("waited"));
});

test("does nothing in the page of the next one", async () => {
  render(<p>The next page</p>);
  seen.push("ready");
  // These wait longer than the others, which look at the page at the same times.
  await goOn("The next page");
  await waitFor(() => expect(seen).toContain("found"));
  expect(seen).toEqual(["ready", "found"]);
});
