// A list of messages or conversations in the middle pane. Only the visible rows exist (virtual.ts), and only their
// pages are read (message-rows.ts), so a list of any size scrolls in constant memory.
import { Paperclip } from "lucide-react";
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
  type Ref,
} from "react";

import type { Mark } from "@/bindings/Mark";
import type { MessageRow } from "@/bindings/MessageRow";
import { DraftMark } from "@/components/draft-mark";
import { StarIcon } from "@/components/star-icon";
import { personName, shortDate } from "@/format";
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

/** Must match the height that the classes of `Row` give. */
export const ROW_HEIGHT = 68;

const JUMP_DELAY_MS = 60;

/** Looking for the account of more chosen messages than this takes too long. */
const MAX_COMPARED = 5000;

export type ListHandle = {
  /** Moves the active message, as J and K do. */
  step: (offset: 1 | -1) => void;
  /** Moves the focus to the list, and to its first message if none is active. */
  enter: () => void;
  /** Goes on to the next message that is not chosen, because those that are will leave the list. */
  leave: () => void;
};

/** Where a row is, and its `rowKey`. */
export type RowPlace = { index: number; key: number };

export type ListState = {
  /** The message for the reading pane. */
  active: MessageRow | undefined;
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
  emptyText,
  accountNames,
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
  emptyText: string;
  /** Shows the account of each message. */
  accountNames?: ReadonlyMap<number, string>;
  /** A row to choose as soon as it can be shown. Every new object counts once. */
  goal?: RowPlace | null;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  /** Continues a draft. Its row does that with a double click or Enter. */
  onEdit: (messageId: number) => void;
}) {
  const { t, locale } = useI18n();
  const scroller = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(600);
  const [selection, setSelection] = useState<choice.Selection>(choice.empty);
  // Kept apart from the pages, which may be forgotten while the message is still shown.
  const [activeRow, setActiveRow] = useState<MessageRow | undefined>(undefined);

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
    const measure = () => setViewport(element.clientHeight || 600);
    measure();
    if (typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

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

  const scrollTo = useCallback((top: number) => {
    const element = scroller.current;
    if (element) {
      element.scrollTop = top;
      setScrollTop(element.scrollTop);
    }
  }, []);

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
  }, [data]);
  const activeId = selection.active?.id;
  useEffect(() => {
    if (activeId === undefined) {
      setActiveRow(undefined);
      return;
    }
    const index = data.indexOf(activeId);
    const fresh = index === undefined ? undefined : data.row(index);
    if (fresh) {
      setActiveRow(fresh);
    } else {
      // Its page is on its way, or out of view: keep what is known about it.
      setActiveRow((known) =>
        known && rowKey(known, conversations) === activeId ? known : undefined,
      );
    }
  }, [data, activeId, conversations]);

  const accountId = useMemo(() => commonAccount(data, selection.ids), [data, selection.ids]);
  useEffect(() => {
    onChange({ active: activeRow, chosen: selection.ids, accountId });
  }, [activeRow, selection.ids, accountId, onChange]);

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
  }, [goal, total, show]);

  /**
   * Makes the message at `index` active, alone or with the range from the anchor. When the rows
   * are here this happens at once, so that keys pressed quickly each start from the last one.
   */
  const moveTo = useCallback(
    (index: number, extend: boolean) => {
      if (total === 0) {
        return;
      }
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
    [conversations, data, loadedIds, readIds, selection, show, total],
  );

  const step = useCallback(
    (offset: number, extend = false) => {
      const from = selection.active?.index;
      moveTo(from === undefined ? (offset > 0 ? 0 : total - 1) : from + offset, extend);
    },
    [moveTo, selection.active, total],
  );
  const enter = useCallback(() => {
    scroller.current?.focus();
    if (!selection.active) {
      moveTo(0, false);
    }
  }, [moveTo, selection.active]);
  const leave = useCallback(() => {
    request.current++;
    const from = selection.active?.index ?? 0;
    const isLeft = (index: number) => {
      const row = data.row(index);
      return row !== undefined && !selection.ids.has(rowKey(row, conversations));
    };
    // The next older one, or else the next newer one. Only among the rows that are here: whoever
    // removes hundreds of messages at once does not go on reading right after them.
    let next: number | undefined;
    for (let index = from; next === undefined && data.row(index) !== undefined; index++) {
      next = isLeft(index) ? index : undefined;
    }
    for (let index = from - 1; next === undefined && data.row(index) !== undefined; index--) {
      next = isLeft(index) ? index : undefined;
    }
    const row = next === undefined ? undefined : data.row(next);
    setSelection(
      row && next !== undefined ? choice.only(rowKey(row, conversations), next) : choice.empty,
    );
  }, [conversations, data, selection]);
  useImperativeHandle(handle, () => ({ step, enter, leave }), [step, enter, leave]);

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
        <Row
          key={`r${id}`}
          id={`message-${id}`}
          row={row}
          index={index}
          total={total}
          top={top}
          selected={selection.ids.has(id)}
          active={selection.active?.id === id}
          locale={locale}
          account={accountNames?.get(row.accountId)}
          onClick={(event) => onRowClick(event, id, index)}
          onDoubleClick={row.draft ? () => onEdit(row.id) : undefined}
          onStar={() => onMark([id], "flagged", !row.flagged)}
        />
      ) : (
        <Placeholder key={`p${index}`} top={top} />
      ),
    );
  }

  const activeShown =
    selection.active !== null &&
    selection.active.index >= visible.first &&
    selection.active.index < visible.last;
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {data.isError && (
        <p role="alert" className="p-4 text-destructive">
          {t("list.loadFailed")}
        </p>
      )}
      {data.total === 0 && <p className="p-4 text-muted-foreground">{emptyText}</p>}
      <div
        ref={scroller}
        role="listbox"
        aria-label={t("list.label")}
        aria-multiselectable
        aria-activedescendant={activeShown ? `message-${selection.active?.id}` : undefined}
        tabIndex={0}
        data-pane-focus=""
        className={cn(
          "group/list relative min-h-0 flex-1 overflow-y-auto -outline-offset-2 [overflow-anchor:none]",
          // The row that the keys act on shows the focus then.
          activeShown && "outline-none",
          data.total === 0 && "hidden",
        )}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}
        onKeyDown={onKeyDown}
      >
        <div style={{ height: contentHeight(geometry) }}>{rows}</div>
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

