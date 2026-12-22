// The right pane: the chosen message, with its formatting or as plain text, and what else is in
// its conversation.
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { Download, Mail, MailOpen, Paperclip, Star } from "lucide-react";
import { useEffect, useImperativeHandle, useRef, useState, type ReactNode, type Ref } from "react";

import {
  actionOpenAttachment,
  actionSaveAttachment,
  messageAddress,
  queryConversation,
  queryMessage,
} from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import type { AttachmentView } from "@/bindings/AttachmentView";
import type { Mark } from "@/bindings/Mark";
import type { MessageRow } from "@/bindings/MessageRow";
import { Button } from "@/components/ui/button";
import { fullDate, personFull, personName, shortDate } from "@/format";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";

/** A message counts as read after its content was shown for this long, not when skipped over. */
export const READ_DELAY_MS = 1000;

/** What can be done with the message that is shown. */
type MessageHandle = {
  /** Marks it as read or starred, or as not if it is. */
  toggle: (mark: Mark) => void;
};

export type ReaderHandle = MessageHandle & {
  /** Shows the next message of the conversation, which is an older one, or the one before. */
  step: (offset: 1 | -1) => void;
};

/** Changes messages by their IDs. */
export type MarkMessages = (ids: readonly number[], mark: Mark, value: boolean) => void;

export function ReadingPane({
  row,
  count,
  rowsAreConversations,
  conversations,
  handle,
  onMark,
  onMarkChosen,
}: {
  row: MessageRow | undefined;
  count: number;
  /** Whether the chosen rows of the list stand for conversations. */
  rowsAreConversations: boolean;
  /** Whether to show the conversation of a message. */
  conversations: boolean;
  handle?: Ref<ReaderHandle>;
  onMark: MarkMessages;
  /** Changes all chosen rows of the list. */
  onMarkChosen: (mark: Mark, value: boolean) => void;
}) {
  const { t, locale } = useI18n();
  if (count > 1) {
    return (
      <div className="m-auto space-y-3 p-4 text-center">
        <p className="text-muted-foreground" data-pane-focus="" tabIndex={-1}>
          {t(rowsAreConversations ? "reader.manyConversations" : "reader.manySelected", {
            count: count.toLocaleString(locale),
          })}
        </p>
        <div className="flex flex-wrap justify-center gap-2">
          {(
            [
              ["mark.read", "seen", true],
              ["mark.unread", "seen", false],
              ["mark.star", "flagged", true],
              ["mark.unstar", "flagged", false],
            ] as const
          ).map(([label, mark, value]) => (
            <Button
              key={label}
              variant="outline"
              size="sm"
              onClick={() => onMarkChosen(mark, value)}
            >
              {t(label)}
            </Button>
          ))}
        </div>
      </div>
    );
  }
  if (row === undefined) {
    return (
      <p className="m-auto p-4 text-muted-foreground" data-pane-focus="" tabIndex={-1}>
        {t("reader.none")}
      </p>
    );
  }
  if (conversations) {
    // If the row stands for the conversation, a new message in it must not replace what is read.
    return (
      <Conversation
        key={rowsAreConversations ? row.threadId : row.id}
        row={row}
        handle={handle}
        onMark={onMark}
      />
    );
  }
  // A new message starts with fresh state, including the scroll position.
  return <SingleMessage key={row.id} row={row} handle={handle} onMark={onMark} />;
}

function SingleMessage({
  row,
  handle,
  onMark,
}: {
  row: MessageRow;
  handle?: Ref<ReaderHandle>;
  onMark: MarkMessages;
}) {
  const message = useRef<MessageHandle>(null);
  useImperativeHandle(
    handle,
    () => ({ step: () => {}, toggle: (mark) => message.current?.toggle(mark) }),
    [],
  );
  return <Message row={row} handle={message} onMark={onMark} />;
}

/**
 * One message, and a list of the others in its conversation to switch to. They are not shown below
 * each other, because the frame of a message cannot tell how tall it is: it must not run scripts.
 */
