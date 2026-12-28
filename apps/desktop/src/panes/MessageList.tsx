// A list of messages or conversations in the middle pane. Only the visible rows exist (virtual.ts), and only their
// pages are read (message-rows.ts), so a list of any size scrolls in constant memory.
import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  type Ref,
} from "react";

import type { Mark } from "@/bindings/Mark";
import type { MessageRow } from "@/bindings/MessageRow";
import { Menu, type MenuItem, type MenuPlace } from "@/components/menu";
import type { NamedFolder } from "@/folders";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import type { LeavingRows } from "@/leaving-rows";
import type { ListStart, ListView, Read } from "@/list-memory";
import { PAGE_SIZE, rowKey, type ListRows } from "@/message-rows";
import * as choice from "@/selection";
import { useSelectionCheck, type FindMissing } from "@/selection-check";
import {
  contentHeight,
  pagesOf,
  rowOffset,
  scrollIntoView,
  scrollRatio,
  scrollTopFor,
  visibleWindow,
  windowAt,
  type Geometry,
} from "@/virtual";

import { ListRow, Placeholder, ROW_HEIGHT, type AccountLabel } from "./ListRow";
import { LEAVE_MS, QUIET_MS, rowId, useListMotion } from "./list-motion";

const JUMP_DELAY_MS = 60;

/** How far from the left a menu opens that a key has opened. That is where the text of a row starts. */
const MENU_INDENT = 30;

/** Looking for the account of more chosen messages than this takes too long. */
const MAX_COMPARED = 5000;

/**
 * A row that has just moved was not what the user has aimed at. This long after it did, it cannot be
 * deleted with the mouse.
 */
export const AIM_MS = 300;

/** Rows that something is done with. They stay the same, whatever happens to the list meanwhile. */
export type RowChoice = {
  /** Their `rowKey`s. */
  keys: ReadonlySet<number>;
  /** The one that the others go along with, if it is here. */
  row: MessageRow | undefined;
  /** The account of all of them. `undefined` if there are several, or if that is not known. */
  accountId: number | undefined;
};

/** What can be done with rows that do not have to be chosen. */
export type RowCommands = {
  /** Deleting is final in this list. */
  isTrash: boolean;
  /** Deletes a row, whatever is chosen. */
  onDelete: (rows: RowChoice) => void;
  /** What is in the menu of these rows. */
  menuItems: (rows: RowChoice) => MenuItem[];
};

export type ListHandle = {
  /** Moves the active message, as J and K do. */
  step: (offset: 1 | -1) => void;
  /** Moves the focus to the list, and to its first message if none is active. */
  enter: () => void;
  /**
   * After the rows with these `rowKey`s were removed: goes on to the next one, unless the user has
   * chosen another one meanwhile, or others are still chosen. `slide` says whether they really leave this list. Then they slide
   * away until the list is read again. Otherwise they stay as they are. Returns the `rowKey` of the
   * next one, unless there is none or the user is somewhere else.
   */
  leave: (slide: boolean, keys: readonly number[]) => number | undefined;
  /** What is chosen now, also if that has not been rendered yet, as right after `leave`. */
  chosen: () => RowChoice;
  /** Whether a row was removed and is only here until the list is read again. */
  isLeaving: (key: number) => boolean;
  /** Looks whether what is chosen is still here, after a command that was to remove some of it has ended. */
  check: () => void;
  /** Chooses nothing, because the user has decided that everything here is to go. */
  clear: () => void;
};

/** Where a row is, and its `rowKey`. */
export type RowPlace = { index: number; key: number };

export type ListState = {
  /**
   * The message for the reading pane. If nothing is `chosen`, another program has removed it from the
   * list while it was read.
   */
  active: MessageRow | undefined;
  /** Where that is in the list. It changes together with `active`, or when the row moves. */
  index: number | undefined;
  /** The messages or conversations that are chosen, by `rowKey`. */
  chosen: ReadonlySet<number>;
  /** The account of all of them. `undefined` if there are several, or if that is not known. */
  accountId: number | undefined;
  /** What was read of `active` when the list was left, if it is chosen because of that. */
  read?: Read | undefined;
};

/** Changes rows by their `rowKey`. */
export type MarkRows = (keys: readonly number[], mark: Mark, value: boolean) => void;

