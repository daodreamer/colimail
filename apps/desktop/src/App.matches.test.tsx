// What is marked in the results always belongs to what is in the search box.
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test } from "vitest";

import { App } from "./App";
import type { MessageRow } from "./bindings/MessageRow";
import { ROW_HEIGHT } from "./panes/ListRow";
import { MAIL_EVENT } from "./queries";
import { changed, client, message, searchFor, searchNow, serve } from "./test-app";

/** As Rust answers, for queries that are one word in lower case. */
function found(rows: MessageRow[], query: string): MessageRow[] {
  return rows.map((row) => {
    const at = row.subject?.toLowerCase().indexOf(query) ?? -1;
    const subject: [number, number][] = at === -1 ? [] : [[at, at + query.length]];
    return { ...row, matches: { subject, preview: [], from: [], to: [], cc: [] } };
  });
}

const marked = () =>
  [...document.querySelectorAll("[data-match]")].map((element) => element.textContent);

/** Remembers everything that was marked for a moment, with what was in the box. */
function watch() {
  const seen: { box: string; marked: string[] }[] = [];
  const box = screen.getByRole("searchbox") as HTMLInputElement;
  const look = () => {
    const now = marked().map(String);
    if (now.length > 0) {
      seen.push({ box: box.value.trim(), marked: now });
    }
  };
  const observer = new MutationObserver(look);
  observer.observe(document.body, { subtree: true, childList: true, characterData: true });
  return { seen, stop: () => observer.disconnect() };
}

test("another word is never shown with the marks of the last one", async () => {
  const rows = [message(1, "Red apple pie"), message(2, "Apple and red wine")];
  const waiting = new Map<string, () => void>();
  serve({ messages: { 10: rows }, search: (query) => found(rows, query) });
  // Searches end when the test says so, in any order.
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } })
    .__TAURI_INTERNALS__;
  type Invoke = (command: string, args: { query: string }, options?: unknown) => Promise<unknown>;
  const { invoke } = internals;
  let isHeld = false;
  internals.invoke = async (command, args, options) => {
    if (isHeld && command === "query_search") {
      await new Promise<void>((resolve) => waiting.set(args.query, resolve));
    }
    return invoke(command, args, options);
  };
  render(<App client={client()} />);
  await screen.findByText("Red apple pie");
  const { seen, stop } = watch();

  searchNow("apple");
  await waitFor(() => expect(marked()).toEqual(["apple", "Apple"]));

  isHeld = true;
  searchFor("appl");
  // The rows stay, without marks, before the next search has even begun.
  expect(marked()).toEqual([]);
  expect(screen.getByText("Red apple pie")).toBeTruthy();
  // Typed back in time.
  searchFor("apple ");
  expect(marked()).toEqual(["apple", "Apple"]);

  searchNow("red");
  await waitFor(() => expect(waiting.has("red")).toBe(true));
  expect(marked()).toEqual([]);
  searchNow("wine");
  await waitFor(() => expect(waiting.has("wine")).toBe(true));
  await act(async () => waiting.get("wine")?.());
  await waitFor(() => expect(marked()).toEqual(["wine"]));
  // The answer that nobody waits for any more.
  await act(async () => waiting.get("red")?.());
  expect(marked()).toEqual(["wine"]);

  await act(async () => {});
  stop();
  expect(seen.length).toBeGreaterThan(0);
  for (const { box, marked } of seen) {
    expect(marked.map((text) => text.toLowerCase())).toEqual(marked.map(() => box));
  }
});

test("marks follow when the results change or are scrolled", async () => {
  let rows = Array.from({ length: 300 }, (_, index) => message(index + 1, `Mail ${index} report`));
  serve({ messages: { 10: [] }, search: (query) => found(rows, query) });
  render(<App client={client()} />);
  await screen.findByRole("searchbox");
  searchNow("report");
  await waitFor(() => expect(marked().length).toBeGreaterThan(0));
  const { seen, stop } = watch();

  // A longer beginning moves the place in the same row.
  rows = [message(1, "Weekly mail 0 REPORT"), ...rows.slice(1)];
  await act(() => emit(MAIL_EVENT, { ...changed, messages: [1] }));
  await waitFor(() => expect(marked()).toContain("REPORT"));

  const list = screen.getByRole("listbox");
  list.scrollTop = 250 * ROW_HEIGHT;
  fireEvent.scroll(list);
  await screen.findByRole("option", { name: /Mail 250 report/ });
  const options = [...document.querySelectorAll("[role=option]")];
  expect(options.length).toBeGreaterThan(0);
  await waitFor(() => expect(marked()).toHaveLength(document.querySelectorAll("[role=option]").length));
  await act(async () => {});
  stop();
  for (const { marked } of seen) {
    expect(new Set(marked.map((text) => text.toLowerCase()))).toEqual(new Set(["report"]));
  }
});

test("a folder has no marks after a search", async () => {
  const rows = [message(1, "Apple")];
  const calls = serve({ messages: { 10: rows }, search: (query) => found(rows, query) });
  render(<App client={client()} />);
  await screen.findByText("Apple");
  const box = searchNow("apple");
  await waitFor(() => expect(marked()).toEqual(["Apple"]));
  const read = calls.filter(({ command }) => command === "query_rows");
  expect(read.map(({ args }) => args)).toEqual([{ ids: [1], query: "apple" }]);
  fireEvent.keyDown(box, { key: "Escape" });
  await waitFor(() => expect(screen.queryByText(/^Found/)).toBeNull());
  expect(await screen.findByText("Apple")).toBeTruthy();
  expect(marked()).toEqual([]);
});
