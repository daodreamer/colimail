// The arithmetic of a list of rows that all have the same height, of which only the visible ones
// exist. Browsers cannot make an element taller than about 33 million pixels (Chromium and
// WebKit alike), which 500,000 rows exceed, so above `MAX_SCROLL_HEIGHT` the scroll bar covers
// the list at a smaller scale: one pixel of scrolling moves `ratio` pixels of rows.

export const MAX_SCROLL_HEIGHT = 8_000_000;

export type Geometry = {
  total: number;
  rowHeight: number;
  /** The height of the visible area. */
  viewport: number;
};

/** How tall the scrolling content is. */
export function contentHeight({ total, rowHeight }: Geometry): number {
  return Math.min(total * rowHeight, MAX_SCROLL_HEIGHT);
}

/** Pixels of rows per pixel of scrolling: 1 unless the list is taller than the maximum. */
export function scrollRatio(geometry: Geometry): number {
  const rows = geometry.total * geometry.rowHeight - geometry.viewport;
  const scroll = contentHeight(geometry) - geometry.viewport;
  return rows > 0 && scroll > 0 ? Math.max(1, rows / scroll) : 1;
}

export type Window = {
  /** How far down the rows the top of the visible area is, in pixels of rows. */
  rowsTop: number;
  /** The rows to render, `first` included and `last` excluded. */
  first: number;
  last: number;
};

export function visibleWindow(geometry: Geometry, scrollTop: number, overscan = 4): Window {
  return windowAt(geometry, scrollTop * scrollRatio(geometry), overscan);
}

/** The same for a position in pixels of rows. `total` can be `Infinity` if it is not known. */
export function windowAt(
  { total, rowHeight, viewport }: Geometry,
  wantedTop: number,
  overscan = 4,
): Window {
  const maxTop = Math.max(0, total * rowHeight - viewport);
  const rowsTop = Math.min(Math.max(0, wantedTop), maxTop);
  const first = Math.max(0, Math.floor(rowsTop / rowHeight) - overscan);
  const last = Math.min(total, Math.ceil((rowsTop + viewport) / rowHeight) + overscan);
  return { rowsTop, first, last };
}

/** Where row `index` is drawn in the scrolling content. */
export function rowOffset(geometry: Geometry, scrollTop: number, index: number): number {
  const { rowsTop } = visibleWindow(geometry, scrollTop, 0);
  return scrollTop + index * geometry.rowHeight - rowsTop;
}

/** The scroll position that shows the rows from `rowsTop` pixels on. */
export function scrollTopFor(geometry: Geometry, rowsTop: number): number {
  return rowsTop / scrollRatio(geometry);
}

/**
 * The scroll position that brings row `index` into view with as little movement as possible, or
 * `undefined` if it is visible already.
 */
export function scrollIntoView(
  geometry: Geometry,
  scrollTop: number,
  index: number,
): number | undefined {
  const { rowHeight, viewport } = geometry;
  const { rowsTop } = visibleWindow(geometry, scrollTop, 0);
  const top = index * rowHeight;
  if (top < rowsTop) {
    return scrollTopFor(geometry, top);
  }
  if (top + rowHeight > rowsTop + viewport) {
    return scrollTopFor(geometry, top + rowHeight - viewport);
  }
  return undefined;
}

/** The pages of `size` rows that hold the rows of a window. */
export function pagesOf({ first, last }: Pick<Window, "first" | "last">, size: number): number[] {
  if (last <= first) {
    return [0];
  }
  const pages = [];
  for (let page = Math.floor(first / size); page <= Math.floor((last - 1) / size); page++) {
    pages.push(page);
  }
  return pages;
}