function Conversation({
  row,
  handle,
  onMark,
}: {
  row: MessageRow;
  handle?: Ref<ReaderHandle>;
  onMark: MarkMessages;
}) {
  const { t, locale } = useI18n();
  const [chosenId, setChosenId] = useState(row.id);
  const messages = useQuery({
    queryKey: keys.conversation(row.id),
    queryFn: () => queryConversation(row.id),
    placeholderData: keepPreviousData,
  }).data;
  const all = messages && messages.length > 0 ? messages : [row];
  // What was read may be deleted.
  const index = Math.max(
    0,
    all.findIndex((message) => message.id === chosenId),
  );
  const shown = all[index] ?? row;
  const unread = all.filter((message) => !message.seen).map((message) => message.id);
  const open = useRef<MessageHandle>(null);
  useImperativeHandle(
    handle,
    () => ({
      step: (offset) => {
        const next = all[index + offset];
        if (next) {
          setChosenId(next.id);
        }
      },
      toggle: (mark) => open.current?.toggle(mark),
    }),
    [all, index],
  );
  const current = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    // Newer browsers return a promise, which React must not take for a cleanup function.
    void current.current?.scrollIntoView?.({ block: "nearest" });
  }, [shown.id]);
  return (
    <>
      {all.length > 1 && (
        <section
          aria-label={t("reader.conversation")}
          className="flex max-h-[35%] shrink-0 flex-col border-b bg-sidebar"
        >
          <div className="flex h-9 shrink-0 items-center justify-between gap-2 px-6 pt-1">
            <h2 className="text-xs text-muted-foreground">
              {t("reader.inConversation", { count: all.length.toLocaleString(locale) })}
            </h2>
            {unread.length > 0 && (
              <Button variant="ghost" size="sm" onClick={() => onMark(unread, "seen", true)}>
                {t("mark.allRead")}
              </Button>
            )}
          </div>
          <ol className="relative min-h-0 overflow-y-auto px-4 pb-2">
            {all.map((message) => (
              <li key={message.id}>
                <button
                  ref={message.id === shown.id ? current : undefined}
                  type="button"
                  aria-current={message.id === shown.id ? "true" : undefined}
                  className={cn(
                    "flex h-7 w-full items-center gap-2 rounded-md px-2 text-left outline-none",
                    "hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring",
                    message.id === shown.id && "bg-selected",
                    !message.seen && "font-semibold",
                  )}
                  onClick={() => setChosenId(message.id)}
                >
                  <span
                    aria-hidden
                    className={cn(
                      "size-2 shrink-0 rounded-full",
                      !message.seen && "bg-primary",
                    )}
                  />
                  {!message.seen && <span className="sr-only">{t("list.unread")}</span>}
                  <span className="w-40 shrink-0 truncate">
                    {message.from[0] ? personName(message.from[0]) : t("list.unknownSender")}
                  </span>
                  <span className="min-w-0 flex-1 truncate text-xs font-normal text-muted-foreground">
                    {message.preview ?? message.subject}
                  </span>
                  <time
                    dateTime={new Date(message.receivedAt * 1000).toISOString()}
                    className="shrink-0 text-xs font-normal text-muted-foreground tabular-nums"
                  >
                    {shortDate(message.receivedAt, locale)}
                  </time>
                </button>
              </li>
            ))}
          </ol>
        </section>
      )}
      <Message key={shown.id} row={shown} handle={open} onMark={onMark} />
    </>
  );
}

function Message({
  row,
  handle,
  onMark,
}: {
  row: MessageRow;
  handle: Ref<MessageHandle>;
  onMark: MarkMessages;
}) {
  const { t, locale } = useI18n();
  const content = useQuery({
    queryKey: keys.message(row.id),
    queryFn: () => queryMessage(row.id),
  });
  // Set by `applyEvent` when the download fails; never fetched.
  const failure = useQuery<ApiError | null>({
    queryKey: keys.downloadError(row.id),
    queryFn: () => null,
    enabled: false,
  });
  const opened = content.data;
  // Both start over with every message: showing pictures is a decision about one sender.
  const [asText, setAsText] = useState(false);
  const [withRemote, setWithRemote] = useState(false);
  const showsHtml = opened?.kind === "ready" && opened.hasHtml && !asText;
  // Once the user has said whether it is read, that does not change by itself.
  const hasDecided = useRef(false);
  const toggle = (mark: Mark) => {
    if (mark === "seen") {
      hasDecided.current = true;
    }
    onMark([row.id], mark, !row[mark]);
  };
  useImperativeHandle(handle, () => ({ toggle }));

  // Always the latest values, because the timer must not start again when they change.
  const markRead = useRef(() => {});
  markRead.current = () => {
    if (!row.seen && !hasDecided.current) {
      onMark([row.id], "seen", true);
    }
  };
  const isShown = opened?.kind === "ready";
  useEffect(() => {
    if (isShown) {
      const timer = setTimeout(() => markRead.current(), READ_DELAY_MS);
      return () => clearTimeout(timer);
    }
    return undefined;
  }, [isShown]);
  const listed = opened?.kind === "ready" ? opened.attachments.filter((a) => !a.isInline) : [];

  return (
    <article
      aria-label={row.subject ?? t("list.noSubject")}
      data-pane-focus=""
      tabIndex={-1}
      className={cn(
        "flex min-h-0 flex-1 flex-col outline-none",
        // The frame of a formatted message scrolls by itself.
        !showsHtml && "overflow-y-auto",
      )}
    >
      <header className="border-b px-6 py-4">
        <div className="flex items-start gap-1">
          <h1 className="min-w-0 flex-1 text-lg font-semibold break-words">
            {row.subject?.trim() || t("list.noSubject")}
          </h1>
          <MarkButton
            label={t(row.seen ? "mark.unread" : "mark.read")}
            shortcut="U"
            onClick={() => toggle("seen")}
          >
            {row.seen ? <Mail /> : <MailOpen />}
          </MarkButton>
          <MarkButton
            label={t(row.flagged ? "mark.unstar" : "mark.star")}
            shortcut="S"
            onClick={() => toggle("flagged")}
          >
            <Star className={cn(row.flagged && "fill-amber-400 text-amber-500")} />
          </MarkButton>
        </div>
        <p className="mt-1 text-sm break-all">
          <span className="text-muted-foreground">{t("reader.from")}: </span>
          {row.from.length > 0 ? row.from.map(personFull).join(", ") : t("list.unknownSender")}
        </p>
        <div className="flex items-center justify-between gap-2">
          <p className="text-xs text-muted-foreground">{fullDate(row.receivedAt, locale)}</p>
          {opened?.kind === "ready" && opened.hasHtml && (
            <Button variant="ghost" size="sm" onClick={() => setAsText(!asText)}>
              {asText ? t("reader.showHtml") : t("reader.showText")}
            </Button>
          )}
        </div>
        {listed.length > 0 && <Attachments items={listed} />}
      </header>
      {showsHtml && opened.hasRemotePictures && (
        <div className="flex items-center gap-3 border-b bg-muted px-6 py-1.5 text-xs">
          <p className="min-w-0 flex-1">
            {withRemote ? t("reader.remoteShown") : t("reader.remoteBlocked")}
          </p>
          <Button variant="outline" size="sm" onClick={() => setWithRemote(!withRemote)}>
            {withRemote ? t("reader.hideRemote") : t("reader.showRemote")}
          </Button>
        </div>
      )}
      {showsHtml && (
        <MessageFrame title={t("reader.label")} address={messageAddress(row.id, withRemote)} />
      )}
      {!showsHtml && (
        <div className="px-6 py-4">
          {content.isError && (
            <p role="alert" className="text-destructive">
              {t("reader.loadFailed")}
            </p>
          )}
          {failure.data ? (
            <p role="alert" className="text-destructive">
              {t("reader.downloadFailed", { reason: errorMessage(t, failure.data.code) })}
            </p>
          ) : (
            opened?.kind === "downloading" && (
              <p role="status" className="text-muted-foreground">
                {t("reader.downloading")}
              </p>
            )
          )}
          {opened?.kind === "ready" &&
            (opened.text.trim() ? (
              <pre className="font-sans text-sm leading-relaxed break-words whitespace-pre-wrap">
                {opened.text}
              </pre>
            ) : (
              <p className="text-muted-foreground">{t("reader.noText")}</p>
            ))}
        </div>
      )}
    </article>
  );
}

