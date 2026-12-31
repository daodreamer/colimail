// The rows of a message list, read a page at a time for the visible part only.
import { useQueries, useQuery, type UseQueryResult } from "@tanstack/react-query";
import { useMemo, useRef } from "react";

import { queryMessages } from "./api";
import type { Mailbox } from "./bindings/Mailbox";
import type { MessageRow } from "./bindings/MessageRow";
import type { MessageSlice } from "./bindings/MessageSlice";
import { beginRead } from "./leaving-rows";
import { keys } from "./queries";

export const PAGE_SIZE = 100;

/**
 * Pages out of view are forgotten after this time, so that memory does not grow while
 * scrolling. Reading one again takes about a millisecond.
 */
export const PAGE_MEMORY_MS = 10_000;

export type ListRows = {
  /** `undefined` until the first page arrived. */
  total: number | undefined;
  row: (index: number) => MessageRow | undefined;
  /** Those that are here. */
  all: () => Iterable<MessageRow>;
  /** Where the row with this key is, see [`rowKey`]. */
  indexOf: (key: number) => number | undefined;
  /** When the row with this key was read, see `beginRead`. `undefined` if it is not here. */
  readOf: (key: number) => number | undefined;
  isError: boolean;
};

/**
 * Identifies a row while the list changes. A conversation stays the same when it gets a new
 * message.
 */
export function rowKey(row: MessageRow, conversations: boolean): number {
  return conversations ? row.threadId : row.id;
}

export type PagedRows = {
  rows: ListRows;
  /**
   * Whether the requested pages are here and up to date. Only call it while that matters,
   * because then the list is rendered whenever one of them is read again.
   */
  isRead: () => boolean;
};

/** Whether a page is here and is not from before a change. */
export const isCurrent = ({ data, isFetching }: UseQueryResult<unknown>) =>
  data !== undefined && !isFetching;

/** Reads the pages with these numbers. Events refresh them; nothing else does. */
export function useMailboxRows(
  mailbox: Mailbox,
  conversations: boolean,
  pages: readonly number[],
): PagedRows {
  const results = useQueries({
    queries: pages.map((page) => ({
      queryKey: keys.messagePage(mailbox, conversations, page),
      queryFn: async (): Promise<Page> => {
        const read = beginRead();
        return { read, ...(await queryMessages(mailbox, conversations, page * PAGE_SIZE, PAGE_SIZE)) };
      },
      staleTime: Infinity,
      gcTime: PAGE_MEMORY_MS,
    })),
  });
  // A new object only when a page changed, so that effects do not run too often. A `combine`
  // function cannot do this, because its result holds functions, which are never equal.
  const signature = results
    .map((result) => `${result.dataUpdatedAt}:${result.isError ? 1 : 0}`)
    .join(",");
  const rows = useMemo(() => rowsOf(results, conversations), [signature, conversations]);
  // The last count holds while new pages are read. Otherwise the list would collapse and ask for
  // the first page again. An older page must not bring back an older count either, or the list
  // could alternate between the two for ever.
  const known = useRef<Count>({ total: undefined, at: -1 });
  if (rows.count.at > known.current.at) {
    known.current = rows.count;
  }
  const { total } = known.current;
  const list = useMemo(
    () => ({
      row: rows.row,
      all: rows.all,
      indexOf: rows.indexOf,
      readOf: rows.readOf,
      isError: rows.isError,
      total,
    }),
    [rows, total],
  );
  return { rows: list, isRead: () => results.every(isCurrent) };
}

let versions = 0;

/** A number that changes whenever the queries with this key are to be read again. */
export function useVersion(queryKey: readonly unknown[]): number {
  const { data } = useQuery({
    queryKey,
    queryFn: () => ++versions,
    staleTime: Infinity,
    gcTime: 0,
  });
  return data ?? 0;
}

/** With the number of the reading. */
type Page = MessageSlice & { read: number };

/** How many rows there are, and when that was read. */
type Count = { total: number | undefined; at: number };

function rowsOf(
  results: readonly UseQueryResult<Page>[],
  conversations: boolean,
): Omit<ListRows, "total"> & { count: Count } {
  const rows = new Map<number, MessageRow>();
  const positions = new Map<number, number>();
  const reads = new Map<number, number>();
  // The most recent page knows the current count best.
  let count: Count = { total: undefined, at: -1 };
  for (const result of results) {
    const slice = result.data;
    if (!slice) {
      continue;
    }
    slice.rows.forEach((row, offset) => {
      rows.set(slice.offset + offset, row);
      positions.set(rowKey(row, conversations), slice.offset + offset);
      reads.set(rowKey(row, conversations), slice.read);
    });
    if (result.dataUpdatedAt > count.at) {
      count = { total: slice.total, at: result.dataUpdatedAt };
    }
  }
  return {
    count,
    row: (index) => rows.get(index),
    all: () => rows.values(),
    indexOf: (key) => positions.get(key),
    readOf: (key) => reads.get(key),
    isError: results.some((result) => result.isError),
  };
}
