// How one message follows another in the reading pane, with animations. What can be done with a message
// is tested in `App.test.tsx`, without.
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import { createRef, StrictMode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { MessageRow } from "@/bindings/MessageRow";
import { motion } from "@/motion";

import { READ_DELAY_MS } from "./MessageCard";
import { FAST_MS, ReadingPane, type ReaderHandle } from "./ReadingPane";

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
  preview: null,
  hasAttachments: false,
  seen: false,
  flagged: false,
  answered: false,
  draft: false,
  ...change,
});

/** Every message has formatting, so each has a frame. */
async function show(thread: MessageRow[] = []) {
  mockConvertFileSrc("windows");
  mockIPC((command) =>
    command === "query_conversation"
      ? thread
      : { kind: "ready", text: "", hasHtml: true, hasRemotePictures: false, attachments: [] },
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
          onEdit={nothing}
          onAnswer={nothing}
        />
      </QueryClientProvider>
    </StrictMode>
  );
  const { rerender } = render(view(undefined, undefined));
  await pass(FAST_MS);
  return {
    onMark,
    choose: (row: MessageRow | undefined, index?: number, count?: number) =>
      rerender(view(row, index, count)),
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

test("within a conversation it follows the order there, and the list tells nothing new", async () => {
  const thread = [1, 2, 3].map((id) => message(id, { threadId: 9, threadSize: 3 }));
  const { choose, step } = await show(thread);
  choose(thread[0], 4);
  await finish();
  await pass(FAST_MS);
  step(1);
  expect(screen.getByRole("article", { name: "Subject 2" })).toBeTruthy();
  expect(pose()).toEqual(BELOW);
  await finish();
  await pass(FAST_MS);
  step(-1);
  expect(pose()).toEqual(ABOVE);
  await finish();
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
  expect(screen.getByText("3 conversations selected.")).toBeTruthy();
  expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual([
    "Mark as read",
    "Mark as unread",
    "Add star",
    "Remove star",
    "Archive",
    "Move to…",
    "Delete",
  ]);
});