function MarkButton({
  label,
  shortcut,
  onClick,
  children,
}: {
  label: string;
  shortcut: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      variant="ghost"
      size="icon"
      aria-label={label}
      aria-keyshortcuts={shortcut}
      title={`${label} (${shortcut})`}
      onClick={onClick}
    >
      {children}
    </Button>
  );
}

/**
 * Shows the HTML of a message. The sandbox forbids scripts, forms and access to the application;
 * `allow-popups` lets links ask for a new window, which Rust answers. Never add `allow-scripts`
 * or `allow-same-origin` (DESIGN.md section 7).
 */
function MessageFrame({ title, address }: { title: string; address: string }) {
  return (
    <iframe
      // A new frame for each address leaves no history behind.
      key={address}
      title={title}
      src={address}
      sandbox="allow-popups"
      referrerPolicy="no-referrer"
      // The page is always light. In another scheme, browsers make the frame opaque.
      className="min-h-0 w-full flex-1 border-0 bg-white [color-scheme:light]"
    />
  );
}

function Attachments({ items }: { items: AttachmentView[] }) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  const run = (action: Promise<unknown>) => {
    setError(null);
    action.catch(setError);
  };
  return (
    <section aria-label={t("reader.attachments")} className="mt-2">
      <ul className="flex max-h-28 flex-wrap gap-2 overflow-y-auto">
        {items.map((item) => {
          const name = item.filename ?? t("reader.unnamed");
          const save = () => run(actionSaveAttachment(item.id));
          const open = () => run(actionOpenAttachment(item.id));
          const label = item.isViewable
            ? t("reader.openAttachment", { name })
            : t("reader.saveAttachment", { name });
          return (
            <li key={item.id} className="flex items-center rounded-md border">
              <Button
                variant="ghost"
                size="sm"
                aria-label={label}
                title={label}
                onClick={item.isViewable ? open : save}
              >
                <Paperclip aria-hidden />
                <span className="max-w-60 truncate">{name}</span>
                <span className="text-muted-foreground">{fileSize(item.size, locale)}</span>
              </Button>
              {item.isViewable && (
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("reader.saveAttachment", { name })}
                  title={t("reader.saveAttachment", { name })}
                  onClick={save}
                >
                  <Download />
                </Button>
              )}
            </li>
          );
        })}
      </ul>
      {error !== null && (
        <p role="alert" className="mt-1 text-xs text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
    </section>
  );
}

function fileSize(bytes: number, locale: string): string {
  const units = ["byte", "kilobyte", "megabyte", "gigabyte"] as const;
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return new Intl.NumberFormat(locale, {
    style: "unit",
    unit: units[unit],
    unitDisplay: "short",
    maximumFractionDigits: unit === 0 ? 0 : 1,
  }).format(value);
}
