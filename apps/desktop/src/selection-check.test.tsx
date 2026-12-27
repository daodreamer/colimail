// When the database is asked about what is chosen, and how much at once.
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { StrictMode } from "react";
import { afterEach, expect, test } from "vitest";

import { CHECKED_AT_ONCE, useSelectionCheck } from "./selection-check";

afterEach(cleanup);

const upTo = (count: number) => new Set(Array.from({ length: count }, (_, id) => id));

function checked(first: ReadonlySet<number>) {
  let ids = first;
  let version = 0;
  const going = new Set<number>();
  const questions: { keys: number[]; answer: (missing: number[]) => void; fail: () => void }[] = [];
  const gone: number[][] = [];
  const { rerender, result, unmount } = renderHook(
    () =>
      useSelectionCheck({
        ids,
        current: () => ids,
        version,
        findMissing: (keys) =>
          new Promise((resolve, reject) => questions.push({ keys, answer: resolve, fail: reject })),
        isGoing: (key) => going.has(key),
        onGone: (keys) => void gone.push([...keys]),
      }),
    { wrapper: StrictMode },
  );
  return {
    going,
    questions,
    gone,
    unmount,
    again: () => act(() => result.current()),
    change: (next: ReadonlySet<number> = ids) => {
      ids = next;
      version++;
      rerender();
    },
    /** Answers question number `at`, once it was asked. */
    answer: async (at: number, missing: number[]) => {
      await waitFor(() => expect(questions.length).toBeGreaterThan(at));
      await act(async () => questions[at]?.answer(missing));
    },
  };
}

test("nothing is asked if nothing is chosen", () => {
  const { questions, change } = checked(new Set());
  change();
  expect(questions).toEqual([]);
});

test("many are asked about in parts, one after the other, and taken out together", async () => {
  const { questions, gone, answer } = checked(upTo(2 * CHECKED_AT_ONCE + 1));
  await answer(0, [3]);
  expect(gone).toEqual([]);
  await answer(1, []);
  await answer(2, [2 * CHECKED_AT_ONCE]);
  expect(questions.map(({ keys }) => keys.length)).toEqual([CHECKED_AT_ONCE, CHECKED_AT_ONCE, 1]);
  expect(gone).toEqual([[3, 2 * CHECKED_AT_ONCE]]);
});

test("whatever changes during a question asks once more, and never at the same time", async () => {
  const { questions, gone, change, answer } = checked(new Set([1, 2]));
  change();
  change();
  change();
  expect(questions).toHaveLength(1);
  await answer(0, []);
  await answer(1, [2]);
  expect(gone).toEqual([[2]]);
  expect(questions).toHaveLength(2);
});

test("an answer about something else than what is chosen now does not count", async () => {
  const { questions, gone, change, answer } = checked(new Set([1, 2]));
  change(new Set([2, 3]));
  await answer(0, [2]);
  expect(gone).toEqual([]);
  await answer(1, [3]);
  expect(questions[1]?.keys).toEqual([2, 3]);
  expect(gone).toEqual([[3]]);
});

test("what a command is removing is left to it, until that has failed", async () => {
  const { going, gone, again, answer } = checked(new Set([1, 2]));
  going.add(1);
  await answer(0, [1, 2]);
  expect(gone).toEqual([[2]]);
  going.clear();
  again();
  await answer(1, [1]);
  expect(gone).toEqual([[2], [1]]);
});

test("without an answer nothing is gone, and the next change asks again", async () => {
  const { questions, gone, change, answer } = checked(new Set([1]));
  await act(async () => questions[0]?.fail());
  expect(gone).toEqual([]);
  change();
  await answer(1, [1]);
  expect(gone).toEqual([[1]]);
});

test("nothing happens after the list is gone", async () => {
  const { questions, gone, unmount, answer } = checked(new Set([1]));
  unmount();
  await answer(0, [1]);
  expect(gone).toEqual([]);
  expect(questions).toHaveLength(1);
});
