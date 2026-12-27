// How one message follows another in the reading pane, with animations. What can be done with a message
// is tested in `App.test.tsx`, without.
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { createRef, StrictMode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { MessageRow } from "@/bindings/MessageRow";
import { motion } from "@/motion";

import { READ_DELAY_MS } from "./MessageCard";
import { deckOf, STRIP } from "./deck";
import { FAST_MS } from "./deck-motion";
import { ReadingPane, type ReaderHandle } from "./ReadingPane";

let frames = new Map<number, FrameRequestCallback>();
let nextId = 1;
let clock = 1000;
let prefersLess = false;

beforeEach(() => {
  frames = new Map();
  prefersLess = false;
  vi.useFakeTimers();
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.set(nextId, callback);
    return nextId++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("matchMedia", () => ({ matches: prefersLess }));
});

afterEach(async () => {
  cleanup();
  await pass();
  expect(frames.size).toBe(0);
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  clearMocks();
});

async function pass(ms = 16): Promise<void> {
  clock += ms;
  const callbacks = [...frames.values()];
  frames.clear();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
    for (const callback of callbacks) {
      callback(clock);
    }
  });
}
async function finish(): Promise<void> {
  for (let count = 0; frames.size > 0; count++) {
    expect(count).toBeLessThan(200);
    await pass();
  }
}

const message = (id: number, change: Partial<MessageRow> = {}): MessageRow => ({
  id,
  accountId: 1,
  threadId: id,
  threadSize: 1,
  receivedAt: 1_700_000_000 - id,
  subject: `Subject ${id}`,
  from: [],
  to: [],
  toCount: 0,
  cc: [],
  ccCount: 0,
  isOutgoing: false,
  isJunk: false,
  preview: null,
  hasAttachments: false,
  seen: false,
  flagged: false,
  answered: false,
  draft: false,
  folders: [],
  ...change,
});

/** Every message has formatting, so each has a frame. */
async function show(thread: MessageRow[] | (() => unknown) = []) {
  mockConvertFileSrc("windows");
  mockIPC((command) =>
    command === "query_conversation"
      ? typeof thread === "function"
        ? thread()
        : thread
      : { kind: "ready", text: "", hasHtml: true, remotePictures: { kind: "none" }, attachments: [], recipients: { to: [], cc: [], bcc: [] } },
  );
  const onMark = vi.fn();
  const handle = createRef<ReaderHandle>();
  const client = new QueryClient();
  const nothing = () => {};
  const view = (row: MessageRow | undefined, index: number | undefined, count = row ? 1 : 0) => (
    <StrictMode>
      <QueryClientProvider client={client}>
        <ReadingPane
          row={row}
          index={index}
          count={count}
          rowsAreConversations
          conversations
          handle={handle}
          onMark={onMark}
          onMarkChosen={nothing}
          onRemoveChosen={nothing}
          onRemoveMessage={nothing}
          isTrash={false}
          isJunk={false}
          onEdit={nothing}
          onPrint={() => {}}
        onAnswer={nothing}
        />
      </QueryClientProvider>
    </StrictMode>
  );
  const { rerender } = render(view(undefined, undefined));
  await pass(FAST_MS);
  return {
    onMark,
    client,
    toggle: () => act(() => handle.current?.toggleDeck()),
    choose: (row: MessageRow | undefined, index?: number, count?: number) =>
      rerender(view(row, index, count)),
    /** The user has removed this message. */
    leave: (id: number) => act(() => handle.current?.leave(id)),
    step: (offset: 1 | -1) => act(() => handle.current?.step(offset)),
  };
}

const card = () => document.querySelector("[data-card]") as HTMLElement;
const sheet = () => document.querySelector("[data-sheet]") as HTMLElement;
const pose = () => ({ y: motion.now(card(), "y"), o: motion.now(card(), "o") });
const BELOW = { y: 44, o: 0 };
const ABOVE = { y: -44, o: 0 };
const THERE = { y: 0, o: 1 };

test("a message comes from where it is in the list, over a sheet that stays", async () => {
  const { choose } = await show();
  choose(message(3), 3);
  // Nothing was shown before.
  expect(pose()).toEqual(BELOW);
  const under = sheet();
  await finish();
  expect(pose()).toEqual(THERE);
  expect(card().style.transform).toBe("");
  expect(card().style.opacity).toBe("");

  await pass(FAST_MS);
  choose(message(4), 4);
  expect(pose()).toEqual(BELOW);
  await finish();
  await pass(FAST_MS);
  choose(message(1), 1);
  expect(pose()).toEqual(ABOVE);
  expect(sheet()).toBe(under);
  expect(under.style.transform).toBe("");
  expect(under.contains(card())).toBe(false);
  await finish();
  expect(pose()).toEqual(THERE);
});

