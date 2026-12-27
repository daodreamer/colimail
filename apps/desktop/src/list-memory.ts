// Where the user was in each list, so that a list is as it was when it is shown again (DESIGN.md section
// 15.10). It is only kept in memory, and consists of numbers and the texts that were searched for.
import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState, type RefObject } from "react";

import { queryConversation } from "./api";
import type { MessageRow } from "./bindings/MessageRow";
import { LeavingRows } from "./leaving-rows";
import { PAGE_SIZE, rowKey, type ListRows, type PagedRows } from "./message-rows";
import { ROW_HEIGHT } from "./panes/ListRow";
import { keys } from "./queries";
import { pagesOf, windowAt } from "./virtual";

/** The place in more lists than this is forgotten, that of the one that was left first. */
export const MOST_LISTS = 50;
/** What is asked for one after the other may not fit together, because mail has arrived in between. */
const TRIES = 3;

/** A message that was read when its list was left. */
export type Read = {
  id: number;
  /** Whether it can still become read by itself. Not if it was read already, or if the user has decided. */
  mayMark: boolean;
};

/** What the reading pane shows, as of the last time that it was rendered. */
export type Reading = {
  /** The `rowKey` of its row. */
  key: number;
  id: number;
  seen: boolean;
  /** The message of which the user has said whether it is read. */
  decided: RefObject<number | null>;
};

/** What a list looks like when it is left. */
export type ListView = {
  /** How far down the rows it was scrolled, in pixels of rows. */
  rowsTop: number;
  viewport: number;
  /** The messages of the rows that were visible, and how far below the upper edge each of them began. */
  rows: readonly { id: number; offset: number }[];
  /** The `rowKey` of the row that was chosen, unless there were several or none. */
  active: number | null;
};

export type ListPlace = Omit<ListView, "active"> & { active: { key: number; read: Read } | null };

/** How a list begins that was shown before. */
export type ListStart = {
  rowsTop: number;
  /** The row that belongs `offset` below the upper edge. It counts more than `rowsTop`. */
  anchor: { key: number; offset: number } | null;
  /** The row to choose. */
  active: { key: number; index: number; row: MessageRow; read: Read } | null;
};

export class ListMemory {
  /** The reading pane writes it. */
  readonly reading: RefObject<Reading | null> = { current: null };
  private readonly places = new Map<string, ListPlace>();
  private readonly gone = new Map<string, LeavingRows>();

  /** The rows that were removed from this list. They count as well when it is shown again. */
  leaving(name: string): LeavingRows {
    const known = this.gone.get(name) ?? new LeavingRows();
    this.gone.set(name, known);
    return known;
  }

  get(name: string): ListPlace | undefined {
    return this.places.get(name);
  }

  keep(name: string, { active: key, ...view }: ListView): void {
    this.places.delete(name);
    const read = this.reading.current;
    // Only what was really shown. Another message must not be opened just because its list is.
    const active =
      read && read.key === key
        ? { key, read: { id: read.id, mayMark: !read.seen && read.decided.current !== read.id } }
        : null;
    if (view.rowsTop === 0 && !active) {
      // That is how every list begins.
      return;
    }
    this.places.set(name, { ...view, active });
    for (const oldest of this.places.keys()) {
      if (this.places.size <= MOST_LISTS) {
        break;
      }
      this.places.delete(oldest);
    }
  }

  /** The list begins at the top the next time. */
  drop(name: string): void {
    this.places.delete(name);
  }

  /** Does not choose any of these rows again, because they were removed. */
  forget(name: string, rows: readonly number[]): void {
    this.leaving(name).add(rows);
    const place = this.places.get(name);
    if (place?.active && rows.includes(place.active.key)) {
      this.places.set(name, { ...place, active: null });
    }
  }
}

/** Where rows are in the list now. */
export type Lookup = {
  /** Where the row of this message is. */
  find: (messageId: number) => Promise<number | null>;
  rowAt: (index: number) => Promise<MessageRow | undefined>;
};

/** What a list needs to begin where it was left. */
export type Remembered = {
  memory: ListMemory;
  /** Whether the row with this `rowKey` is being removed. */
  isGoing: (key: number) => boolean;
};

const NOT_READ: ListRows = {
  total: undefined,
  row: () => undefined,
  indexOf: () => undefined,
  readOf: () => undefined,
  isError: false,
};
const NO_PAGES: readonly number[] = [];
const FIRST_PAGE: readonly number[] = [0];

/** The pages to begin with. Those of a list that was shown before are not known yet. */
export const firstPages = (place: ListPlace | undefined) => (place ? NO_PAGES : FIRST_PAGE);

/** The pages of the rows that are rendered there, if there are as many. */
const pagesAt = (rowsTop: number, viewport: number) =>
  pagesOf(windowAt({ total: Infinity, rowHeight: ROW_HEIGHT, viewport }, rowsTop), PAGE_SIZE);

