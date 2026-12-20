// The middle pane: the messages of a folder. Only the visible rows exist (virtual.ts), and only
// their pages are read (folder-messages.ts), so a folder of any size scrolls in constant memory.
import { Paperclip, Star } from "lucide-react";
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

import { queryMessageIds } from "@/api";
import type { MessageRow } from "@/bindings/MessageRow";
import { PAGE_SIZE, useFolderMessages } from "@/folder-messages";
import { personName, shortDate } from "@/format";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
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

export type ListHandle = {
  /** Moves the active message, as J and K do. */
  step: (offset: 1 | -1) => void;
};

export type ListState = {
  /** The message for the reading pane. */
  active: MessageRow | undefined;
  /** How many messages are chosen. */
  count: number;
};

export function MessageList({
  folderId,
  handle,
  onChange,
}: {
  folderId: number;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
}) {
  const { t, locale } = useI18n();
  const scroller = useRef<HTMLDivElement>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(600);
  const [selection, setSelection] = useState<choice.Selection>(choice.empty);
  // Kept apart from the pages, which may be forgotten while the message is still shown.
  const [activeRow, setActiveRow] = useState<MessageRow | undefined>(undefined);

  // Rows of the pages around the visible ones are read as well.
  const [wanted, setWanted] = useState<number[]>([0]);
  const data = useFolderMessages(folderId, wanted);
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
  const wantedNow = useRef(wanted);
  wantedNow.current = wanted;
  useEffect(() => {
    const next = pageKey.split(",").map(Number);
    const near = next.some((page) => wantedNow.current.some((old) => Math.abs(old - page) <= 1));
    if (near) {
      setWanted(next);
      return;
    }
    const timer = setTimeout(() => setWanted(next), JUMP_DELAY_MS);
    return () => clearTimeout(timer);
  }, [pageKey]);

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
          id: row.id,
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
      setActiveRow((known) => (known?.id === activeId ? known : undefined));
    }
  }, [data, activeId]);

  useEffect(() => {
    onChange({ active: activeRow, count: selection.ids.size });
  }, [activeRow, selection.ids.size, onChange]);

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
        ids.push(row.id);
      }
      return ids;
    },
    [data],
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
      const id = data.row(target)?.id;
      const ids = span ? loadedIds(span.from, span.to) : [];
      if (id !== undefined && ids !== undefined) {
        finish(id, ids);
        return;
      }
      void (async () => {
        const found = id ?? (await queryMessageIds(folderId, target, 1))[0];
        if (found === undefined) {
          return;
        }
        const all =
          ids ?? (span ? await queryMessageIds(folderId, span.from, span.to - span.from + 1) : []);
        finish(found, all);
      })();
    },
    [data, folderId, loadedIds, selection, show, total],
  );

  const step = useCallback(
    (offset: number, extend = false) => {
      const from = selection.active?.index;
      moveTo(from === undefined ? (offset > 0 ? 0 : total - 1) : from + offset, extend);
    },
    [moveTo, selection.active, total],
  );
  useImperativeHandle(handle, () => ({ step }), [step]);

  const chooseAll = async () => {
    const ticket = ++request.current;
    const ids = await queryMessageIds(folderId, 0, total);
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
    if (command && !event.altKey && event.key.toLowerCase() === "a") {
      action = () => void chooseAll();
    }
    if (action) {
      event.preventDefault();
      action();
    }
  };

  const onRowClick = (event: MouseEvent, row: MessageRow, index: number) => {
    request.current++;
    if (event.shiftKey) {
      moveTo(index, true);
      return;
    }
    if (event.ctrlKey || event.metaKey) {
      setSelection((current) => choice.toggle(current, row.id, index));
      return;
    }
    setSelection(choice.only(row.id, index));
  };

  const rows = [];
  for (let index = visible.first; index < visible.last; index++) {
    const row = data.row(index);
    const top = rowOffset(geometry, scrollTop, index);
    rows.push(
      row ? (
        <Row
          key={`r${row.id}`}
          row={row}
          index={index}
          total={total}
          top={top}
          selected={selection.ids.has(row.id)}
          active={selection.active?.id === row.id}
          locale={locale}
          onClick={(event) => onRowClick(event, row, index)}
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
      {data.total === 0 && <p className="p-4 text-muted-foreground">{t("list.empty")}</p>}
      <div
        ref={scroller}
        role="listbox"
        aria-label={t("list.label")}
        aria-multiselectable
        aria-activedescendant={activeShown ? `message-${selection.active?.id}` : undefined}
        tabIndex={0}
        data-pane-focus=""
        className={cn(
          "relative min-h-0 flex-1 overflow-y-auto outline-none [overflow-anchor:none]",
          "focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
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

function Row({
  row,
  index,
  total,
  top,
  selected,
  active,
  locale,
  onClick,
}: {
  row: MessageRow;
  index: number;
  total: number;
  top: number;
  selected: boolean;
  active: boolean;
  locale: string;
  onClick: (event: MouseEvent) => void;
}) {
  const { t } = useI18n();
  const sender = row.from[0];
  return (
    <div
      id={`message-${row.id}`}
      data-message={row.id}
      role="option"
      aria-selected={selected}
      aria-posinset={index + 1}
      aria-setsize={total}
      className={cn(
        "absolute inset-x-0 h-[68px] cursor-default overflow-hidden border-b px-3 py-1.5 select-none",
        selected ? "bg-selected" : "hover:bg-accent",
        active && "shadow-[inset_3px_0_0_var(--primary)]",
      )}
      style={{ transform: `translateY(${top}px)` }}
      onClick={onClick}
    >
      <div className="flex h-5 items-baseline gap-2">
        <span
          aria-hidden
          className={cn("size-2 shrink-0 self-center rounded-full", !row.seen && "bg-primary")}
        />
        {!row.seen && <span className="sr-only">{t("list.unread")}</span>}
        <span className={cn("min-w-0 flex-1 truncate", !row.seen && "font-semibold")}>
          {sender ? personName(sender) : t("list.unknownSender")}
        </span>
        {row.hasAttachments && (
          <Paperclip aria-label={t("list.attachment")} className="size-3.5 shrink-0" />
        )}
        {row.flagged && (
          <Star
            aria-label={t("list.flagged")}
            className="size-3.5 shrink-0 fill-amber-400 text-amber-500"
          />
        )}
        <time
          dateTime={new Date(row.receivedAt * 1000).toISOString()}
          className="shrink-0 text-xs text-muted-foreground tabular-nums"
        >
          {shortDate(row.receivedAt, locale)}
        </time>
      </div>
      <div className={cn("h-5 truncate pl-4", !row.seen && "font-medium")}>
        {row.subject?.trim() || t("list.noSubject")}
      </div>
      <div className="h-4 truncate pl-4 text-xs text-muted-foreground">{row.preview}</div>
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
      <div className="ml-4 h-3 w-1/3 rounded bg-muted" />
      <div className="ml-4 h-3 w-2/3 rounded bg-muted" />
    </div>
  );
}
