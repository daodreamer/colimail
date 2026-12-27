import { expect, test } from "vitest";

import { empty, isLost, only, range, rangeFrom, relocate, toggle, without } from "./selection";

test("a click chooses one message, Ctrl+click adds and removes", () => {
  let selection = only(10, 0);
  selection = toggle(selection, 12, 2);
  expect([...selection.ids]).toEqual([10, 12]);
  expect(selection.active).toEqual({ id: 12, index: 2 });
  selection = toggle(selection, 12, 2);
  expect([...selection.ids]).toEqual([10]);
  expect(selection.active).toBeNull();
  selection = toggle(selection, 10, 0);
  expect(selection.ids.size).toBe(0);
});

test("Shift chooses the range from the anchor, in either direction", () => {
  const start = only(10, 5);
  expect(rangeFrom(start, 2)).toEqual({ from: 2, to: 5 });
  expect(rangeFrom(start, 9)).toEqual({ from: 5, to: 9 });
  expect(rangeFrom(empty, 3)).toEqual({ from: 3, to: 3 });
  const chosen = range(start, [7, 8, 9, 10], { id: 7, index: 2 });
  expect(chosen.ids.size).toBe(4);
  // A second Shift+click starts from the same anchor.
  expect(chosen.anchor).toBe(5);
});

test("the active message is found again when messages arrive above it", () => {
  const selection = only(10, 5);
  const moved = relocate(selection, (id) => (id === 10 ? 8 : undefined));
  expect(moved.active).toEqual({ id: 10, index: 8 });
  expect(moved.anchor).toBe(8);
  expect(relocate(selection, () => undefined)).toBe(selection);
  expect(relocate(empty, () => 1)).toBe(empty);
});

test("what is gone is not chosen any more, and nothing else is opened because of that", () => {
  const alone = only(10, 5);
  expect(without(alone, new Set([11]))).toBe(alone);
  const lost = without(alone, new Set([10, 11]));
  expect(lost).toEqual({ ids: new Set(), active: { id: 10, index: 5 }, anchor: null });
  expect([alone, lost, empty].map(isLost)).toEqual([false, true, false]);

  const three = range(alone, [10, 11, 12], { id: 12, index: 7 });
  expect(without(three, new Set([10]))).toEqual({ ...three, ids: new Set([11, 12]) });
  // Another one is not opened, and neither is the last one that is left.
  const none = { active: null, anchor: null };
  expect(without(three, new Set([12]))).toEqual({ ids: new Set([10, 11]), ...none });
  expect(without(three, new Set([10, 11]))).toEqual({ ids: new Set([12]), ...none });
  expect(without(three, new Set([10, 11, 12]))).toEqual({ ids: new Set(), ...none });
});
