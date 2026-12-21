// The rows of a message list, read a page at a time for the visible part only.
import { useQueries, type UseQueryResult } from "@tanstack/react-query";
import { useMemo, useRef } from "react";

import { queryMessages } from "./api";
import type { Mailbox } from "./bindings/Mailbox";
import type { MessageRow } from "./bindings/MessageRow";
import type { MessageSlice } from "./bindings/MessageSlice";
import { keys } from "./queries";

export const PAGE_SIZE = 100;

/**
 * Pages that scrolled out of view are forgotten this long after, so that memory does not grow
 * while scrolling through a large folder. Reading a page again takes about a millisecond.
 */
export const PAGE_MEMORY_MS = 10_000;

export type ListRows = {
  /** `undefined` until the first page arrived. */
  total: number | undefined;
  row: (index: number) => MessageRow | undefined;
  /** Where the row with this key is, see [`rowKey`]. */
  indexOf: (key: number) => number | undefined;
  isError: boolean;
};

/**
 * What a row is known by while the list changes. A conversation stays the same when a new message
 * takes the place of the one that is shown for it.
 */
export function rowKey(row: MessageRow, conversations: boolean): number {
  return conversations ? row.threadId : row.id;
}

/** Reads the pages with these numbers. Events refresh them (`queries.ts`); nothing else does. */
export function useMailboxRows(
  mailbox: Mailbox,
  conversations: boolean,
  pages: readonly number[],
): ListRows {
  const results = useQueries({
    queries: pages.map((page) => ({
      queryKey: keys.messagePage(mailbox, conversations, page),
      queryFn: () => queryMessages(mailbox, conversations, page * PAGE_SIZE, PAGE_SIZE),
      staleTime: Infinity,
      gcTime: PAGE_MEMORY_MS,
    })),
  });
  // A new object only when a page changed, so that effects depending on it run only then. (A
  // `combine` function cannot do this: its result holds functions, which are never equal.)
  const signature = results
    .map((result) => `${result.dataUpdatedAt}:${result.isError ? 1 : 0}`)
    .join(",");
  const rows = useMemo(() => rowsOf(results, conversations), [signature, conversations]);
  // While newly visible pages are read, the count of the previous ones still holds. Without it
  // the list would collapse, ask for the first page again, and so on.
  const lastTotal = useRef<number | undefined>(undefined);
  lastTotal.current = rows.total ?? lastTotal.current;
  const total = lastTotal.current;
  return useMemo(() => ({ ...rows, total }), [rows, total]);
}

function rowsOf(
  results: readonly UseQueryResult<MessageSlice>[],
  conversations: boolean,
): ListRows {
  const rows = new Map<number, MessageRow>();
  const positions = new Map<number, number>();
  // The most recent page knows the current count best.
  let total: number | undefined;
  let newest = -1;
  for (const result of results) {
    const slice = result.data;
    if (!slice) {
      continue;
    }
    slice.rows.forEach((row, offset) => {
      rows.set(slice.offset + offset, row);
      positions.set(rowKey(row, conversations), slice.offset + offset);
    });
    if (result.dataUpdatedAt > newest) {
      newest = result.dataUpdatedAt;
      total = slice.total;
    }
  }
  return {
    total,
    row: (index) => rows.get(index),
    indexOf: (key) => positions.get(key),
    isError: results.some((result) => result.isError),
  };
}
