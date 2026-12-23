// The right pane: the chosen message, with its formatting or as plain text, and what else is in
// its conversation.
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import {
  Archive,
  Download,
  FolderInput,
  Forward,
  type LucideIcon,
  Mail,
  MailOpen,
  Paperclip,
  Pencil,
  Reply,
  ReplyAll,
  Trash2,
} from "lucide-react";
import { useEffect, useImperativeHandle, useRef, useState, type ReactNode, type Ref } from "react";

import {
  actionOpenAttachment,
  actionSaveAttachment,
  messageAddress,
  queryConversation,
  queryMessage,
} from "@/api";
import type { AnswerKind } from "@/bindings/AnswerKind";
import type { ApiError } from "@/bindings/ApiError";
import type { AttachmentView } from "@/bindings/AttachmentView";
import type { Mark } from "@/bindings/Mark";
import type { MessageRow } from "@/bindings/MessageRow";
import bird from "@/assets/bird.png";
import { DraftMark } from "@/components/draft-mark";
import { MessageFrame } from "@/components/message-frame";
import { StarIcon } from "@/components/star-icon";
import { Button } from "@/components/ui/button";
import { fileSize, fullDate, personFull, personName, shortDate } from "@/format";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";
import { deleteKey } from "@/shortcuts";

/** A message counts as read after its content was shown for this long, not when skipped over. */
export const READ_DELAY_MS = 1000;

/** What can be done with the message that is shown. */
type MessageHandle = {
  /** Marks it as read or starred, or as not if it is. */
  toggle: (mark: Mark) => void;
  /** Opens a window that answers or forwards it, unless it is a draft. */
  answer: (kind: AnswerKind) => void;
};

export type ReaderHandle = MessageHandle & {
  /** Shows the next message of the conversation, which is an older one, or the one before. */
  step: (offset: 1 | -1) => void;
};

/** Changes messages by their IDs. */
export type MarkMessages = (ids: readonly number[], mark: Mark, value: boolean) => void;

/** How messages leave their folder. */
export type Removal = "archive" | "move" | "delete";

type Remove = {
  /** Removes the rows that are chosen in the list. */
  onRemoveChosen: (removal: Removal) => void;
  /** Removes one message of a conversation. */
  onRemoveMessage: (removal: Removal, message: MessageRow) => void;
  /** Deleting is final here. */
  isTrash: boolean;
  /** Continues a draft in a window for writing. */
  onEdit: (messageId: number) => void;
  /** Answers or forwards a message in a window for writing. */
  onAnswer: (messageId: number, kind: AnswerKind) => void;
};

export function ReadingPane({
  row,
  count,
  rowsAreConversations,
  conversations,
  handle,
  onMark,
  onMarkChosen,
  ...remove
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
} & Remove) {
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
        <div className="flex flex-wrap justify-center gap-2">
          {removals(remove.isTrash).map(({ removal, label, Icon }) => (
            <Button
              key={removal}
              variant="outline"
              size="sm"
              onClick={() => remove.onRemoveChosen(removal)}
            >
              <Icon aria-hidden />
              {t(label)}
            </Button>
          ))}
        </div>
      </div>
    );
  }
  if (row === undefined) {
    return (
      <div className="m-auto p-4 text-center">
        <img src={bird} alt="" width={158} height={136} className="mx-auto mb-4 opacity-40" />
        <p className="text-muted-foreground" data-pane-focus="" tabIndex={-1}>
          {t("reader.none")}
        </p>
      </div>
    );
  }
  if (conversations) {
    // If the row stands for the conversation, a new message in it must not replace what is read.
    return (
      <Conversation
        key={rowsAreConversations ? row.threadId : row.id}
        row={row}
        rowIsConversation={rowsAreConversations}
        handle={handle}
        onMark={onMark}
        {...remove}
      />
    );
  }
  // A new message starts with fresh state, including the scroll position.
  return (
    <SingleMessage key={row.id} row={row} handle={handle} onMark={onMark} {...remove} />
  );
}

const ANSWERS = [
  { kind: "reply", label: "answer.reply", shortcut: "R", Icon: Reply },
  { kind: "reply_all", label: "answer.replyAll", shortcut: "A", Icon: ReplyAll },
  { kind: "forward", label: "answer.forward", shortcut: "F", Icon: Forward },
] as const satisfies { kind: AnswerKind; label: MessageKey; shortcut: string; Icon: LucideIcon }[];

function removals(
  isTrash: boolean,
): { removal: Removal; label: MessageKey; shortcut: string; Icon: LucideIcon }[] {
  return [
    { removal: "archive", label: "remove.archive", shortcut: "E", Icon: Archive },
    { removal: "move", label: "remove.move", shortcut: "M", Icon: FolderInput },
    {
      removal: "delete",
      label: isTrash ? "remove.deleteForGood" : "remove.delete",
      shortcut: deleteKey(),
      Icon: Trash2,
    },
  ];
}