export function MessageList({
  data,
  conversations,
  onShowPages,
  readIds,
  version,
  findMissing,
  isGoing,
  leaving,
  onReadAgain,
  empty,
  accountLabels,
  folderOf,
  goal,
  start = null,
  onLeave,
  handle,
  onChange,
  onMark,
  onEdit,
  isTrash,
  onDelete,
  menuItems,
}: {
  data: ListRows;
  /** Whether each row stands for a conversation. The choice then consists of thread IDs. */
  conversations: boolean;
  /** Asks for `data` to have the rows of these pages. It starts with page 0. */
  onShowPages: (pages: readonly number[]) => void;
  /** The IDs of the messages or threads at some positions, whose rows may not be in `data`. */
  readIds: (offset: number, limit: number) => Promise<readonly number[]>;
  /** Changes when rows may have left the list. */
  version: number;
  findMissing: FindMissing;
  /** Whether a command is removing the row with this `rowKey`, or has done so. */
  isGoing: (key: number) => boolean;
  /** The rows that were removed, also before this was rendered for the first time. */
  leaving: LeavingRows;
  /** Reads the list again, because it still has some of them. */
  onReadAgain?: () => void;
  /** What to show instead of a list without rows. */
  empty: ReactNode;
  /** Shows the account of each message. */
  accountLabels?: ReadonlyMap<number, AccountLabel>;
  /** Shows the folder of each message. */
  folderOf?: (row: MessageRow) => NamedFolder | undefined;
  /** A row to choose as soon as it can be shown. Every new object counts once. */
  goal?: RowPlace | null;
  /** Where to begin, with the first `data` that has a `total`. Without it, that is the top. */
  start?: ListStart | null;
  /** Told how it was when it goes away, unless it never had anything to show. */
  onLeave?: (view: ListView) => void;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  /** Continues a draft. Its row does that with a double click or Enter. */
  onEdit: (messageId: number) => void;
} & RowCommands) {
  const { t } = useI18n();
  const scroller = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(600);
  const [selection, showSelection] = useState<choice.Selection>(choice.empty);
  // Whatever happens next starts from here, whether it has been rendered or not.
  const latest = useRef(selection);
  const setSelection = useCallback(
    (next: choice.Selection | ((current: choice.Selection) => choice.Selection)) => {
      latest.current = typeof next === "function" ? next(latest.current) : next;
      showSelection(latest.current);
    },
    [],
  );
  /** Whether it was removed. Until the list is read again it is still in `data`. */
  const isLeaving = useCallback((key: number) => leaving.has(key, data), [leaving, data]);
  const readAgain = useRef<{ data: ListRows; read: typeof onReadAgain; timer?: number }>({
    data,
    read: onReadAgain,
  });
  readAgain.current.data = data;
  readAgain.current.read = onReadAgain;
  /** An event says that the list has changed. In case there is none, it is read again after a while. */
  const settleLeaving = useCallback(() => {
    const { current } = readAgain;
    clearTimeout(current.timer);
    if (leaving.settle(current.data) && !current.data.isError) {
      current.timer = window.setTimeout(() => current.read?.(), LEAVE_MS);
    }
  }, [leaving]);
  useEffect(() => {
    settleLeaving();
    const { current } = readAgain;
    return () => clearTimeout(current.timer);
  }, [data, settleLeaving]);
  // Kept apart from the pages, which may be forgotten while the message is still shown.
  const [shownRow, setShownRow] = useState<
    { row: MessageRow; index: number; read?: Read | undefined } | undefined
  >(undefined);
  const quietUntil = useRef(0);
  const keepQuiet = useCallback(() => {
    quietUntil.current = performance.now() + QUIET_MS;
  }, []);

  const total = data.total ?? 0;
  const geometry: Geometry = useMemo(
    () => ({ total, rowHeight: ROW_HEIGHT, viewport }),
    [total, viewport],
  );
  // Before anything is shown, so that the top is never seen.
  const [begun, setBegun] = useState<ListStart | null>(null);
  if (start && start !== begun && data.total !== undefined) {
    setBegun(start);
    const { anchor, active } = start;
    const index = anchor ? data.indexOf(anchor.key) : undefined;
    const wantedTop =
      anchor && index !== undefined ? index * ROW_HEIGHT - anchor.offset : start.rowsTop;
    setScrollTop(scrollTopFor(geometry, windowAt(geometry, wantedTop).rowsTop));
    if (active) {
      const { key, index, row, read } = active;
      showSelection(choice.only(key, index));
      setShownRow({ row, index, read });
    }
  }
  const visible = visibleWindow(geometry, scrollTop);
  const pageKey = pagesOf(visible, PAGE_SIZE).join(",");
  // Pages next to the ones shown are read at once, as for the wheel or the keyboard. Far jumps,
  // as from dragging the scroll bar, wait until the position rests: otherwise every position
  // passed would be read, and the one stopped at would wait behind all of them.
  const shown = useRef<readonly number[]>([0]);
  useEffect(() => {
    const next = pageKey.split(",").map(Number);
    const show = () => {
      shown.current = next;
      onShowPages(next);
    };
    if (next.some((page) => shown.current.some((old) => Math.abs(old - page) <= 1))) {
      show();
      return;
    }
    const timer = setTimeout(show, JUMP_DELAY_MS);
    return () => clearTimeout(timer);
  }, [pageKey, onShowPages]);

  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) {
      return;
    }
    const measure = () => {
      keepQuiet();
      setViewport(element.clientHeight || 600);
    };
    measure();
    if (typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [keepQuiet]);

  // When the list is scaled, a wheel step would skip many rows; scroll by the rows instead.
  const ratio = scrollRatio(geometry);
  useEffect(() => {
    const element = scroller.current;
    if (!element || ratio <= 1) {
      return;
    }
    const onWheel = (event: WheelEvent) => {
      if (event.ctrlKey) {
        return;
      }
      event.preventDefault();
      const lines = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? ROW_HEIGHT : 1;
      const pages = event.deltaMode === WheelEvent.DOM_DELTA_PAGE ? element.clientHeight : 1;
      element.scrollTop += (event.deltaY * lines * pages) / ratio;
    };
    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, [ratio]);

  const scrollTo = useCallback(
    (top: number) => {
      const element = scroller.current;
      if (element) {
        keepQuiet();
        element.scrollTop = top;
        setScrollTop(element.scrollTop);
      }
    },
    [keepQuiet],
  );

  // The rest of beginning there. What was rendered fits already.
  const begin = useRef(() => {});
  begin.current = () => {
    latest.current = selection;
    shown.current = pagesOf(visible, PAGE_SIZE);
    scrollTo(scrollTop);
  };
  useLayoutEffect(() => {
    if (begun) {
      begin.current();
    }
  }, [begun]);

  const leaveView = useRef(() => {});
  useLayoutEffect(() => {
    leaveView.current = () => {
      if (data.total === undefined) {
        return;
      }
      const { rowsTop } = visible;
      const { first, last } = windowAt(geometry, rowsTop, 0);
      const { ids, active } = latest.current;
      onLeave?.({
        rowsTop,
        viewport,
        rows: Array.from({ length: last - first }, (_, at) => first + at).flatMap((index) => {
          const row = data.row(index);
          return row ? [{ id: row.id, offset: index * ROW_HEIGHT - rowsTop }] : [];
        }),
        active: active && ids.size === 1 && ids.has(active.id) ? active.id : null,
      });
    };
  });
  useLayoutEffect(() => () => leaveView.current(), []);

  // New mail above the visible rows would push them down. Keep the top row where it was,
  // unless the list is scrolled to the very top, where new mail should appear.
  const anchor = useRef<{ id: number; index: number; delta: number; scrollTop: number } | null>(
    null,
  );
  useLayoutEffect(() => {
    const element = scroller.current;
    const last = anchor.current;
    if (element && last && last.scrollTop === element.scrollTop && last.scrollTop > 0) {
      const index = data.indexOf(last.id);
      if (index !== undefined) {
        const wantedTop = index * ROW_HEIGHT + last.delta;
        if (Math.abs(wantedTop - visible.rowsTop) >= 1) {
          anchor.current = null;
          scrollTo(scrollTopFor(geometry, wantedTop));
          return;
        }
      }
    }
    const top = Math.floor(visible.rowsTop / ROW_HEIGHT);
    const row = data.row(top);
    anchor.current = row
      ? {
          id: rowKey(row, conversations),
          index: top,
          delta: visible.rowsTop - top * ROW_HEIGHT,
          scrollTop: element?.scrollTop ?? 0,
        }
      : null;
  });

  // Keep the active message and its row current as the list changes.
  useEffect(() => {
    setSelection((current) => choice.relocate(current, data.indexOf));
  }, [data, setSelection]);
  const activeId = selection.active?.id;
  useEffect(() => {
    if (activeId === undefined) {
      setShownRow(undefined);
      return;
    }
    const index = data.indexOf(activeId);
    const row = index === undefined ? undefined : data.row(index);
    setShownRow((known) => {
      if (index !== undefined && row) {
        if (known?.row === row && known.index === index) {
          return known;
        }
        const isSame = known && rowKey(known.row, conversations) === activeId;
        return { row, index, read: isSame ? known.read : undefined };
      }
      // Its page is on its way, or out of view: keep what is known about it.
      return known && rowKey(known.row, conversations) === activeId ? known : undefined;
    });
  }, [data, activeId, conversations]);
  /** The last list that had the active row, which tells what was next to it. */
  const lastWithActive = useRef(data);
  useEffect(() => {
    if (activeId === undefined || data.indexOf(activeId) !== undefined) {
      lastWithActive.current = data;
    }
  }, [data, activeId]);

  const accountId = useMemo(() => commonAccount(data, selection.ids), [data, selection.ids]);
  // The row follows the choice right after this. Until then it is the one before, which must not be opened.
  const isBehind = shownRow !== undefined && rowKey(shownRow.row, conversations) !== activeId;
  useEffect(() => {
    if (!isBehind) {
      onChange({
        active: shownRow?.row,
        index: shownRow?.index,
        chosen: selection.ids,
        accountId,
        read: shownRow?.read,
      });
    }
  }, [isBehind, shownRow, selection.ids, accountId, onChange]);

  const check = useSelectionCheck({
    ids: selection.ids,
    current: () => latest.current.ids,
    version,
    findMissing,
    isGoing,
    onGone: (gone) => setSelection((current) => choice.without(current, gone)),
  });

  // Where the active row is now. `relocate` follows only after this has been shown.
  const isLost = choice.isLost(selection);
  const activeIndex =
    selection.active === null || isLost
      ? undefined
      : (data.indexOf(selection.active.id) ?? selection.active.index);
  const isInView =
    activeIndex !== undefined && activeIndex >= visible.first && activeIndex < visible.last;
  const rowInView = isInView ? data.row(activeIndex) : undefined;
  // A single choice is one element that moves from row to row. Several rows each have a background.
  const pillPlace: RowPlace | null =
    isInView &&
    rowInView &&
    selection.ids.size === 1 &&
    selection.ids.has(rowKey(rowInView, conversations)) &&
    rowKey(rowInView, conversations) === selection.active?.id
      ? { key: selection.active.id, index: activeIndex }
      : null;
  const { pill, slideAway } = useListMotion(scroller, quietUntil, {
    data,
    conversations,
    rowHeight: ROW_HEIGHT,
    viewport,
    scrollTop,
    visible,
    pill: pillPlace,
  });

  // Requests for IDs can come back after the user chose something else.
  const request = useRef(0);

  /** The IDs at these positions, if their pages are here. */
  const loadedIds = useCallback(
    (from: number, to: number): number[] | undefined => {
      const ids = [];
      for (let index = from; index <= to; index++) {
        const row = data.row(index);
        if (!row) {
          return undefined;
        }
        ids.push(rowKey(row, conversations));
      }
      return ids;
    },
    [data, conversations],
  );

  const show = useCallback(
    (index: number) => {
      const element = scroller.current;
      const top = element && scrollIntoView(geometry, element.scrollTop, index);
      if (top !== undefined && top !== null) {
        scrollTo(top);
      }
    },
    [geometry, scrollTo],
  );

  const lastGoal = useRef<RowPlace | null>(null);
  useEffect(() => {
    if (goal && goal !== lastGoal.current && goal.index < total) {
      lastGoal.current = goal;
      leaving.delete(goal.key);
      request.current++;
      show(goal.index);
      setSelection(choice.only(goal.key, goal.index));
      scroller.current?.focus();
    }
  }, [goal, total, show, setSelection, leaving]);

  /** The row at this position or, if that was removed, the next one that was not. */
  const nearest = useCallback(
    (index: number, way: number) => {
      for (const step of [way, -way]) {
        for (let at = index; at >= 0 && at < total; at += step) {
          const row = data.row(at);
          if (!row || !isLeaving(rowKey(row, conversations))) {
            return at;
          }
        }
      }
      return undefined;
    },
    [conversations, data, isLeaving, total],
  );

  /**
   * Makes the message at `index` active, alone or with the range from the anchor. When the rows
   * are here this happens at once, so that keys pressed quickly each start from the last one.
   * Instead of a row that was removed, it is the next one that way.
   */
  const moveTo = useCallback(
    (index: number, way: 1 | -1, extend: boolean) => {
      if (total === 0) {
        return;
      }
      const selection = latest.current;
      const target = nearest(Math.min(Math.max(index, 0), total - 1), way);
      if (target === undefined) {
        return;
      }
      const ticket = ++request.current;
      show(target);
      // From a message that is gone, no range can start.
      const span = extend && !choice.isLost(selection) ? choice.rangeFrom(selection, target) : undefined;
      const finish = (id: number, ids: readonly number[]) => {
        if (ticket === request.current) {
          setSelection(
            span
              ? choice.range(selection, ids.filter((key) => !isLeaving(key)), { id, index: target })
              : choice.only(id, target),
          );
        }
      };
      const row = data.row(target);
      const id = row && rowKey(row, conversations);
      const ids = span ? loadedIds(span.from, span.to) : [];
      if (id !== undefined && ids !== undefined) {
        finish(id, ids);
        return;
      }
      void (async () => {
        const found = id ?? (await readIds(target, 1))[0];
        if (found === undefined) {
          return;
        }
        const all =
          ids ?? (span ? await readIds(span.from, span.to - span.from + 1) : []);
        finish(found, all);
      })();
    },
    [conversations, data, isLeaving, loadedIds, nearest, readIds, setSelection, show, total],
  );

  const step = useCallback(
    (offset: number, extend = false) => {
      const { active } = latest.current;
      const way = offset > 0 ? 1 : -1;
      if (active && choice.isLost(latest.current) && data.indexOf(active.id) === undefined) {
        // What was next to it is one step away.
        const last = lastWithActive.current;
        const at = last.indexOf(active.id);
        let next = way > 0 ? active.index : active.index - 1;
        for (let index = at; index !== undefined; ) {
          index += way;
          const row = last.row(index);
          const here = row && data.indexOf(rowKey(row, conversations));
          if (!row || here !== undefined) {
            next = here ?? next;
            break;
          }
        }
        moveTo(next + offset - way, way, false);
        return;
      }
      const from = active?.index;
      moveTo(from === undefined ? (offset > 0 ? 0 : total - 1) : from + offset, way, extend);
    },
    [conversations, data, moveTo, total],
  );
  const enter = useCallback(() => {
    scroller.current?.focus();
    if (!latest.current.active) {
      moveTo(0, 1, false);
    }
  }, [moveTo]);
  const leave = useCallback(
    (slide: boolean, keys: readonly number[]) => {
      const selection = latest.current;
      const removed = new Set(keys);
      if (slide) {
        slideAway(removed);
        leaving.add(removed);
        settleLeaving();
      }
      const active = selection.active;
      const others = [...selection.ids].filter((key) => !removed.has(key));
      const hasChosen = others.length < selection.ids.size;
      if (hasChosen && others.length > 0 && (!active || removed.has(active.id))) {
        // Only some of those that are chosen were removed. None of the others was opened.
        setSelection({ ...selection, ids: new Set(others), active: null });
        return undefined;
      }
      if (active ? !removed.has(active.id) : !keys.some((key) => selection.ids.has(key))) {
        // The user has gone on already.
        if (keys.some((key) => selection.ids.has(key))) {
          setSelection({ ...selection, ids: new Set(others) });
        }
        return undefined;
      }
      request.current++;
      const isLeft = (key: number) =>
        data.indexOf(key) !== undefined &&
        !removed.has(key) &&
        !selection.ids.has(key) &&
        !isLeaving(key);
      // The next older one, or else the next newer one. Only among the rows that are here: whoever
      // removes hundreds of messages at once does not go on reading right after them.
      const nextTo = (rows: ListRows, from: number) => {
        for (const step of [1, -1]) {
          let index = step === 1 ? from : from - 1;
          for (let row = rows.row(index); row; row = rows.row(index)) {
            const key = rowKey(row, conversations);
            if (isLeft(key)) {
              return key;
            }
            index += step;
          }
        }
        return undefined;
      };
      // The list may have been read again before the command was done. Then `active.index` can be old, and
      // if the row is gone already, only the list before knows what was next to it. That list may be from
      // another part of the folder, so it only counts if the place where the row was is here.
      const last = lastWithActive.current;
      const from = active ? data.indexOf(active.id) : 0;
      const before = active ? last.indexOf(active.id) : undefined;
      const index = active?.index ?? 0;
      const isPlaceHere = data.row(Math.min(index, total - 1)) !== undefined;
      const key =
        from === undefined && before !== undefined && isPlaceHere
          ? nextTo(last, before)
          : nextTo(data, from ?? index);
      const next = key === undefined ? undefined : data.indexOf(key);
      setSelection(
        key !== undefined && next !== undefined ? choice.only(key, next) : choice.empty,
      );
      return key;
    },
    [conversations, data, isLeaving, leaving, setSelection, settleLeaving, slideAway, total],
  );
  const chosen = useCallback(() => {
    const { ids, active } = latest.current;
    const index = active ? data.indexOf(active.id) : undefined;
    return {
      keys: ids,
      row: index === undefined ? undefined : data.row(index),
      accountId: commonAccount(data, ids),
    };
  }, [data]);
  const clear = useCallback(() => setSelection(() => choice.empty), [setSelection]);
  useImperativeHandle(
    handle,
    () => ({ step, enter, leave, chosen, isLeaving, check, clear }),
    [step, enter, leave, chosen, isLeaving, check, clear],
  );

  const only = (row: MessageRow): RowChoice => ({
    keys: new Set([rowKey(row, conversations)]),
    row,
    accountId: row.accountId,
  });

  // The rows move while somebody aims at one of them: others were deleted, or new mail has arrived.
  const moved = useRef(new Map<number, { at: number; from: number | undefined }>());
  const shownAt = useRef<{ data: ListRows; tops: ReadonlyMap<number, number> } | null>(null);
  useLayoutEffect(() => {
    const before = shownAt.current;
    const tops = new Map<number, number>();
    for (let index = visible.first; index < visible.last; index++) {
      const row = data.row(index);
      if (row) {
        tops.set(rowKey(row, conversations), index * ROW_HEIGHT - visible.rowsTop);
      }
    }
    shownAt.current = { data, tops };
    // Whoever scrolls knows that they move.
    if (before && before.data !== data) {
      const now = performance.now();
      const recent = [...moved.current].filter(([, { at }]) => now - at < AIM_MS);
      moved.current = new Map(recent);
      const inPlace = new Map([...before.tops].map(([key, top]) => [top, key]));
      for (const [key, top] of tops) {
        // Where there was no row, nobody has aimed at another one.
        if ((inPlace.get(top) ?? key) !== key) {
          moved.current.set(key, { at: now, from: before.tops.get(key) });
        }
      }
    }
    // Mail above what is shown moves them only until the list has scrolled, which nobody sees.
    for (const [key, { from }] of moved.current) {
      if (from !== undefined && tops.get(key) === from) {
        moved.current.delete(key);
      }
    }
  });
  /** Whether the clicks that follow each other this quickly have deleted a row already. */
  const hasDeleted = useRef(false);
  const deleteRow = useRef((_key: number) => {});
  deleteRow.current = (key) => {
    const index = data.indexOf(key);
    const row = index === undefined ? undefined : data.row(index);
    const at = moved.current.get(key)?.at;
    if (row && !isLeaving(key) && !(at !== undefined && performance.now() - at < AIM_MS)) {
      hasDeleted.current = true;
      onDelete(only(row));
    }
  };
  // Always the same, so that scrolling does not render the rows again.
  const onDeleteRow = useCallback((key: number) => deleteRow.current(key), []);

  const [menu, setMenu] = useState<{
    /** The row that it was opened for. */
    key: number | undefined;
    /** Whether it is about nothing else. */
    isAlone: boolean;
    place: MenuPlace;
    /** They are from when it was opened, and so are the rows that they are for. */
    items: readonly MenuItem[];
  } | null>(null);
  const openMenu = (rows: RowChoice, key: number | undefined, place: MenuPlace) =>
    setMenu({
      key,
      isAlone: rows.keys.size === 1,
      place,
      items: menuItems(rows),
    });
  const menuKey = menu?.key;
  const lastData = useRef(data);
  useEffect(() => {
    const before = lastData.current;
    lastData.current = data;
    if (
      menuKey !== undefined &&
      before.indexOf(menuKey) !== undefined &&
      data.indexOf(menuKey) === undefined
    ) {
      // The row is gone, so there is nothing left that the menu could be about.
      setMenu(null);
    }
  }, [data, menuKey]);

  const onContextMenu = (event: MouseEvent<HTMLDivElement>) => {
    const target = event.target as Element;
    const index = rowIndexOf(target);
    const row = index === undefined ? undefined : data.row(index);
    if (row) {
      event.preventDefault();
      const key = rowKey(row, conversations);
      if (!isLeaving(key)) {
        const { ids } = latest.current;
        openMenu(ids.has(key) ? { ...chosen(), row } : only(row), key, {
          x: event.clientX,
          y: event.clientY,
        });
      }
      return;
    }
    // The keys for it are pressed in the list, not in a row. The mouse is next to the rows then.
    const element = scroller.current;
    if (target !== element || event.button === 2) {
      return;
    }
    event.preventDefault();
    const rows = chosen();
    const active = latest.current.active;
    const box = element.getBoundingClientRect();
    if (!active) {
      if (rows.keys.size > 0) {
        openMenu(rows, undefined, { x: box.left, y: box.top });
      }
      return;
    }
    if (isLeaving(active.id) || rows.keys.size === 0) {
      return;
    }
    const at = data.indexOf(active.id) ?? active.index;
    show(at);
    // Its page may be out of view, but then it is known from when it was chosen.
    const known = shownRow && rowKey(shownRow.row, conversations) === active.id ? shownRow.row : undefined;
    openMenu({ ...rows, row: rows.row ?? known }, active.id, {
      x: box.left + MENU_INDENT,
      y: box.top + rowOffset(geometry, element.scrollTop, at) - element.scrollTop + ROW_HEIGHT,
    });
  };

  const chooseAll = async () => {
    const ticket = ++request.current;
    const ids = await readIds(0, total);
    if (ticket === request.current) {
      setSelection({ ...selection, ids: new Set(ids) });
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const page = Math.max(1, Math.floor(viewport / ROW_HEIGHT) - 1);
    const command = event.ctrlKey || event.metaKey;
    const moves: Record<string, () => void> = {
      ArrowDown: () => step(1, event.shiftKey),
      ArrowUp: () => step(-1, event.shiftKey),
      PageDown: () => step(page, event.shiftKey),
      PageUp: () => step(-page, event.shiftKey),
      Home: () => moveTo(0, 1, event.shiftKey),
      End: () => moveTo(total - 1, -1, event.shiftKey),
      Escape: () => {
        if (selection.active && !isLost) {
          setSelection(choice.only(selection.active.id, selection.active.index));
        }
      },
    };
    let action = event.altKey || command ? undefined : moves[event.key];
    const at = selection.active && !isLost ? data.indexOf(selection.active.id) : undefined;
    const active = at === undefined ? undefined : data.row(at);
    if (event.key === "Enter" && !event.altKey && !command && active?.draft) {
      action = () => onEdit(active.id);
    }
    if (command && !event.altKey && event.key.toLowerCase() === "a") {
      action = () => void chooseAll();
    }
    if (action) {
      event.preventDefault();
      action();
    }
  };

  const onRowClick = (event: MouseEvent, id: number, index: number) => {
    if (isLeaving(id)) {
      return;
    }
    request.current++;
    if (event.shiftKey) {
      moveTo(index, 1, true);
      return;
    }
    if (event.ctrlKey || event.metaKey) {
      setSelection((current) => choice.toggle(current, id, index));
      return;
    }
    setSelection(choice.only(id, index));
  };

  const rows = [];
  for (let index = visible.first; index < visible.last; index++) {
    const row = data.row(index);
    const top = rowOffset(geometry, scrollTop, index);
    const id = row && rowKey(row, conversations);
    const folder = row && folderOf?.(row);
    rows.push(
      row && id !== undefined ? (
        <ListRow
          key={`r${id}`}
          row={row}
          rowKey={id}
          index={index}
          total={total}
          top={top}
          isSelected={selection.ids.has(id)}
          hasPill={pillPlace?.key === id}
          isActive={!isLost && selection.active?.id === id}
          hasMenu={menu !== null && menu.isAlone && menuKey === id}
          isTrash={isTrash}
          account={accountLabels?.get(row.accountId)}
          folderName={folder?.name}
          folderLabel={folder?.label}
          onClick={(event) => onRowClick(event, id, index)}
          onDoubleClick={row.draft ? () => onEdit(row.id) : undefined}
          onMark={onMark}
          onDelete={onDeleteRow}
        />
      ) : (
        <Placeholder key={`p${index}`} top={top} />
      ),
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {data.isError && (
        <p role="alert" className="p-4 text-destructive">
          {t("list.loadFailed")}
        </p>
      )}
      {data.total === 0 && empty}
      <div
        ref={scroller}
        role="listbox"
        aria-label={t("list.label")}
        aria-multiselectable
        aria-activedescendant={isInView && activeId !== undefined ? rowId(activeId) : undefined}
        tabIndex={0}
        data-pane-focus=""
        className={cn(
          "group/list relative min-h-0 flex-1 overflow-y-auto -outline-offset-2 [overflow-anchor:none]",
          // The row that the keys act on shows the focus, or else the card.
          isInView ? "outline-none" : "rounded-b-card",
          data.total === 0 && "hidden",
        )}
        onScroll={(event) => {
          keepQuiet();
          setScrollTop(event.currentTarget.scrollTop);
        }}
        onKeyDown={onKeyDown}
        onContextMenu={onContextMenu}
        onClickCapture={(event) => {
          // The rest of a double click on the bin can hit the next row, which has taken the place of the one
          // that was deleted.
          if (event.detail <= 1) {
            hasDeleted.current = false;
          } else if (hasDeleted.current) {
            event.stopPropagation();
          }
        }}
        onDoubleClickCapture={(event) => {
          // On the bin and the star, it is two clicks for them, and none for the row.
          const isForRow = !(event.target as Element).closest("[data-delete], [data-star]");
          if (hasDeleted.current || !isForRow) {
            event.stopPropagation();
          }
        }}
      >
        {/* Rows on their way must not make this taller, which would show a scroll bar. */}
        <div className="min-h-full overflow-clip" style={{ height: contentHeight(geometry) }}>
          {pillPlace && (
            <div
              aria-hidden
              data-pill=""
              className="absolute inset-x-0"
              style={{
                transform: `translateY(${rowOffset(geometry, scrollTop, pillPlace.index)}px)`,
              }}
            >
              <div ref={pill} className="mx-2 h-[74px] rounded-notice bg-selected" />
            </div>
          )}
          {rows}
        </div>
      </div>
      {menu && (
        <Menu
          label={t("list.actions")}
          items={menu.items}
          place={menu.place}
          onClose={() => setMenu(null)}
        />
      )}
    </div>
  );
}

/** Where the row that has this element in it is in the list. */
function rowIndexOf(element: Element): number | undefined {
  const place = element.closest("[role=option]")?.getAttribute("aria-posinset");
  return place ? Number(place) - 1 : undefined;
}

/** The account that all chosen rows belong to, if there is one and all of them are here. */
function commonAccount(data: ListRows, chosen: ReadonlySet<number>): number | undefined {
  if (chosen.size > MAX_COMPARED) {
    return undefined;
  }
  let account: number | undefined;
  for (const key of chosen) {
    const index = data.indexOf(key);
    const row = index === undefined ? undefined : data.row(index);
    if (!row || (account !== undefined && account !== row.accountId)) {
      return undefined;
    }
    account = row.accountId;
  }
  return account;
}
