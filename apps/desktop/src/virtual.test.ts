import { expect, test } from "vitest";

import {
  contentHeight,
  MAX_SCROLL_HEIGHT,
  pagesOf,
  rowOffset,
  scrollIntoView,
  scrollRatio,
  scrollTopFor,
  visibleWindow,
} from "./virtual";

const small = { total: 1000, rowHeight: 10, viewport: 100 };
const huge = { total: 2_000_000, rowHeight: 68, viewport: 680 };

test("short lists scroll one to one", () => {
  expect(contentHeight(small)).toBe(10_000);
  expect(scrollRatio(small)).toBe(1);
  expect(visibleWindow(small, 0, 0)).toEqual({ rowsTop: 0, first: 0, last: 10 });
  expect(visibleWindow(small, 55, 2)).toEqual({ rowsTop: 55, first: 3, last: 18 });
  expect(rowOffset(small, 55, 7)).toBe(70);
  expect(scrollIntoView(small, 0, 5)).toBeUndefined();
  expect(scrollIntoView(small, 0, 10)).toBe(10);
  expect(scrollIntoView(small, 200, 3)).toBe(30);
});

test("huge lists are scaled to stay below the height browsers allow", () => {
  expect(contentHeight(huge)).toBe(MAX_SCROLL_HEIGHT);
  const ratio = scrollRatio(huge);
  expect(ratio).toBeGreaterThan(16);
  // The end of the scroll bar reaches the last row, exactly.
  const end = MAX_SCROLL_HEIGHT - huge.viewport;
  const last = visibleWindow(huge, end, 0);
  expect(last.last).toBe(huge.total);
  expect(last.rowsTop).toBeCloseTo(huge.total * 68 - 680, 3);
  expect(rowOffset(huge, end, huge.total - 1)).toBeCloseTo(end + 680 - 68, 3);
  // Going to a row and back gives the same place.
  const top = scrollTopFor(huge, 1_234_567 * 68);
  expect(visibleWindow(huge, top, 0).first).toBe(1_234_567);
  expect(rowOffset(huge, top, 1_234_567)).toBeCloseTo(top, 6);
});

test("scrolling past the end is held at the last rows", () => {
  expect(visibleWindow(small, 99_999, 0)).toEqual({ rowsTop: 9_900, first: 990, last: 1000 });
  expect(visibleWindow({ ...small, total: 0 }, 0)).toEqual({ rowsTop: 0, first: 0, last: 0 });
});

test("the pages of a window", () => {
  expect(pagesOf({ first: 0, last: 0 }, 100)).toEqual([0]);
  expect(pagesOf({ first: 95, last: 205 }, 100)).toEqual([0, 1, 2]);
  expect(pagesOf({ first: 100, last: 200 }, 100)).toEqual([1]);
});
