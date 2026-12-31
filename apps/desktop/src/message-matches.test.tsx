// What was searched for is marked in the open message, as long as it is what the results are for.
import { readFileSync } from "node:fs";

import { render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "./App";
import { client, message, searchFor, searchNow, serve } from "./test-app";

/** Those of the browser, which are not in the tests. */
const highlights = new Map<string, FakeHighlight>();
class FakeRange {
  startContainer!: Node;
  startOffset!: number;
  endOffset!: number;
  constructor(init: StaticRangeInit) {
    Object.assign(this, init);
  }
}
class FakeHighlight {
  ranges: FakeRange[];
  constructor(...ranges: FakeRange[]) {
    this.ranges = ranges;
  }
}
const textsOf = (highlight: FakeHighlight | undefined) =>
  highlight?.ranges.map(({ startContainer, startOffset, endOffset }) =>
    startContainer.nodeValue?.slice(startOffset, endOffset),
  );

beforeEach(() => {
  highlights.clear();
  vi.stubGlobal("CSS", { highlights });
  vi.stubGlobal("Highlight", FakeHighlight);
  vi.stubGlobal("StaticRange", FakeRange);
});
afterEach(() => vi.unstubAllGlobals());

type Invoke = (command: string, args: Record<string, unknown>, options?: unknown) => Promise<unknown>;

/** Answers the two commands, for queries that are one word in lower case. */
function serveMatches(text: string, hasHtml: boolean) {
  const rows = [message(1, "Red apple pie"), message(2, "Apple and red wine")];
  serve({ messages: { 10: rows }, search: () => rows });
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } })
    .__TAURI_INTERNALS__;
  const { invoke } = internals;
  const marked: [number, string][] = [];
  internals.invoke = async (command, args, options) => {
    if (command === "action_mark_matches") {
      marked.push([args.messageId as number, args.query as string]);
      return null;
    }
    if (command === "query_text_matches") {
      const found = [...(args.text as string).matchAll(new RegExp(args.query as string, "gi"))];
      return found.map((match) => [match.index, match.index + match[0].length]);
    }
    const answer = await invoke(command, args, options);
    return command === "query_message" ? { ...(answer as object), text, hasHtml } : answer;
  };
  return marked;
}

const open = async (name: RegExp) => {
  const row = await screen.findByRole("option", { name });
  row.click();
  await screen.findByRole("article");
};

test("the frame of a message has marks only for the search that found it", async () => {
  const marked = serveMatches("", true);
  render(<App client={client()} />);
  await open(/Red apple pie/);
  await screen.findByTitle("Message");
  expect(marked).toEqual([]);

  searchNow("apple");
  await screen.findByText(/^Found/);
  await open(/Red apple pie/);
  await waitFor(() => expect(marked).toEqual([[1, "apple"]]));
  const frame = document.querySelector("iframe");

  // Nothing is loaded again while the user types.
  searchFor("appl");
  await waitFor(() => expect(marked.at(-1)).toEqual([1, ""]));
  searchFor("apple");
  await waitFor(() => expect(marked.at(-1)).toEqual([1, "apple"]));
  expect(document.querySelector("iframe")).toBe(frame);

  await open(/Apple and red wine/);
  await waitFor(() => expect(marked.slice(-2)).toEqual([[1, ""], [2, "apple"]]));

  searchNow("");
  await waitFor(() => expect(marked.at(-1)).toEqual([2, ""]));
  const count = marked.length;
  await open(/Red apple pie/);
  await screen.findByTitle("Message");
  expect(marked).toHaveLength(count);
});

test("a plain text is marked without changing it", async () => {
  const text = "  An apple\nand APPLE juice";
  const marked = serveMatches(text, false);
  render(<App client={client()} />);
  const now = () => textsOf(highlights.get("search-match"));
  await screen.findByRole("searchbox");
  searchNow("apple");
  await screen.findByText(/^Found/);
  await open(/Red apple pie/);
  await waitFor(() => expect(now()).toEqual(["apple", "APPLE"]));
  const pre = document.querySelector("pre");
  expect(pre?.childNodes).toHaveLength(1);
  expect(pre?.textContent).toBe(text);

  searchFor("juice");
  expect(now()).toBeUndefined();
  searchFor("apple");
  await waitFor(() => expect(now()).toEqual(["apple", "APPLE"]));
  searchNow("");
  await waitFor(() => expect(now()).toBeUndefined());
  // The page asks Rust only for frames.
  expect(marked).toEqual([]);
});

const WORLD = "matches";
const SCRIPT = readFileSync("webview2/src/frame-matches.js", "utf8");

/** Runs the script as in a frame with this page. */
function frame(body: string, origin = "http://mail.localhost") {
  const page = document.implementation.createHTMLDocument("title");
  page.body.innerHTML = body;
  const styles: string[] = [];
  Object.defineProperty(page, "adoptedStyleSheets", { value: [], writable: true });
  const world: Record<string, unknown> = Object.create({ [WORLD]: "an element with this ID" });
  const source = SCRIPT.trim().replace(/;$/, "");
  const run = new Function(
    ...["globalThis", "location", "document", "CSSStyleSheet"],
    `return (${source})`,
  )(
    world,
    { origin },
    page,
    class {
      replaceSync = (text: string) => styles.push(text);
    },
  ) as (world: string, origin: string) => void;
  const start = () => run(WORLD, "http://mail.localhost");
  start();
  type Matches = { texts: () => string[]; mark: (places: number[][]) => void };
  return { page, styles, start, own: () => (Object.hasOwn(world, WORLD) ? (world[WORLD] as Matches) : null) };
}

test("the script marks places in the texts of a page and leaves the page as it is", () => {
  const html =
    '<style>p { color: red }</style><p>An <a href="/link?x">apple</a>\n</p> <title>apple</title><p>pie</p>';
  const { page, styles, start, own } = frame(html);
  const before = page.documentElement.outerHTML;
  const matches = own()!;
  expect(matches.texts()).toEqual(["An ", "apple", "pie"]);
  matches.mark([[1, 0, 3], [2, 1, 3]]);
  expect(highlights.size).toBe(1);
  const [name] = [...highlights.keys()];
  expect(textsOf(highlights.get(name!))).toEqual(["app", "ie"]);
  expect(styles).toHaveLength(1);
  expect(styles[0]).toContain(`::highlight(${name})`);

  matches.mark([[0, 0, 2]]);
  expect(textsOf(highlights.get(name!))).toEqual(["An"]);
  expect(styles).toHaveLength(1);
  matches.mark([]);
  expect(highlights.size).toBe(0);
  expect(page.documentElement.outerHTML).toBe(before);
  start();
  expect(own()).toBe(matches);
});

test("the script only runs in messages, and no message can know the name of the marks", () => {
  expect(frame("<p>a</p>", "http://tauri.localhost").own()).toBeNull();
  for (let count = 0; count < 2; count++) {
    const matches = frame("<p>apple</p>").own()!;
    matches.texts();
    matches.mark([[0, 0, 1]]);
  }
  expect(highlights.size).toBe(2);
});

test("the marks in a frame have the colours of the light theme", () => {
  const css = readFileSync("src/styles.css", "utf8");
  const light = (name: string) => new RegExp(`--${name}: (#\\w+);`).exec(css)?.[1];
  const rule = /\{ (background-color.*?) \}/.exec(SCRIPT)?.[1];
  const letters = light("foreground");
  expect(rule).toBe(
    `background-color: ${light("match")}; color: ${letters}; -webkit-text-fill-color: ${letters};`,
  );
});
