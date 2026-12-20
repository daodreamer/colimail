// The middle pane: the messages of the chosen folder. A plain list until P2-3 makes it virtual.
import type { UseInfiniteQueryResult, InfiniteData } from "@tanstack/react-query";
import { Paperclip, Star } from "lucide-react";
import { useEffect, useRef, type KeyboardEvent } from "react";

import type { MessagePage } from "@/bindings/MessagePage";
import type { MessageRow } from "@/bindings/MessageRow";
import { Button } from "@/components/ui/button";
import { personName, shortDate } from "@/format";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

export function MessageList({
  folderChosen,
  messages,
  rows,
  selectedId,
  onSelect,
  onStep,
}: {
  folderChosen: boolean;
  messages: UseInfiniteQueryResult<InfiniteData<MessagePage>>;
  rows: readonly MessageRow[];
  selectedId: number | null;
  onSelect: (row: MessageRow) => void;
  onStep: (step: 1 | -1) => void;
}) {
  const { t } = useI18n();
  const list = useRef<HTMLUListElement>(null);

  // Keep the selected message in view when the keyboard moves the selection.
  useEffect(() => {
    if (selectedId === null) {
      return;
    }
    const item = list.current?.querySelector<HTMLElement>(`[data-message="${selectedId}"]`);
    item?.scrollIntoView?.({ block: "nearest" });
  }, [selectedId]);

  const onKeyDown = (event: KeyboardEvent<HTMLUListElement>) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key] as 1 | -1 | undefined;
    if (step && !event.altKey && !event.ctrlKey && !event.metaKey) {
      event.preventDefault();
      onStep(step);
    }
  };

  let notice: string | null = null;
  if (!folderChosen) {
    notice = t("list.noFolder");
  } else if (messages.isError) {
    notice = t("list.loadFailed");
  } else if (messages.isSuccess && rows.length === 0) {
    notice = t("list.empty");
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {notice && (
        <p
          role={messages.isError ? "alert" : undefined}
          className={cn("p-4 text-muted-foreground", messages.isError && "text-destructive")}
        >
          {notice}
        </p>
      )}
      {rows.length > 0 && (
        <ul
          ref={list}
          role="listbox"
          aria-label={t("list.label")}
          aria-activedescendant={selectedId === null ? undefined : `message-${selectedId}`}
          tabIndex={0}
          data-pane-focus=""
          className="min-h-0 flex-1 overflow-y-auto outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
          onKeyDown={onKeyDown}
        >
          {rows.map((row) => (
            <Row
              key={row.id}
              row={row}
              selected={row.id === selectedId}
              onSelect={() => onSelect(row)}
            />
          ))}
          {messages.hasNextPage && (
            <li className="p-2 text-center" role="presentation">
              <Button
                variant="ghost"
                size="sm"
                tabIndex={-1}
                disabled={messages.isFetchingNextPage}
                onClick={() => void messages.fetchNextPage()}
              >
                {t("list.loadMore")}
              </Button>
            </li>
          )}
        </ul>
      )}
    </div>
  );
}

function Row({
  row,
  selected,
  onSelect,
}: {
  row: MessageRow;
  selected: boolean;
  onSelect: () => void;
}) {
  const { t, locale } = useI18n();
  const sender = row.from[0];
  return (
    <li
      id={`message-${row.id}`}
      data-message={row.id}
      role="option"
      aria-selected={selected}
      className={cn(
        "cursor-default border-b px-3 py-2 select-none",
        selected ? "bg-selected" : "hover:bg-accent",
      )}
      onClick={onSelect}
    >
      <div className="flex items-baseline gap-2">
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
      <div className={cn("truncate pl-4", !row.seen && "font-medium")}>
        {row.subject?.trim() || t("list.noSubject")}
      </div>
      {row.preview && (
        <div className="truncate pl-4 text-xs text-muted-foreground">{row.preview}</div>
      )}
    </li>
  );
}
