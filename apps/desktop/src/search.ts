// What the user searches for, and the rows of what was found.
import { useQueries, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { queryRows } from "./api";
import type { MessageRow } from "./bindings/MessageRow";
import { beginRead } from "./leaving-rows";
import { isCurrent, PAGE_SIZE, type ListRows, type PagedRows } from "./message-rows";
import { keys } from "./queries";

/** Searching starts when the user has stopped typing for this long. */
export const SEARCH_DELAY_MS = 200;

export type Search = {
  /** What is in the search box. */
  text: string;
  /** The text to search for, or "" for no search. Follows `text` after a short while. */
  query: string;
  /** Only in this account. */
  accountId: number | null;
  setText: (text: string) => void;
  /** While an input method composes, the text is not what the user means yet. */
  setComposing: (composing: boolean) => void;
  setAccountId: (id: number | null) => void;
  /** Searches at once. */
  submit: () => void;
  clear: () => void;
};

export function useSearch(): Search {
  const [text, setText] = useState("");
  const [query, setQuery] = useState("");
  const [isComposing, setComposing] = useState(false);
  const [accountId, setAccountId] = useState<number | null>(null);
  useEffect(() => {
    if (isComposing) {
      return;
    }
    const next = text.trim();
    const timer = setTimeout(() => setQuery(next), next === "" ? 0 : SEARCH_DELAY_MS);
    return () => clearTimeout(timer);
  }, [text, isComposing]);
  const clear = useCallback(() => {
    setText("");
    setQuery("");
    setAccountId(null);
  }, []);
  return useMemo(
    () => ({
      text,
      query,
      accountId,
      setText,
      setComposing,
      setAccountId,
      submit: () => setQuery(text.trim()),
      clear,
    }),
    [text, query, accountId, clear],
  );
}

/** What the results of a search are known by. */
export const searchName = (query: string, accountId: number | null) =>
  JSON.stringify([query, accountId]);

/**
 * The rows of these messages that `query` found, of which only the given pages are read. When `ids`
 * changes, the known rows stay while the pages are read again.
 */
export function useFoundRows(
  search: string,
  query: string,
  ids: readonly number[],
  pages: readonly number[],
): PagedRows {
  const client = useQueryClient();
  const current = useRef(ids);
  current.current = ids;
  const results = useQueries({
    queries: pages.map((page) => ({
      queryKey: keys.searchRows(search, page),
      queryFn: async () => {
        const read = beginRead();
        const asked = current.current.slice(page * PAGE_SIZE, (page + 1) * PAGE_SIZE);
        return { read, rows: await queryRows(asked, query) };
      },
      enabled: ids.length > page * PAGE_SIZE,
      staleTime: Infinity,
      // A page that is not shown would not be read again when `ids` changes.
      gcTime: 0,
    })),
  });
  const known = useRef(ids);
  useEffect(() => {
    if (known.current !== ids) {
      known.current = ids;
      void client.invalidateQueries({ queryKey: keys.searchRows(search) });
    }
  }, [client, ids, search]);

  const signature = results
    .map((result) => `${result.dataUpdatedAt}:${result.isError ? 1 : 0}`)
    .join(",");
  const positions = useMemo(() => new Map(ids.map((id, index) => [id, index])), [ids]);
  const list = useMemo<ListRows>(() => {
    const rows = new Map<number, MessageRow>();
    const reads = new Map<number, number>();
    for (const { data } of results) {
      for (const row of data?.rows ?? []) {
        rows.set(row.id, row);
        reads.set(row.id, data?.read ?? 0);
      }
    }
    return {
      total: ids.length,
      row: (index) => rows.get(ids[index] ?? -1),
      all: () => rows.values(),
      indexOf: (id) => positions.get(id),
      readOf: (id) => reads.get(id),
      isError: results.some((result) => result.isError),
    };
  }, [signature, ids, positions]);
  return {
    rows: list,
    // Pages behind the end are never read.
    isRead: () =>
      results.every(
        (result, at) => isCurrent(result) || ids.length <= (pages[at] ?? 0) * PAGE_SIZE,
      ),
  };
}
