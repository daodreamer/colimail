// A row of a message list. It has two layers (rule U-3): the outer one is where the row belongs, and the
// body in it is what `list-motion.ts` moves.
import { Paperclip, Reply, Trash2 } from "lucide-react";
import { memo, type MouseEvent } from "react";

import { tagClass, type AccountTag } from "@/account-tags";
import type { MessageRow } from "@/bindings/MessageRow";
import { DraftMark } from "@/components/draft-mark";
import { StarIcon } from "@/components/star-icon";
import { shortDate } from "@/format";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { rowPeople } from "@/message-people";

import { rowId } from "./list-motion";
import type { MarkRows } from "./MessageList";

/** Must match the height that the classes in this file give. */
export const ROW_HEIGHT = 76;

/** What the list shows for the account of a message. */
export type AccountLabel = AccountTag & { email: string };

type BodyProps = {
  row: MessageRow;
  /** Its `rowKey`. */
  rowKey: number;
  isSelected: boolean;
  /** Whether it is the only one that is selected. Then the pill of the list is behind it. */
  hasPill: boolean;
  /** Whether it is the one that keys act on. */
  isActive: boolean;
  /** Whether a menu is open that is only about this row. */
  hasMenu: boolean;
  /** Deleting is final here. */
  isTrash: boolean;
  account: AccountLabel | undefined;
  /** What its folder is called, and the same with the levels above it. Only in the results of a search. */
  folderName: string | undefined;
  folderLabel: string | undefined;
  onMark: MarkRows;
  /** Deletes the row with this `rowKey`, whatever is chosen. */
  onDelete: (key: number) => void;
};

export function ListRow({
  index,
  total,
  top,
  onClick,
  onDoubleClick,
  ...body
}: BodyProps & {
  index: number;
  total: number;
  top: number;
  onClick: (event: MouseEvent) => void;
  onDoubleClick: (() => void) | undefined;
}) {
  return (
    <div
      id={rowId(body.rowKey)}
      data-message={body.row.id}
      role="option"
      aria-selected={body.isSelected}
      aria-posinset={index + 1}
      aria-setsize={total}
      className="group absolute inset-x-0 h-[76px] cursor-default select-none"
      style={{ transform: `translateY(${top}px)` }}
      onClick={onClick}
      onDoubleClick={onDoubleClick}
    >
      <Body {...body} />
    </div>
  );
}

/** Scrolling moves the rows of a large folder with every frame, but this part stays the same. */
const Body = memo(function Body({
  row,
  rowKey,
  isSelected,
  hasPill,
  isActive,
  hasMenu,
  isTrash,
  account,
  folderName,
  folderLabel,
  onMark,
  onDelete,
}: BodyProps) {
  const { t, locale } = useI18n();
  return (
    <div
      data-row-body=""
      className={cn(
        "relative mx-2 h-[74px] rounded-notice pt-[9px] pr-3 pl-[22px]",
        isSelected ? !hasPill && "bg-selected" : "group-hover:bg-accent",
        isActive && [
          // Among several, the one that the keys go on from.
          !hasPill && "outline-1 outline-primary",
          "-outline-offset-2 group-focus-visible/list:outline-2 group-focus-visible/list:outline-ring",
        ],
        hasMenu && "outline-2 -outline-offset-2 outline-ring",
      )}
    >
      {!row.seen && (
        <span
          aria-hidden
          data-unread=""
          className="absolute top-[13px] left-2 h-8 w-1.5 rounded-[6px_2px_6px_2px] bg-linear-to-b from-unread-from to-unread-to"
        />
      )}
      <div className="flex h-5 items-center gap-1.5">
        {!row.seen && <span className="sr-only">{t("list.unread")}</span>}
        <span className={cn("min-w-0 truncate", !row.seen && "font-semibold")}>
          {row.draft && <DraftMark />}
          {rowPeople(t, locale, row)}
        </span>
        {row.threadSize > 1 && (
          <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
            <span aria-hidden>{row.threadSize}</span>
            <span className="sr-only">{t("list.messages", { count: row.threadSize })}</span>
          </span>
        )}
        <span className="flex-1" />
        {row.answered && (
          <>
            <Reply aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
            <span className="sr-only">{t("list.answered")}</span>
          </>
        )}
        {row.hasAttachments && (
          <Paperclip
            aria-label={t("list.attachment")}
            className="size-3.5 shrink-0 text-muted-foreground"
          />
        )}
        {row.flagged && <span className="sr-only">{t("list.flagged")}</span>}
        {/* These two are only for the mouse, because an option cannot contain a button. There are also keys.
            They always have their place, so that nothing moves, and there is a gap between them. */}
        <span
          aria-hidden
          data-delete=""
          title={t(isTrash ? "remove.deleteForGood" : "remove.delete")}
          className="mr-1.5 -ml-1 flex shrink-0 px-1 py-0.5 text-muted-foreground opacity-0 group-hover:opacity-100 hover:text-destructive"
          onClick={(event) => {
            // A finger cannot see it before it is there.
            if ((event.nativeEvent as PointerEvent).pointerType !== "touch") {
              event.stopPropagation();
              onDelete(rowKey);
            }
          }}
        >
          <Trash2 className="size-3.5" />
        </span>
        <span
          aria-hidden
          data-star=""
          title={t(row.flagged ? "mark.unstar" : "mark.star")}
          className={cn(
            "-mx-1 flex shrink-0 px-1 py-0.5 hover:text-star",
            !row.flagged && "text-muted-foreground opacity-0 group-hover:opacity-100",
          )}
          onClick={(event) => {
            // The message is not opened.
            event.stopPropagation();
            onMark([rowKey], "flagged", !row.flagged);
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
      <div className={cn("h-5 truncate", !row.seen && "font-semibold")}>
        {row.subject?.trim() || t("list.noSubject")}
      </div>
      <div className="flex h-[18px] gap-2 text-xs leading-[18px] text-muted-foreground">
        {/* This gives way first. With both others, each of the three has about a third. The others are
            `relative`, so that what is only read aloud is cut off as well and does not widen the list. */}
        <span className="min-w-0 flex-1 truncate">{row.preview}</span>
        {folderName !== undefined && (
          <span
            data-folder=""
            title={folderLabel}
            className={cn("relative shrink-0 truncate text-foreground", account ? "max-w-1/3" : "max-w-1/2")}
          >
            <span aria-hidden>{folderName}</span>
            <span className="sr-only">{folderLabel}</span>
          </span>
        )}
        {account && (
          <span
            title={account.email}
            className={cn(
              "relative shrink-0 truncate",
              folderName === undefined ? "max-w-1/2" : "max-w-1/3",
              tagClass(account),
            )}
          >
            <span aria-hidden>{account.name}</span>
            <span className="sr-only">{account.email}</span>
          </span>
        )}
      </div>
    </div>
  );
});

/** A row whose page is still being read. */
export function Placeholder({ top }: { top: number }) {
  return (
    <div
      aria-hidden
      className="absolute inset-x-0 h-[76px] space-y-2.5 pt-3.5 pr-5 pl-[30px]"
      style={{ transform: `translateY(${top}px)` }}
    >
      <div className="h-3 w-1/3 rounded-full bg-muted" />
      <div className="h-3 w-2/3 rounded-full bg-muted" />
    </div>
  );
}