test("the same message at another place does not move", async () => {
  const { choose } = await show();
  choose(message(3), 3);
  await finish();
  await pass(FAST_MS);
  const before = card();
  // The one above it was archived, or new mail has arrived.
  for (const index of [2, 5]) {
    choose(message(3), index);
    expect(frames.size).toBe(0);
    expect(card()).toBe(before);
  }
  // The next one is compared with where this one is now.
  choose(message(4), 4);
  expect(pose()).toEqual(ABOVE);
  await finish();
});

test("nothing moves while a key is held, or if the system wants less of it", async () => {
  const { choose } = await show();
  choose(message(1), 1);
  await finish();
  await pass(FAST_MS);
  choose(message(2), 2);
  await pass(33);
  for (const id of [3, 4, 5]) {
    choose(message(id), id);
    expect(pose()).toEqual(THERE);
    await pass(33);
  }
  await finish();
  await pass(FAST_MS);
  prefersLess = true;
  choose(message(6), 6);
  expect(pose()).toEqual(THERE);
  expect(frames.size).toBe(0);
});

test("there is never more than one frame, and it is not loaded again", async () => {
  const seen = new Set<Element>();
  let most = 0;
  const observer = new MutationObserver((records) => {
    most = Math.max(most, document.querySelectorAll("iframe").length);
    for (const { addedNodes } of records) {
      for (const node of addedNodes) {
        if (node instanceof Element) {
          node.querySelectorAll("iframe").forEach((frame) => seen.add(frame));
        }
      }
    }
  });
  observer.observe(document.body, { childList: true, subtree: true });
  const { choose } = await show();
  for (const id of [1, 2, 3]) {
    choose(message(id), id);
    expect(document.querySelectorAll("iframe").length).toBeLessThanOrEqual(1);
    await finish();
    await pass(FAST_MS);
    const frame = document.querySelector("iframe");
    expect(frame?.getAttribute("src")).toBe(`http://mail.localhost/message/${id}`);
    // The row changes, for example when it was read.
    choose(message(id, { seen: true, flagged: true }), id);
    await finish();
    expect(document.querySelector("iframe")).toBe(frame);
  }
  observer.disconnect();
  expect(most).toBe(1);
  expect(seen.size).toBe(3);
});

test("messages that are skipped over stay unread", async () => {
  const { choose, onMark } = await show();
  for (const id of [1, 2, 3, 4, 5, 6]) {
    choose(message(id), id);
    await pass(READ_DELAY_MS / 3);
  }
  expect(onMark).not.toHaveBeenCalled();
  await pass(READ_DELAY_MS);
  expect(onMark.mock.calls).toEqual([[[6], "seen", true]]);
});

test("without a message, or with several, there is no card and nothing to do with one", async () => {
  const { choose } = await show();
  expect(screen.queryAllByRole("button")).toEqual([]);
  choose(message(1), 1);
  await finish();
  expect(screen.getByRole("button", { name: "Reply" })).toBeTruthy();
  choose(message(2), 2, 3);
  expect(card()).toBeNull();
  expect(screen.queryByRole("button", { name: "Reply" })).toBeNull();
  expect(screen.getByText("3 conversations selected")).toBeTruthy();
  expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
    "Mark as read",
    "Mark as unread",
    "Add star",
    "Remove star",
    "Archive",
    "Move to…",
    "Mark as junk",
    "Delete",
  ]);
});

// The deck of a conversation.

const HEIGHT = 690;
let deckHeight = HEIGHT;
let resized: (() => void)[] = [];
beforeEach(() => {
  deckHeight = HEIGHT;
  resized = [];
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(() => deckHeight);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: () => void) {
        resized.push(callback);
      }
      observe() {}
      disconnect() {}
    },
  );
});
async function resize(height: number): Promise<void> {
  deckHeight = height;
  await act(async () => resized.forEach((call) => call()));
}

const threadOf = (count: number) =>
  Array.from({ length: count }, (_, index) => message(index + 1, { threadId: 9, threadSize: count }));
