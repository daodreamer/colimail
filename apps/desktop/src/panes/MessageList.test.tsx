// The animations of the rows of a list and of the background of the chosen one.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { createRef, StrictMode, useLayoutEffect, type ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { MessageRow } from "@/bindings/MessageRow";
import { beginRead, LeavingRows } from "@/leaving-rows";
import type { ListRows } from "@/message-rows";
import { motion } from "@/motion";

import { LEAVE_MS, QUIET_MS, STILL_HERE_MS } from "./list-motion";
import { ROW_HEIGHT } from "./ListRow";
import { AIM_MS, MessageList, type ListHandle, type ListState, type RowChoice } from "./MessageList";

let frames = new Map<number, FrameRequestCallback>();
let nextId = 1;
let clock = 1000;
let prefersLess = false;

beforeEach(() => {
  frames = new Map();
  prefersLess = false;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.set(nextId, callback);
    return nextId++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("matchMedia", () => ({ matches: prefersLess }));
});

afterEach(() => {
  cleanup();
  pass();
  expect(frames.size).toBe(0);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function pass(ms = 16): void {
  clock += ms;
  const callbacks = [...frames.values()];
  frames.clear();
  act(() => {
    vi.advanceTimersByTime(ms);
    for (const callback of callbacks) {
      callback(clock);
    }
  });
}
function finish(onFrame = () => {}): void {
  for (let count = 0; frames.size > 0; count++) {
    expect(count).toBeLessThan(200);
    pass();
    onFrame();
  }
}
/** Long enough for the next change to be animated again. */
const rest = () => pass(QUIET_MS + 1);

const message = (id: number): MessageRow => ({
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
  isPromotion: false,
  preview: null,
  hasAttachments: false,
  seen: true,
  flagged: false,
  answered: false,
  draft: false,
  folders: [],
});
const messages = new Map<number, MessageRow>();
const rowOf = (id: number) => messages.get(id) ?? messages.set(id, message(id)).get(id);
/**
 * Those that are `undefined` have not been read. Reading begins immediately, unless `read` says
 * when.
 */
const listOf = (ids: readonly (number | undefined)[], read = beginRead()): ListRows => ({
  total: ids.length,
  row: (index) => (ids[index] === undefined ? undefined : rowOf(ids[index])),
  all: () => ids.flatMap((id) => (id === undefined ? [] : (rowOf(id) ?? []))),
  indexOf: (id) => (ids.includes(id) ? ids.indexOf(id) : undefined),
  readOf: (id) => (ids.includes(id) ? read : undefined),
  isError: false,
});
const range = (from: number, to: number) =>
  Array.from({ length: to - from + 1 }, (_, index) => from + index);

/** Around the list. `onShown` runs when the list has other rows, but before its own effects. */
function Pane({ onShown, children }: { onShown: () => void; children: ReactNode }) {
  useLayoutEffect(onShown);
  return children;
}

function show(ids: readonly number[]) {
  const handle = createRef<ListHandle>();
  let onShown = () => {};
  const states: ListState[] = [];
  const onChange = (state: ListState) => void states.push(state);
  const onShowPages = () => {};
  const deleted: number[][] = [];
  const asked: number[][] = [];
  const done: number[][] = [];
  const edited: number[] = [];
  const leaving = new LeavingRows();
  const readAgain = vi.fn();
  const keysOf = ({ keys }: RowChoice) => [...keys];
  let shown = ids;
  let version = 0;
  const view = () => (
    <StrictMode>
      <Pane onShown={() => onShown()}>
        <MessageList
          data={data}
          conversations={false}
          onShowPages={onShowPages}
          readIds={async (offset, limit) => shown.slice(offset, offset + limit)}
          version={version}
          findMissing={async (keys) => keys.filter((key) => !shown.includes(key))}
          isGoing={() => false}
          leaving={leaving}
          onReadAgain={readAgain}
          empty="Nothing"
          handle={handle}
          onChange={onChange}
          onMark={() => {}}
          onEdit={(id) => void edited.push(id)}
          isTrash={false}
          onDelete={(rows) => void deleted.push(keysOf(rows))}
          menuItems={(rows) => {
            asked.push(keysOf(rows));
            return [{ label: "Do it", onChoose: () => void done.push(keysOf(rows)) }];
          }}
        />
      </Pane>
    </StrictMode>
  );
  let data = listOf(ids);
  const { rerender } = render(view());
  rest();
  const update = (next: readonly (number | undefined)[], read?: number) => {
    shown = next.filter((id) => id !== undefined);
    data = listOf(next, read);
    rerender(view());
  };
  return {
    states,
    /** The rows that were to be deleted with the mouse. */
    deleted,
    /** The rows of every menu that was opened, and those whose menu was used. */
    asked,
    done,
    edited,
    readAgain,
    update,
    /** The command that removes `keys` is done at the moment at which the list is shown again. */
    updateAndLeave: (next: readonly number[], keys: number[]) => {
      onShown = () => {
        onShown = () => {};
        handle.current?.leave(true, keys);
      };
      update(next);
    },
    step: (offset: 1 | -1) => act(() => handle.current?.step(offset)),
    leave: (slide: boolean, keys: number[]) => act(() => handle.current?.leave(slide, keys)),
  };
}

const list = () => screen.getByRole("listbox");
const outer = (id: number) => document.getElementById(`message-${id}`);
const body = (id: number) => outer(id)?.firstElementChild as HTMLElement;
const pillOuter = () => document.querySelector<HTMLElement>("[data-pill]");
const pill = () => pillOuter()?.firstElementChild as HTMLElement;
const y = (element: HTMLElement) => motion.now(element, "y");
const chosen = () =>
  screen
    .getAllByRole("option")
    .filter((row) => row.ariaSelected === "true" || row.getAttribute("aria-selected") === "true")
    .map((row) => Number(row.dataset.message));
/** Whether the pill belongs to exactly the chosen row, once nothing moves. */
function expectPillAt(id: number): void {
  expect(chosen()).toEqual([id]);
  expect(pillOuter()?.style.transform).toBe(outer(id)?.style.transform);
  expect(y(pill())).toBe(0);
}
function scroll(top: number): void {
  list().scrollTop = top;
  fireEvent.scroll(list());
}

test("the background slides from row to row, but not when keys come fast", () => {
  const { step } = show(range(1, 50));
  expect(frames.size).toBe(0);
  fireEvent.click(outer(2) as HTMLElement);
  // The first choice is where it is.
  expectPillAt(2);
  expect(frames.size).toBe(0);
  rest();
  step(1);
  expect(chosen()).toEqual([3]);
  expect(y(pill())).toBe(-ROW_HEIGHT);
  pass();
  pass();
  const between = y(pill());
  expect(between).toBeGreaterThan(-ROW_HEIGHT);
  expect(between).toBeLessThan(0);
  // Too soon: it goes there at once, and stays with the choice.
  for (const id of [4, 5, 6]) {
    pass();
    step(1);
    expectPillAt(id);
  }
  rest();
  // Turning back on the way starts where it is.
  step(1);
  for (let ms = 0; ms < QUIET_MS; ms += 16) {
    pass();
  }
  const seen = y(pill());
  step(-1);
  expect(y(pill())).toBeCloseTo(seen + ROW_HEIGHT);
  finish();
  expectPillAt(6);
});

test("new mail pushes the rows down, and the background stays with the chosen one", () => {
  const { update, states } = show(range(1, 50));
  fireEvent.click(outer(3) as HTMLElement);
  rest();
  update([100, ...range(1, 50)]);
  expect(y(body(1))).toBe(-ROW_HEIGHT);
  expect(motion.now(body(100), "o")).toBe(0);
  expect(pillOuter()?.style.transform).toBe(outer(3)?.style.transform);
  let staggered = false;
  finish(() => {
    expect(y(pill())).toBe(y(body(3)));
    staggered ||= y(body(1)) > y(body(5)) + 1;
  });
  expect(staggered).toBe(true);
  expect(body(100).style.opacity).toBe("");
  expectPillAt(3);
  expect(states.at(-1)?.index).toBe(3);
  // Another one before the first has arrived.
  rest();
  update([101, 100, ...range(1, 50)]);
  pass();
  pass();
  update([102, 101, 100, ...range(1, 50)]);
  finish(() => expect(y(pill())).toBeCloseTo(y(body(3)), 6));
  expectPillAt(3);
});

test("a row that is read after the others have made room for it waits for them", () => {
  const { update } = show(range(1, 50));
  rest();
  update([1, 2, undefined, ...range(3, 50)]);
  expect(y(body(3))).toBe(-ROW_HEIGHT);
  pass();
  update([1, 2, 100, ...range(3, 50)]);
  expect(motion.now(body(100), "o")).toBe(0);
  finish();
  expect(body(100).style.opacity).toBe("");
  // Nothing is in the way of one that comes after that.
  rest();
  update([1, 2, 100, undefined, ...range(4, 50)]);
  finish();
  update([1, 2, 100, 101, ...range(4, 50)]);
  expect(motion.now(body(101), "o")).toBe(1);
});

test("nothing moves while the list scrolls, or because of mail above what is shown", () => {
  const { update, step } = show(range(1, 200));
  fireEvent.click(outer(2) as HTMLElement);
  scroll(3000);
  expect(pillOuter()).toBeNull();
  // Mail arrives while scrolling, at the top and in the middle of what is shown.
  update([500, ...range(1, 43), 501, ...range(44, 200)]);
  expect(frames.size).toBe(0);
  scroll(list().scrollTop);
  rest();
  // The top row stays where it was, by scrolling.
  const before = list().scrollTop;
  update([502, 500, ...range(1, 43), 501, ...range(44, 200)]);
  expect(list().scrollTop).toBe(before + ROW_HEIGHT);
  expect(frames.size).toBe(0);
  // Back to the chosen row, which is where it belongs.
  scroll(100);
  expectPillAt(2);
  step(1);
  expect(frames.size).toBe(0);
  expectPillAt(3);
});

test("a row that leaves slides away until the list is read again, then the others close up", () => {
  const { leave, update, states } = show(range(1, 50));
  fireEvent.click(outer(3) as HTMLElement);
  rest();
  leave(true, [3]);
  // The choice goes on at once.
  expect(chosen()).toEqual([4]);
  expect(states.at(-1)).toMatchObject({ active: { id: 4 }, index: 3 });
  pass();
  pass();
  expect(motion.now(body(3), "x")).toBeLessThan(0);
  expect(motion.now(body(3), "o")).toBeLessThan(1);
  update([1, 2, ...range(4, 50)]);
  expect(outer(3)).toBeNull();
  expect(y(body(4))).toBe(ROW_HEIGHT);
  expect(y(body(2))).toBe(0);
  finish();
  expectPillAt(4);
  expect(states.at(-1)).toMatchObject({ active: { id: 4 }, index: 2 });
  pass(LEAVE_MS);
  expect(frames.size).toBe(0);
});

test("a row that does not leave after all comes back", () => {
  const { leave, update } = show(range(1, 50));
  const isBack = (id: number) =>
    body(id).style.transform === "" && body(id).style.opacity === "";
  // Nothing is read again.
  leave(true, [3]);
  finish();
  expect(motion.now(body(3), "o")).toBe(0);
  pass(LEAVE_MS);
  finish();
  expect(isBack(3)).toBe(true);

  // The list is read again, many times, and still has it.
  leave(true, [5]);
  for (let ms = 0; ms < STILL_HERE_MS + 100; ms += 50) {
    pass(50);
    update(range(1, 50));
  }
  finish();
  expect(isBack(5)).toBe(true);

  // Where it is does not change that.
  leave(true, [6]);
  pass();
  update([100, ...range(1, 50)]);
  pass(STILL_HERE_MS);
  finish();
  expect(isBack(6)).toBe(true);
});

test("rows that stay in the list do not move, and neither does anything with less motion", () => {
  const { leave } = show(range(1, 50));
  fireEvent.click(outer(3) as HTMLElement);
  rest();
  leave(false, [3]);
  finish();
  expect(body(3).style.opacity).toBe("");
  expectPillAt(4);
  rest();
  prefersLess = true;
  leave(true, [4]);
  expect(frames.size).toBe(0);
  expect(body(4).style.opacity).toBe("");
  expectPillAt(5);
});

test("whoever has chosen another row meanwhile stays there", () => {
  const { leave, step } = show(range(1, 50));
  fireEvent.click(outer(3) as HTMLElement);
  step(1);
  step(1);
  leave(true, [3]);
  expect(chosen()).toEqual([5]);
  fireEvent.click(outer(8) as HTMLElement, { ctrlKey: true });
  leave(true, [5]);
  expect(chosen()).toEqual([8]);
  leave(true, [5]);
  expect(chosen()).toEqual([8]);
  finish();
  pass(LEAVE_MS);
  finish();
});

test.each([
  // The rows in the first list were removed one after the other, and then the one below them.
  ["rows above", [3, 4], [1, 2, 5, 6, 7, 8], 6],
  ["the row and rows above", [3], [1, 2, 5, 6, 7, 8], 5],
  ["the row, the next one and rows above", [3], [1, 2, 6, 7, 8], 6],
  ["the last row and rows above", [6, 7], [1, 2, 3, 4, 5], 5],
])("no row is skipped if the list was read again without %s", (_, before, next, expected) => {
  for (const isAtOnce of [true, false]) {
    const { leave, update, updateAndLeave } = show(range(1, 8));
    fireEvent.click(outer(before[0] as number) as HTMLElement);
    before.forEach((key) => leave(true, [key]));
    const last = (before.at(-1) as number) + 1;
    expect(chosen()).toEqual([last]);
    if (isAtOnce) {
      updateAndLeave(next, [last]);
    } else {
      update(next);
      leave(true, [last]);
    }
    expect(chosen(), isAtOnce ? "at once" : "later").toEqual([expected]);
    cleanup();
    pass(LEAVE_MS);
    finish();
  }
});

test("a row that leaves far from what is shown does not make the list jump", () => {
  // Only the pages around what is shown are here.
  const { leave, update } = show(range(1, 8));
  fireEvent.click(outer(3) as HTMLElement);
  update([undefined, undefined, undefined, undefined, 5, 6, 7, 8]);
  leave(true, [3]);
  expect(chosen()).toEqual([]);
});

test("several rows each have a background, and a single one has it again", async () => {
  const { step } = show(range(1, 50));
  fireEvent.click(outer(2) as HTMLElement);
  rest();
  fireEvent.click(outer(5) as HTMLElement, { shiftKey: true });
  expect(chosen()).toEqual([2, 3, 4, 5]);
  expect(pillOuter()).toBeNull();
  step(1);
  expectPillAt(6);
  await act(async () => void fireEvent.keyDown(list(), { key: "a", ctrlKey: true }));
  expect(chosen().length).toBeGreaterThan(8);
  expect(pillOuter()).toBeNull();
  fireEvent.keyDown(list(), { key: "Escape" });
  expectPillAt(6);
  fireEvent.keyDown(list(), { key: "End" });
  expectPillAt(50);
  expect(frames.size).toBe(0);
});

test("the row and its place are reported together", () => {
  const { step, update, states } = show(range(1, 50));
  fireEvent.click(outer(1) as HTMLElement);
  step(1);
  step(1);
  step(-1);
  update([100, ...range(1, 50)]);
  finish();
  const seen = states.map(({ active, index }) => [active?.id, index]);
  const changes = seen.filter((state, at) => at === 0 || String(state) !== String(seen[at - 1]));
  expect(changes).toEqual([[undefined, undefined], [1, 0], [2, 1], [3, 2], [2, 1], [2, 2]]);
});

const bin = (id: number) => outer(id)?.querySelector("[data-delete]") as HTMLElement;
const menu = () => screen.queryByRole("menu");
/** The rows that have the frame of an open menu. */
const framed = () =>
  screen
    .getAllByRole("option")
    .filter((row) => row.firstElementChild?.classList.contains("outline-ring"))
    .map((row) => Number(row.dataset.message));

test("the bin deletes its row and leaves alone what is chosen", () => {
  const { deleted, leave, states } = show(range(1, 50));
  fireEvent.click(outer(2) as HTMLElement);
  const before = states.length;
  fireEvent.click(bin(4));
  fireEvent.click(bin(6));
  expect(deleted).toEqual([[4], [6]]);
  leave(true, [4]);
  leave(true, [6]);
  expect(chosen()).toEqual([2]);
  expect(states.length).toBe(before);
  pass(LEAVE_MS);
  finish();
});

test("of several chosen rows, only the deleted one is not chosen any more, and none is opened", () => {
  const { leave, states } = show(range(1, 50));
  fireEvent.click(outer(2) as HTMLElement);
  fireEvent.click(outer(4) as HTMLElement, { ctrlKey: true });
  fireEvent.click(outer(6) as HTMLElement, { ctrlKey: true });
  // The keys act on this one.
  leave(true, [6]);
  expect(chosen()).toEqual([2, 4]);
  leave(true, [2]);
  expect(chosen()).toEqual([4]);
  expect(states.at(-1)?.active).toBeUndefined();
  pass(LEAVE_MS);
  finish();
});

test("the rest of a double click on the bin does nothing, wherever it lands", () => {
  const { deleted, edited, update } = show(range(1, 50));
  rowOf(3)!.draft = true;
  rowOf(4)!.draft = true;
  update(range(1, 50));
  fireEvent.click(bin(3), { detail: 1 });
  expect(deleted).toEqual([[3]]);
  // The next row has been in its place long enough to be aimed at.
  update([1, 2, ...range(4, 50)]);
  pass(AIM_MS + 1);
  for (const target of [bin(4), outer(4) as HTMLElement]) {
    fireEvent.click(target, { detail: 2 });
    fireEvent.doubleClick(target, { detail: 2 });
  }
  expect(deleted).toEqual([[3]]);
  expect(chosen()).toEqual([]);
  expect(edited).toEqual([]);
  // This is another click.
  fireEvent.click(bin(4), { detail: 1 });
  expect(deleted).toEqual([[3], [4]]);
  fireEvent.doubleClick(bin(5));
  expect(edited).toEqual([]);
  rowOf(3)!.draft = false;
  rowOf(4)!.draft = false;
  finish();
});

test("a row that has just moved under the mouse is not deleted", () => {
  const { deleted, update } = show(range(1, 50));
  update([100, ...range(1, 50)]);
  fireEvent.click(bin(3));
  pass(AIM_MS - 20);
  fireEvent.click(bin(3));
  expect(deleted).toEqual([]);
  // It is not a double click, because the first one has done nothing.
  pass(20);
  fireEvent.click(bin(3), { detail: 2 });
  expect(deleted).toEqual([[3]]);
  // Rows above the change have not moved.
  update([100, 1, 2, 3, ...range(5, 50)]);
  fireEvent.click(bin(2));
  expect(deleted).toEqual([[3], [2]]);
  finish();
});

test("mail above what is shown does not get in the way of the bin", () => {
  const { deleted, update } = show(range(1, 50));
  scroll(10 * ROW_HEIGHT);
  rest();
  update([100, ...range(1, 50)]);
  fireEvent.click(bin(13));
  expect(deleted).toEqual([[13]]);
});

test("a row on its way out cannot be opened, and one that was brought back can be deleted", () => {
  const { asked, leave, step, update } = show(range(1, 50));
  fireEvent.click(outer(8) as HTMLElement);
  leave(true, [3]);
  fireEvent.click(outer(3) as HTMLElement);
  fireEvent.contextMenu(outer(3) as HTMLElement);
  expect(chosen()).toEqual([8]);
  expect(asked).toEqual([]);
  update([1, 2, ...range(4, 50)]);
  update(range(1, 50));
  fireEvent.click(outer(3) as HTMLElement);
  expect(chosen()).toEqual([3]);
  step(1);
  finish();
  pass(LEAVE_MS);
  finish();
});

test("a menu is for the row under the mouse, which is not chosen, or for all that are chosen", () => {
  const { asked } = show(range(1, 50));
  fireEvent.click(outer(2) as HTMLElement);
  fireEvent.click(outer(4) as HTMLElement, { ctrlKey: true });
  // Nothing of the browser opens.
  expect(fireEvent.contextMenu(outer(6) as HTMLElement, { button: 2 })).toBe(false);
  expect(asked).toEqual([[6]]);
  expect(framed()).toEqual([6]);
  expect(chosen()).toEqual([2, 4]);
  fireEvent.keyDown(menu() as HTMLElement, { key: "Escape" });
  expect(menu()).toBeNull();
  expect(framed()).toEqual([]);
  fireEvent.contextMenu(body(4), { button: 2 });
  expect(asked.at(-1)).toEqual([2, 4]);
  expect(framed()).toEqual([]);
  finish();
});

test("a menu stays with its rows while the list changes, and goes with its row", () => {
  const { asked, done, update } = show(range(1, 50));
  fireEvent.contextMenu(outer(3) as HTMLElement, { button: 2 });
  update([101, 100, ...range(1, 50)]);
  update([101, 100, 3, 1, 2, ...range(4, 50)]);
  expect(framed()).toEqual([3]);
  fireEvent.click(screen.getByRole("menuitem", { name: "Do it" }));
  expect(done).toEqual([[3]]);
  expect(asked).toHaveLength(1);
  expect(menu()).toBeNull();
  finish();

  fireEvent.contextMenu(outer(3) as HTMLElement, { button: 2 });
  update([101, 100, 1, 2, ...range(4, 50)]);
  expect(menu()).toBeNull();
  expect(done).toHaveLength(1);
  finish();
});

test("keys open the menu of the row that they act on", () => {
  const { asked, step } = show(range(1, 50));
  const press = () => fireEvent.contextMenu(list(), { button: 0 });
  press();
  expect(asked).toEqual([]);
  step(1);
  step(1);
  // It comes into view for that.
  scroll(30 * ROW_HEIGHT);
  expect(outer(2)).toBeNull();
  expect(press()).toBe(false);
  expect(asked).toEqual([[2]]);
  expect(framed()).toEqual([2]);
  fireEvent.keyDown(menu() as HTMLElement, { key: "Escape" });
  // The mouse is not on a row here.
  fireEvent.contextMenu(list(), { button: 2 });
  expect(asked).toHaveLength(1);
  fireEvent.click(outer(1) as HTMLElement);
  fireEvent.click(outer(3) as HTMLElement, { shiftKey: true });
  press();
  expect(asked.at(-1)).toEqual([1, 2, 3]);
  finish();
});

test("a removed row is not opened again, however long it takes to read the list", () => {
  const { asked, deleted, leave, readAgain, step, update } = show(range(1, 4));
  fireEvent.click(outer(3) as HTMLElement);
  const early = beginRead();
  leave(true, [3]);
  expect(chosen()).toEqual([4]);
  // A busy computer has not read anything yet, or is still reading the old rows.
  pass(20 * LEAVE_MS);
  finish();
  leave(true, [4]);
  expect(chosen()).toEqual([2]);
  update([9, ...range(1, 4)], early);
  pass(20 * LEAVE_MS);
  finish();
  step(1);
  expect(chosen()).toEqual([2]);
  for (const key of ["End", "PageDown", "ArrowDown"]) {
    fireEvent.keyDown(list(), { key });
    expect(chosen(), key).toEqual([2]);
  }
  fireEvent.keyDown(list(), { key: "End", shiftKey: true });
  expect(chosen()).toEqual([2]);
  fireEvent.click(outer(3) as HTMLElement);
  fireEvent.click(bin(3));
  fireEvent.contextMenu(outer(4) as HTMLElement);
  expect([chosen(), deleted, asked]).toEqual([[2], [], []]);
  // Rows between others are passed over.
  leave(true, [1]);
  step(-1);
  expect(chosen()).toEqual([9]);
  step(1);
  expect(chosen()).toEqual([2]);
  expect(readAgain).toHaveBeenCalled();
  update([9, 2]);
  expect(chosen()).toEqual([2]);
  finish();
});

test("a row that is still in the list when it is read later can be used again", () => {
  const { leave, readAgain, update } = show(range(1, 4));
  fireEvent.click(outer(1) as HTMLElement);
  leave(true, [3]);
  pass(LEAVE_MS - 1);
  expect(readAgain).not.toHaveBeenCalled();
  // Nobody has said that the list has changed, so it asks.
  pass(1);
  expect(readAgain).toHaveBeenCalledTimes(1);
  update(range(1, 4));
  fireEvent.click(outer(3) as HTMLElement);
  expect(chosen()).toEqual([3]);
  pass(20 * LEAVE_MS);
  expect(readAgain).toHaveBeenCalledTimes(1);
  finish();
});