function Row({
  id,
  row,
  index,
  total,
  top,
  selected,
  active,
  locale,
  account,
  onClick,
  onDoubleClick,
  onStar,
}: {
  id: string;
  row: MessageRow;
  index: number;
  total: number;
  top: number;
  selected: boolean;
  active: boolean;
  locale: string;
  account: string | undefined;
  onClick: (event: MouseEvent) => void;
  onDoubleClick: (() => void) | undefined;
  onStar: () => void;
}) {
  const { t } = useI18n();
  const sender = row.from[0];
  return (
    <div
      id={id}
      data-message={row.id}
      role="option"
      aria-selected={selected}
      aria-posinset={index + 1}
      aria-setsize={total}
      className={cn(
        "group absolute inset-x-0 h-[68px] cursor-default overflow-hidden border-b px-3 py-1.5 select-none",
        selected ? "bg-selected" : "hover:bg-accent",
        active && [
          "shadow-[inset_3px_0_0_var(--primary)] -outline-offset-2 outline-ring",
          "group-focus-visible/list:outline-2",
        ],
      )}
      style={{ transform: `translateY(${top}px)` }}
      onClick={onClick}
      onDoubleClick={onDoubleClick}
    >
      <div className="flex h-5 items-baseline gap-2">
        <span
          aria-hidden
          className={cn(
            "size-2 shrink-0 self-center rounded-full",
            !row.seen && "bg-linear-to-b from-unread-from to-unread-to",
          )}
        />
        {!row.seen && <span className="sr-only">{t("list.unread")}</span>}
        <span className={cn("min-w-0 flex-1 truncate", !row.seen && "font-semibold")}>
          {row.draft && <DraftMark />}
          {sender ? personName(sender) : t("list.unknownSender")}
          {row.threadSize > 1 && (
            <span className="ml-1.5 text-xs font-normal text-muted-foreground tabular-nums">
              <span aria-hidden>({row.threadSize})</span>
              <span className="sr-only">{t("list.messages", { count: row.threadSize })}</span>
            </span>
          )}
        </span>
        {row.hasAttachments && (
          <Paperclip aria-label={t("list.attachment")} className="size-3.5 shrink-0 text-muted-foreground" />
        )}
        {row.flagged && <span className="sr-only">{t("list.flagged")}</span>}
        {/* Only for the mouse, because an option cannot contain a button. There is also a key. */}
        <span
          aria-hidden
          data-star=""
          title={t(row.flagged ? "mark.unstar" : "mark.star")}
          className={cn(
            "-mx-1 flex shrink-0 self-center px-1 py-0.5 hover:text-star",
            !row.flagged && "text-muted-foreground opacity-0 group-hover:opacity-100",
          )}
          onClick={(event) => {
            // The message is not opened.
            event.stopPropagation();
            onStar();
          }}
        >
          <StarIcon flagged={row.flagged} className="size-3.5" />
        </span>
        <time
          dateTime={new Date(row.receivedAt * 1000).toISOString()}
          className="shrink-0 text-xs text-muted-foreground tabular-nums"
        >
          {shortDate(row.receivedAt, locale)}
        </time>
      </div>
      <div className={cn("h-5 truncate pl-4", !row.seen && "font-semibold")}>
        {row.subject?.trim() || t("list.noSubject")}
      </div>
      <div className="flex h-4 gap-2 pl-4 text-xs text-muted-foreground">
        <span className="min-w-0 flex-1 truncate">{row.preview}</span>
        {account !== undefined && <span className="max-w-1/2 shrink-0 truncate">{account}</span>}
      </div>
    </div>
  );
}

/** A row whose page is still being read. */
function Placeholder({ top }: { top: number }) {
  return (
    <div
      aria-hidden
      className="absolute inset-x-0 h-[68px] space-y-2 border-b px-3 py-2.5"
      style={{ transform: `translateY(${top}px)` }}
    >
      <div className="ml-4 h-3 w-1/3 rounded-full bg-muted" />
      <div className="ml-4 h-3 w-2/3 rounded-full bg-muted" />
    </div>
  );
}