const list = () => screen.queryByRole("list", { name: "Conversation" }) as HTMLElement;
const strip = (id: number) => document.querySelector(`[data-strip="${id}"]`) as HTMLElement;
const strips = () => [...document.querySelectorAll<HTMLElement>("[data-strip]")];
/** Where they are seen, from the top of the deck. */
const cardAt = () => Number.parseFloat(card().style.top) + motion.now(card(), "y");
const topOf = (element: HTMLElement) => Number.parseFloat(element.parentElement?.style.top ?? "");
const stripAt = (id: number) =>
  topOf(strip(id)) + motion.now(strip(id), "y") - list().scrollTop;
const isShown = (element: HTMLElement) => element.style.visibility !== "hidden";

/** Checks that everything is where the arithmetic says, and that nothing is left of the way. */
function expectAtRest(count: number, isOpen: boolean, frontId: number): void {
  const deck = deckOf(count, isOpen, deckHeight);
  expect(screen.getByRole("article", { name: `Subject ${frontId}` })).toBeTruthy();
  expect(cardAt()).toBe(deck.card.y);
  expect(card().style.height).toBe(`calc(100% - ${deck.card.y}px)`);
  expect(card().style.transform).toBe("");
  expect(card().style.opacity).toBe("");
  expect(isShown(sheet())).toBe(!isOpen);
  if (count < 2) {
    expect(list()).toBeNull();
    return;
  }
  expect(list().style.height).toBe(`${deck.list.height}px`);
  expect(list().style.overflow).toBe(deck.list.end > 0 ? "hidden auto" : "");
  // With many, only those that can be seen are there, and some around them.
  if (count <= 5) {
    expect(strips()).toHaveLength(count - 1);
  }
  expect(strips().length).toBeLessThan(80);
  const { scrollTop } = list();
  deck.strips.forEach(({ y, isShown: isWanted }, index) => {
    const isSeen = y - scrollTop > -STRIP && y - scrollTop < deck.card.y;
    if (isWanted && isSeen) {
      expect(strips().some((element) => topOf(element) === index * STRIP)).toBe(true);
    }
  });
  strips().forEach((element) => {
    const index = topOf(element) / STRIP;
    const wanted = deck.strips[index];
    expect(element.parentElement?.getAttribute("aria-posinset")).toBe(String(index + 1));
    expect(isShown(element)).toBe(wanted?.isShown);
    expect(element.parentElement?.style.zIndex).toBe(String(wanted?.z));
    if (wanted?.isShown) {
      expect(index * STRIP + motion.now(element, "y")).toBeCloseTo(wanted.y, 6);
      expect(motion.now(element, "s")).toBeCloseTo(wanted.s, 6);
    }
    expect(element.style.willChange).toBe("");
  });
}
async function openThread(count: number) {
  const thread = threadOf(count);
  const pane = await show(() => thread);
  pane.choose(thread[0], 4);
  await finish();
  await pass(FAST_MS);
  return { ...pane, thread };
}

test.each([2, 3, 5, 30, 500])("%i messages spread out and fold up", async (count) => {
  const { toggle } = await openThread(count);
  expectAtRest(count, false, 1);
  const frame = document.querySelector("iframe");
  toggle();
  // Everything starts where it was, and it can be used already.
  expect(cardAt()).toBe(deckOf(count, false, HEIGHT).card.y);
  expect(stripAt(count)).toBeCloseTo(cardAt() - 9, 6);
  expect(list().inert).toBeFalsy();
  expect(document.activeElement).toBe(strip(count));
  expect(isShown(sheet())).toBe(false);
  await finish();
  expectAtRest(count, true, 1);
  expect(list().scrollTop).toBe(deckOf(count, true, HEIGHT).list.end);

  toggle();
  expect(cardAt()).toBe(deckOf(count, true, HEIGHT).card.y);
  expect(list().inert).toBe(true);
  expect(document.activeElement).toBe(screen.getByRole("article"));
  await finish();
  expectAtRest(count, false, 1);
  expect(list().scrollTop).toBe(0);
  // It is still the same frame, in the same place of the page.
  expect(document.querySelector("iframe")).toBe(frame);
});

test("the height of the message changes once on each way", async () => {
  const { toggle } = await openThread(5);
  const heights: string[] = [];
  const watch = async () => {
    for (let count = 0; frames.size > 0; count++) {
      expect(count).toBeLessThan(200);
      heights.push(card().style.height);
      await pass();
    }
    heights.push(card().style.height);
    return [...new Set(heights.splice(0))];
  };
  toggle();
  expect(await watch()).toEqual(["calc(100% - 18px)", "calc(100% - 216px)"]);
  toggle();
  expect(await watch()).toEqual(["calc(100% - 18px)"]);
});