/**
 * Looks for the `place` where the list was left. Until that is found and its rows are here, the list has
 * none at all, so that it never shows another part first, and nothing can be done in between. Only the
 * pages around that place are read.
 */
export function useStart({
  place,
  paged: { rows, isRead },
  onShowPages,
  lookup,
  conversations,
  readsConversations,
  isGoing,
  hasGoal = false,
  isAtGoal = false,
}: {
  /** What it was when the list was opened. It must not change. */
  place: ListPlace | undefined;
  paged: PagedRows;
  onShowPages: (pages: readonly number[]) => void;
  lookup: Lookup;
  /** Whether the rows are conversations. */
  conversations: boolean;
  /** Whether a message is shown together with its conversation. */
  readsConversations: boolean;
  isGoing: (key: number) => boolean;
  /** Whether there is a message to choose instead, if it is in this list. */
  hasGoal?: boolean;
  /** Whether it is. */
  isAtGoal?: boolean;
}): { data: ListRows; start: ListStart | null; showPages: (pages: readonly number[]) => void } {
  const client = useQueryClient();
  /** `undefined` while it is looked for. */
  const [start, setStart] = useState<ListStart | null | undefined>(place ? undefined : null);
  const [found, setFound] = useState<ListStart | null>(null);
  const [attempt, setAttempt] = useState(1);
  const isPending = start === undefined;
  // It has to fit to what was found, so what was read before a change is not enough.
  const isHere = isPending && (rows.isError || isRead());
  useEffect(() => {
    if (!place || !isPending) {
      return;
    }
    let isCurrent = true;
    const readConversation = readsConversations
      ? (id: number) =>
          // The reading pane needs it next.
          client.fetchQuery({ queryKey: keys.conversation(id), queryFn: () => queryConversation(id) })
      : undefined;
    locate(place, lookup, conversations, readConversation).then(
      (next) => {
        if (isCurrent) {
          onShowPages(pagesAt(next.rowsTop, place.viewport));
          setFound(next);
        }
      },
      () => {
        if (isCurrent) {
          onShowPages(FIRST_PAGE);
          setStart(null);
        }
      },
    );
    return () => {
      isCurrent = false;
    };
  }, [place, isPending, attempt, lookup, conversations, readsConversations, client, onShowPages]);

  const latest = useRef(isGoing);
  latest.current = isGoing;
  useEffect(() => {
    if (!isPending) {
      return;
    }
    if (isAtGoal) {
      onShowPages(FIRST_PAGE);
      setStart(null);
      return;
    }
    if (hasGoal || !found || !isHere) {
      return;
    }
    const { anchor, active } = found;
    if (anchor && !rows.isError && rows.indexOf(anchor.key) === undefined && attempt < TRIES) {
      setFound(null);
      setAttempt(attempt + 1);
      return;
    }
    setStart({ ...found, active: active && !latest.current(active.key) ? active : null });
  }, [isPending, isAtGoal, hasGoal, found, isHere, rows, attempt, onShowPages]);

  return {
    data: isPending ? NOT_READ : rows,
    start: start ?? null,
    // A list without rows asks for the first page.
    showPages: useCallback(
      (pages) => {
        if (!isPending) {
          onShowPages(pages);
        }
      },
      [isPending, onShowPages],
    ),
  };
}

/** Where the user was in `place`, by what the list has now. */
async function locate(
  place: ListPlace,
  { find, rowAt }: Lookup,
  conversations: boolean,
  readConversation: ((messageId: number) => Promise<readonly MessageRow[]>) | undefined,
): Promise<ListStart> {
  const findActive = async ({ key, read }: NonNullable<ListPlace["active"]>) => {
    for (let count = 0; count < TRIES; count++) {
      // Any message of a conversation tells where that is.
      const index = await find(conversations ? read.id : key);
      if (index === null) {
        return null;
      }
      const row = await rowAt(index);
      if (row && rowKey(row, conversations) === key) {
        // If the message is not shown for this row any more, another one would be.
        const all = (await readConversation?.(row.id)) ?? [];
        const isHere = all.length > 0 ? all.some(({ id }) => id === read.id) : row.id === read.id;
        return isHere ? { key, index, row, read } : null;
      }
    }
    return null;
  };
  const findTop = async () => {
    // At the very top, new mail is what the user wants to see.
    for (const { id, offset } of place.rowsTop > 0 ? place.rows : []) {
      const index = await find(id);
      const row = index === null ? undefined : await rowAt(index);
      // A conversation that has got a new message is somewhere else now, and not where the user was.
      if (index !== null && row?.id === id) {
        return {
          rowsTop: Math.max(0, index * ROW_HEIGHT - offset),
          anchor: { key: rowKey(row, conversations), offset },
        };
      }
    }
    return { rowsTop: place.rowsTop, anchor: null };
  };
  const [top, active] = await Promise.all([
    findTop(),
    // Without it, the list is still where it was.
    place.active && findActive(place.active).catch(() => null),
  ]);
  return { ...top, active };
}
