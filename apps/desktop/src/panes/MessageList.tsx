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
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { PAGE_SIZE, rowKey, type ListRows } from "@/message-rows";
import * as choice from "@/selection";
import {
  contentHeight,
  pagesOf,
  rowOffset,
  scrollIntoView,
  scrollRatio,
  scrollTopFor,
  visibleWindow,
  type Geometry,
} from "@/virtual";

import { ListRow, Placeholder, ROW_HEIGHT, type AccountLabel } from "./ListRow";
import { LEAVE_MS, QUIET_MS, rowId, useListMotion } from "./list-motion";

const JUMP_DELAY_MS = 60;

/** Looking for the account of more chosen messages than this takes too long. */
const MAX_COMPARED = 5000;

export type ListHandle = {
  /** Moves the active message, as J and K do. */
  step: (offset: 1 | -1) => void;
  /** Moves the focus to the list, and to its first message if none is active. */
  enter: () => void;
  /**
   * After the rows with these `rowKey`s were removed: goes on to the next one, unless the user has
   * chosen another one meanwhile. `slide` says whether they really leave this list. Then they slide
   * away until the list is read again. Otherwise they stay as they are. Returns the `rowKey` of the
   * next one, unless there is none or the user is somewhere else.
   */
  leave: (slide: boolean, keys: readonly number[]) => number | undefined;
  /** What is chosen now, also if that has not been rendered yet, as right after `leave`. */
  chosen: () => {
    keys: ReadonlySet<number>;
    /** The active row, if it is here. */
    row: MessageRow | undefined;
    accountId: number | undefined;
  };
};

/** Where a row is, and its `rowKey`. */
export type RowPlace = { index: number; key: number };

export type ListState = {
  /** The message for the reading pane. */
  active: MessageRow | undefined;
  /** Where that is in the list. It changes together with `active`, or when the row moves. */
  index: number | undefined;
  /** The messages or conversations that are chosen, by `rowKey`. */
  chosen: ReadonlySet<number>;
  /** The account of all of them. `undefined` if there are several, or if that is not known. */
  accountId: number | undefined;
};

/** Changes rows by their `rowKey`. */
export type MarkRows = (keys: readonly number[], mark: Mark, value: boolean) => void;

export function MessageList({
  data,
  conversations,
  onShowPages,
  readIds,
  empty,
  accountLabels,
  goal,
  handle,
  onChange,
  onMark,
  onEdit,
}: {
  data: ListRows;
  /** Whether each row stands for a conversation. The choice then consists of thread IDs. */
  conversations: boolean;
  /** Asks for `data` to have the rows of these pages. It starts with page 0. */
  onShowPages: (pages: readonly number[]) => void;
  /** The IDs of the messages or threads at some positions, whose rows may not be in `data`. */
  readIds: (offset: number, limit: number) => Promise<readonly number[]>;
  /** What to show instead of a list without rows. */
  empty: ReactNode;
  /** Shows the account of each message. */
  accountLabels?: ReadonlyMap<number, AccountLabel>;
  /** A row to choose as soon as it can be shown. Every new object counts once. */
  goal?: RowPlace | null;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  /** Continues a draft. Its row does that with a double click or Enter. */
  onEdit: (messageId: number) => void;
}) {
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
  /** Rows that are about to leave. Until the list is read again they are still in `data`. */
  const leaving = useRef<{ keys: ReadonlySet<number>; until: number }[]>([]);
  // Kept apart from the pages, which may be forgotten while the message is still shown.
  const [shownRow, setShownRow] = useState<{ row: MessageRow; index: number } | undefined>(undefined);
  const quietUntil = useRef(0);
  const keepQuiet = useCallback(() => {
    quietUntil.current = performance.now() + QUIET_MS;
  }, []);

  const total = data.total ?? 0;
  const geometry: Geometry = useMemo(
    () => ({ total, rowHeight: ROW_HEIGHT, viewport }),
    [total, viewport],
  );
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
        return known?.row === row && known.index === index ? known : { row, index };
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
      onChange({ active: shownRow?.row, index: shownRow?.index, chosen: selection.ids, accountId });
    }
  }, [isBehind, shownRow, selection.ids, accountId, onChange]);

  // Where the active row is now. `relocate` follows only after this has been shown.
  const activeIndex =
    selection.active === null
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
      request.current++;
      show(goal.index);
      setSelection(choice.only(goal.key, goal.index));
      scroller.current?.focus();
    }
  }, [goal, total, show, setSelection]);

  /**
   * Makes the message at `index` active, alone or with the range from the anchor. When the rows
   * are here this happens at once, so that keys pressed quickly each start from the last one.
   */
  const moveTo = useCallback(
    (index: number, extend: boolean) => {
      if (total === 0) {
        return;
      }
      const selection = latest.current;
      const target = Math.min(Math.max(index, 0), total - 1);
      const ticket = ++request.current;
      show(target);
      const span = extend ? choice.rangeFrom(selection, target) : undefined;
      const finish = (id: number, ids: readonly number[]) => {
        if (ticket === request.current) {
          setSelection(
            span ? choice.range(selection, ids, { id, index: target }) : choice.only(id, target),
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
    [conversations, data, loadedIds, readIds, setSelection, show, total],
  );

  const step = useCallback(
    (offset: number, extend = false) => {
      const from = latest.current.active?.index;
      moveTo(from === undefined ? (offset > 0 ? 0 : total - 1) : from + offset, extend);
    },
    [moveTo, total],
  );
  const enter = useCallback(() => {
    scroller.current?.focus();
    if (!latest.current.active) {
      moveTo(0, false);
    }
  }, [moveTo]);
  const leave = useCallback(
    (slide: boolean, keys: readonly number[]) => {
      const selection = latest.current;
      const removed = new Set(keys);
      const now = performance.now();
      leaving.current = leaving.current.filter(({ until }) => until > now);
      if (slide) {
        slideAway(removed);
        leaving.current.push({ keys: removed, until: now + LEAVE_MS });
      }
      const active = selection.active;
      if (active ? !removed.has(active.id) : !keys.some((key) => selection.ids.has(key))) {
        // The user has gone on already.
        if (keys.some((key) => selection.ids.has(key))) {
          setSelection({
            ...selection,
            ids: new Set([...selection.ids].filter((key) => !removed.has(key))),
          });
        }
        return undefined;
      }
      request.current++;
      const isLeft = (key: number) =>
        data.indexOf(key) !== undefined &&
        !removed.has(key) &&
        !selection.ids.has(key) &&
        !leaving.current.some((others) => others.keys.has(key));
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
    [conversations, data, setSelection, slideAway, total],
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
  useImperativeHandle(
    handle,
    () => ({ step, enter, leave, chosen }),
    [step, enter, leave, chosen],
  );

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
      Home: () => moveTo(0, event.shiftKey),
      End: () => moveTo(total - 1, event.shiftKey),
      Escape: () => {
        if (selection.active) {
          setSelection(choice.only(selection.active.id, selection.active.index));
        }
      },
    };
    let action = event.altKey || command ? undefined : moves[event.key];
    const active = selection.active && data.row(selection.active.index);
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
    request.current++;
    if (event.shiftKey) {
      moveTo(index, true);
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
          isActive={selection.active?.id === id}
          account={accountLabels?.get(row.accountId)}
          onClick={(event) => onRowClick(event, id, index)}
          onDoubleClick={row.draft ? () => onEdit(row.id) : undefined}
          onMark={onMark}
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
    </div>
  );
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