test("a chosen message starts from its strip, also in a list that was scrolled", async () => {
  const { toggle } = await openThread(500);
  toggle();
  await finish();
  list().scrollTop = 200 * STRIP + 10;
  fireEvent.scroll(list());
  // The one with the focus stays.
  expect(document.activeElement).toBe(strip(500));
  const from = stripAt(205);
  expect(from).toBeGreaterThan(0);
  expect(from).toBeLessThan(cardAt());
  fireEvent.click(strip(205));
  expect(screen.getByRole("article", { name: "Subject 205" })).toBe(document.activeElement);
  expect(cardAt()).toBeCloseTo(from, 6);
  expect(document.querySelectorAll("iframe").length).toBeLessThanOrEqual(1);
  await finish();
  expect(document.querySelectorAll("iframe")).toHaveLength(1);
  expectAtRest(500, false, 205);
});

test("the next one in a folded conversation comes from behind, over the sheet", async () => {
  const { step } = await openThread(5);
  step(1);
  expect(cardAt()).toBe(0);
  expect(motion.now(card(), "s")).toBeCloseTo(0.93, 6);
  expect(isShown(sheet())).toBe(true);
  await finish();
  expectAtRest(5, false, 2);
  await pass(FAST_MS);
  step(1);
  step(1);
  // The second one was too fast to be animated.
  expectAtRest(5, false, 4);
  await finish();
  expectAtRest(5, false, 4);
});

test("on the way, everything goes on from where it is, with the same speed", async () => {
  const { toggle } = await openThread(5);
  toggle();
  for (let count = 0; count < 9; count++) {
    await pass();
  }
  const before = { card: cardAt(), strip: stripAt(3) };
  await pass();
  const now = { card: cardAt(), strip: stripAt(3) };
  const speed = { card: now.card - before.card, strip: now.strip - before.strip };
  expect(speed.card).toBeGreaterThan(3);
  expect(speed.strip).toBeGreaterThan(1);
  // The strip is the card now, and the card a strip.
  fireEvent.click(strip(3));
  expect(cardAt()).toBeCloseTo(now.strip, 6);
  expect(stripAt(1)).toBeCloseTo(now.card, 6);
  await pass(1);
  expect(cardAt() - now.strip).toBeGreaterThan(0);
  expect(stripAt(1) - now.card).toBeGreaterThan(0);
  await finish();
  expectAtRest(5, false, 3);
});

test("ten quick turns end where the last one leads to, and so does another row", async () => {
  const { toggle, choose, thread } = await openThread(30);
  for (let count = 0; count < 10; count++) {
    toggle();
    await pass(30);
  }
  await finish();
  expectAtRest(30, false, 1);
  toggle();
  await pass(40);
  toggle();
  await pass(40);
  toggle();
  await finish();
  expectAtRest(30, true, 1);

  // Another conversation is folded up, and so is this one when it is shown again.
  choose(message(700), 5);
  expect(screen.queryByRole("button", { expanded: true })).toBeNull();
  await finish();
  await pass(FAST_MS);
  choose(thread[0], 4);
  expect(screen.getByRole("button", { name: "30 messages" }).getAttribute("aria-expanded")).toBe("false");
  await finish();
  expectAtRest(30, false, 1);
});

test("another size puts everything in place at once, and keeps what is next to the message", async () => {
  const { toggle } = await openThread(30);
  toggle();
  await pass(50);
  await resize(420);
  expect(frames.size).toBe(0);
  expectAtRest(30, true, 1);
  expect(stripAt(30) + STRIP).toBe(cardAt());
  // Too low for any strip and the whole card. Both can still be seen.
  await resize(150);
  expectAtRest(30, true, 1);
  expect(cardAt()).toBe(75);
  await resize(HEIGHT);
  expectAtRest(30, true, 1);
  expect(stripAt(30) + STRIP).toBe(cardAt());
  // Folded up, the page does that.
  toggle();
  await pass(50);
  await resize(300);
  await finish();
  expectAtRest(30, false, 1);
});