function SingleMessage({
  row,
  handle,
  onMark,
  onRemoveChosen,
  isTrash,
  onEdit,
  onAnswer,
}: {
  row: MessageRow;
  handle?: Ref<ReaderHandle>;
  onMark: MarkMessages;
} & Remove) {
  const message = useRef<MessageHandle>(null);
  useImperativeHandle(
    handle,
    () => ({
      step: () => {},
      toggle: (mark) => message.current?.toggle(mark),
      answer: (kind) => message.current?.answer(kind),
    }),
    [],
  );
  return (
    <Message
      row={row}
      handle={message}
      onMark={onMark}
      onRemove={onRemoveChosen}
      isTrash={isTrash}
      onEdit={onEdit}
      onAnswer={onAnswer}
    />
  );
}

/**
 * One message, and a list of the others in its conversation to switch to. They are not shown below
 * each other, because the frame of a message cannot tell how tall it is: it must not run scripts.
 */
function Conversation({
  row,
  rowIsConversation,
  handle,
  onMark,
  onRemoveChosen,
  onRemoveMessage,
  isTrash,
  onEdit,
  onAnswer,
}: {
  row: MessageRow;
  /** Whether the row in the list stands for all messages, or only for this one. */
  rowIsConversation: boolean;
  handle?: Ref<ReaderHandle>;
  onMark: MarkMessages;
} & Remove) {
  const { t, locale } = useI18n();
  const [chosenId, setChosenId] = useState(row.id);
  const messages = useQuery({
    queryKey: keys.conversation(row.id),
    queryFn: () => queryConversation(row.id),
    placeholderData: keepPreviousData,
  }).data;
  const all = messages && messages.length > 0 ? messages : [row];
  // If what was read is gone, the one that took its place is next.
  const lastIndex = useRef(0);
  const found = all.findIndex((message) => message.id === chosenId);
  const index = found === -1 ? Math.min(lastIndex.current, all.length - 1) : found;
  useEffect(() => {
    lastIndex.current = index;
  }, [index]);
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
      answer: (kind) => open.current?.answer(kind),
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
          className="flex max-h-[35%] shrink-0 flex-col border-b bg-list"
        >
          <div className="flex h-9 shrink-0 items-center justify-between gap-2 px-6 pt-1">
            <h2 className="text-xs text-muted-foreground">
              {t("reader.inConversation", { count: all.length.toLocaleString(locale) })}
            </h2>
            <div className="flex items-center gap-1">
              {unread.length > 0 && (
                <Button variant="ghost" size="sm" onClick={() => onMark(unread, "seen", true)}>
                  {t("mark.allRead")}
                </Button>
              )}
              {rowIsConversation &&
                removals(isTrash).map(({ removal, label, shortcut, Icon }) => (
                  <IconButton
                    key={removal}
                    label={`${t("remove.conversation")}: ${t(label)}`}
                    shortcut={shortcut}
                    onClick={() => onRemoveChosen(removal)}
                  >
                    <Icon />
                  </IconButton>
                ))}
            </div>
          </div>
          <ol className="relative min-h-0 overflow-y-auto px-4 pb-2">
            {all.map((message) => (
              <li key={message.id}>
                <button
                  ref={message.id === shown.id ? current : undefined}
                  type="button"
                  aria-current={message.id === shown.id ? "true" : undefined}
                  className={cn(
                    "flex h-7 w-full items-center gap-2 rounded-full px-3 text-left -outline-offset-2",
                    message.id === shown.id ? "bg-selected" : "hover:bg-accent",
                    !message.seen && "font-semibold",
                  )}
                  onClick={() => setChosenId(message.id)}
                >
                  <span
                    aria-hidden
                    className={cn(
                      "size-2 shrink-0 rounded-full",
                      !message.seen && "bg-linear-to-b from-unread-from to-unread-to",
                    )}
                  />
                  {!message.seen && <span className="sr-only">{t("list.unread")}</span>}
                  <span className="w-40 shrink-0 truncate">
                    {message.draft && <DraftMark />}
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
      <Message
        key={shown.id}
        row={shown}
        handle={open}
        onMark={onMark}
        onRemove={(removal) =>
          all.length > 1 ? onRemoveMessage(removal, shown) : onRemoveChosen(removal)
        }
        // The keys are for the whole conversation then.
        hasRemovalKeys={all.length === 1 || !rowIsConversation}
        isTrash={isTrash}
        onEdit={onEdit}
        onAnswer={onAnswer}
      />
    </>
  );
}

function Message({
  row,
  handle,
  onMark,
  onRemove,
  hasRemovalKeys = true,
  isTrash,
  onEdit,
  onAnswer,
}: {
  row: MessageRow;
  handle: Ref<MessageHandle>;
  onMark: MarkMessages;
  onRemove: (removal: Removal) => void;
  hasRemovalKeys?: boolean;
  isTrash: boolean;
} & Pick<Remove, "onEdit" | "onAnswer">) {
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
  const answer = (kind: AnswerKind) => {
    // Nobody has sent it yet.
    if (!row.draft) {
      onAnswer(row.id, kind);
    }
  };
  useImperativeHandle(handle, () => ({ toggle, answer }));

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
  // A draft can change while it is shown, and nothing else can.
  const version = row.draft && !withRemote ? content.dataUpdatedAt : undefined;
  const address = messageAddress(row.id, withRemote, version);
  const listed = opened?.kind === "ready" ? opened.attachments.filter((a) => !a.isInline) : [];

  return (
    <article
      aria-label={row.subject ?? t("list.noSubject")}
      data-pane-focus=""
      tabIndex={-1}
      className={cn(
        "relative flex min-h-0 flex-1 flex-col -outline-offset-2",
        // The frame of a formatted message scrolls by itself.
        !showsHtml && "overflow-y-auto",
      )}
    >
      <header className="border-b px-6 py-4">
        <div className="flex items-start gap-1">
          <h1 className="min-w-0 flex-1 text-[19px] leading-[1.35] font-semibold break-words">
            {row.subject?.trim() || t("list.noSubject")}
          </h1>
          {row.draft && (
            <Button size="sm" onClick={() => onEdit(row.id)}>
              <Pencil aria-hidden />
              {t("draft.edit")}
            </Button>
          )}
          <IconButton
            label={t(row.seen ? "mark.unread" : "mark.read")}
            shortcut="U"
            onClick={() => toggle("seen")}
          >
            {row.seen ? <Mail /> : <MailOpen />}
          </IconButton>
          <IconButton
            label={t(row.flagged ? "mark.unstar" : "mark.star")}
            shortcut="S"
            onClick={() => toggle("flagged")}
          >
            <StarIcon flagged={row.flagged} />
          </IconButton>
          {removals(isTrash).map(({ removal, label, shortcut, Icon }) => (
            <IconButton
              key={removal}
              label={t(label)}
              shortcut={hasRemovalKeys ? shortcut : undefined}
              onClick={() => onRemove(removal)}
            >
              <Icon />
            </IconButton>
          ))}
        </div>
        <p className="mt-1 text-[13px] break-all">
          <span className="text-muted-foreground">{t("reader.from")}: </span>
          {row.from.length > 0 ? row.from.map(personFull).join(", ") : t("list.unknownSender")}
        </p>
        <div className="flex flex-wrap items-center justify-between gap-x-2">
          <p className="text-[13px] text-muted-foreground">{fullDate(row.receivedAt, locale)}</p>
          <div className="flex shrink-0 items-center gap-1">
            {opened?.kind === "ready" && opened.hasHtml && (
              <Button variant="ghost" size="sm" onClick={() => setAsText(!asText)}>
                {asText ? t("reader.showHtml") : t("reader.showText")}
              </Button>
            )}
            {!row.draft &&
              ANSWERS.map(({ kind, label, shortcut, Icon }) => (
                <IconButton
                  key={kind}
                  label={t(label)}
                  shortcut={shortcut}
                  onClick={() => answer(kind)}
                >
                  <Icon />
                </IconButton>
              ))}
          </div>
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
        <MessageFrame title={t("reader.label")} address={address} />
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
              <pre className="max-w-[74ch] font-sans text-[15px] leading-[1.7] break-words whitespace-pre-wrap">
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

function IconButton({
  label,
  shortcut,
  onClick,
  children,
}: {
  label: string;
  shortcut?: string | undefined;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      variant="ghost"
      size="icon"
      // As small as they get, so that the subject has room next to them in a narrow window.
      className="max-[1000px]:size-7.5"
      aria-label={label}
      aria-keyshortcuts={shortcut}
      title={shortcut === undefined ? label : `${label} (${shortcut})`}
      onClick={onClick}
    >
      {children}
    </Button>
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
      <ul className="relative flex max-h-28 flex-wrap gap-2 overflow-y-auto">
        {items.map((item) => {
          const name = item.filename ?? t("reader.unnamed");
          const save = () => run(actionSaveAttachment(item.id));
          const open = () => run(actionOpenAttachment(item.id));
          const label = item.isViewable
            ? t("reader.openAttachment", { name })
            : t("reader.saveAttachment", { name });
          return (
            <li key={item.id} className="flex items-center rounded-full bg-muted">
              <Button
                variant="ghost"
                size="sm"
                className="-outline-offset-2 hover:bg-selected"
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
                  size="icon-sm"
                  className="-outline-offset-2 hover:bg-selected"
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