test("with less motion or in a hidden page, it is there at once", async () => {
  const { toggle, step } = await openThread(30);
  prefersLess = true;
  toggle();
  expect(frames.size).toBe(0);
  expectAtRest(30, true, 1);
  step(1);
  expect(frames.size).toBe(0);
  expectAtRest(30, false, 2);
  prefersLess = false;
  toggle();
  await pass(50);
  Object.defineProperty(document, "hidden", { configurable: true, value: true });
  act(() => void document.dispatchEvent(new Event("visibilitychange")));
  Reflect.deleteProperty(document, "hidden");
  expect(frames.size).toBe(0);
  expectAtRest(30, true, 2);
});

test("messages come and go while they are spread out and while they are folded up", async () => {
  let thread = threadOf(5);
  const { choose, client, toggle, step, leave } = await show(() => thread);
  choose(thread[0], 4);
  await finish();
  await pass(FAST_MS);
  step(1);
  await finish();
  const change = async (next: MessageRow[]) => {
    thread = next;
    await act(async () => {
      await client.invalidateQueries();
      await vi.advanceTimersByTimeAsync(0);
    });
  };
  toggle();
  await finish();
  await pass(FAST_MS);
  // The one that is read was archived. The next one takes its place, from where its strip was.
  const from = stripAt(3);
  leave(2);
  await change(thread.filter(({ id }) => id !== 2));
  expect(cardAt()).toBeCloseTo(from, 6);
  await finish();
  expectAtRest(4, true, 3);
  // A new one is on top. What is read stays, and the others make room from where they were.
  const [first, front] = [stripAt(1), cardAt()];
  await change([message(9, { threadId: 9 }), ...thread]);
  expect(stripAt(1)).toBe(first);
  expect(cardAt()).toBe(front);
  await finish();
  expectAtRest(5, true, 3);
  toggle();
  await pass(30);
  await change(thread.slice(0, 3));
  await finish();
  expectAtRest(3, false, 3);
  leave(3);
  await change(thread.slice(0, 2));
  await finish();
  await pass(FAST_MS);
  expectAtRest(2, false, 1);
  toggle();
  await finish();
  expectAtRest(2, true, 1);
  // Nothing is left to spread out, and that stays so when there is another one.
  leave(1);
  await change(thread.slice(1));
  await finish();
  expectAtRest(1, false, 1);
  await change([message(9, { threadId: 9 }), ...thread]);
  await finish();
  expectAtRest(2, false, 1);
});

test("what another program removes stays in its place while it is read, and the others move", async () => {
  let thread = threadOf(4);
  const { choose, client, toggle, step } = await show(() => thread);
  const change = async (next: MessageRow[]) => {
    thread = next;
    await act(async () => {
      await client.invalidateQueries();
      await vi.advanceTimersByTimeAsync(0);
    });
  };
  choose(thread[0], 4);
  await finish();
  await pass(FAST_MS);
  step(1);
  await finish();
  toggle();
  await finish();
  const frame = document.querySelector("iframe");
  await change(thread.filter(({ id }) => id !== 2));
  expect(document.querySelector("iframe")).toBe(frame);
  expect(screen.getByRole("status").textContent).toBe("No longer in this list");
  await finish();
  expectAtRest(4, true, 2);
  // Another one goes as well. Then the user goes on, to what was next to it.
  await change(thread.filter(({ id }) => id !== 1));
  await finish();
  expectAtRest(3, true, 2);
  await pass(FAST_MS);
  step(1);
  await finish();
  expect(screen.queryByRole("status")).toBeNull();
  expectAtRest(2, false, 3);
});

test("before the conversation is read, there is room for what the list knows", async () => {
  let answer: (rows: MessageRow[]) => void = () => {};
  const rows = threadOf(3);
  const { choose, toggle } = await show(() => new Promise((resolve) => (answer = resolve)));
  choose(rows[0], 0);
  expect(card().style.top).toBe("18px");
  expect(list().children).toHaveLength(2);
  await pass(48);
  const y = motion.now(card(), "y");
  // There is nothing to spread out yet.
  toggle();
  expect(motion.now(card(), "y")).toBe(y);
  expect(list().inert).toBe(true);
  toggle();
  await act(async () => {
    answer(rows);
    await vi.advanceTimersByTimeAsync(0);
  });
  // On its way in, the card does not jump.
  expect(cardAt()).toBe(18 + y);
  await finish();
  expectAtRest(3, false, 1);

  // What was pressed too early happens as soon as it can.
  await pass(FAST_MS);
  choose(message(20, { threadId: 20, threadSize: 5 }), 1);
  toggle();
  await act(async () => {
    answer([message(20), message(21), message(22), message(23)]);
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(document.activeElement).toBe(strip(23));
  await finish();
  expectAtRest(4, true, 20);
});
