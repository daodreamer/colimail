// The open message: sender, attachments and text. Its state starts fresh for every message.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Download, Ellipsis, Image, ImageOff, Paperclip } from "lucide-react";
import {
  useCallback,
  useEffect,
  useImperativeHandle,
  useId,
  useRef,
  useState,
  type MouseEvent,
  type Ref,
  type RefObject,
} from "react";

import {
  actionOpenAttachment,
  actionSaveAttachment,
  actionSaveAttachments,
  actionTrustSender,
  messageAddress,
  queryMessage,
  querySaves,
} from "@/api";
import type { PrintRequest } from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import type { AttachmentView } from "@/bindings/AttachmentView";
import type { BlockReason } from "@/bindings/BlockReason";
import type { LinkView } from "@/bindings/LinkView";
import type { MessageRow } from "@/bindings/MessageRow";
import type { Person } from "@/bindings/Person";
import type { RemotePictures } from "@/bindings/RemotePictures";
import type { UnsubscribeView } from "@/bindings/UnsubscribeView";
import { Menu, type MenuPlace } from "@/components/menu";
import { MessageFrame } from "@/components/message-frame";
import { Button } from "@/components/ui/button";
import { fileSize, fullDate, personFull, personName } from "@/format";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { useFrameMatches, useTextMatches } from "@/message-matches";
import { keys, refreshPictures } from "@/queries";

import { MessagePeople, PeopleList } from "./MessagePeople";
import { PromotionReason } from "./PromotionReason";
import { READ_DELAY_MS } from "./read-delay";
import type { MarkMessages } from "./ReadingPane";
import { useShownTime } from "./shown-time";
import { UnsubscribeButton, UnsubscribeNotice } from "./Unsubscribe";

/** How the user leaves mailing lists. */
export type Unsubscribing = {
  /** In the way that the message offers. The sender is as the user sees them. */
  leave: (message: MessageRow, sender: string, view: UnsubscribeView) => void;
  /** Asks whether to open the page for it. */
  open: (link: LinkView) => void;
};

export type CardAction = { label: string; onChoose: () => void };

export function MessageCard({
  card,
  isLifted,
  row,
  decided,
  isNext,
  onMark,
  actions,
  printer,
  onPrint,
  unsubscribing,
  onKeep,
  query,
}: {
  /** What `useDeck` places and moves. Nothing else may transform it. */
  card: Ref<HTMLDivElement>;
  /** Whether others are behind it, on which it throws a shadow. */
  isLifted: boolean;
  row: MessageRow;
  /** The message of which the user has said whether it is read. */
  decided: RefObject<number | null>;
  /** Whether it is only shown because the one before it has gone. */
  isNext: RefObject<boolean>;
  onMark: MarkMessages;
  /** What else is in its menu. */
  actions: readonly CardAction[];
  /** Prints the message as it is shown, or is `null` while it is not here. */
  printer: RefObject<(() => void) | null>;
  onPrint: (request: PrintRequest) => void;
  unsubscribing: Unsubscribing;
  /** Takes it out of the promotions. */
  onKeep: () => void;
  /** What was searched for is marked in the message. Empty if there is no search. */
  query: string;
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
  // The same for its pictures.
  const pictureFailure = useQuery<ApiError | null>({
    queryKey: keys.pictureError(row.id),
    queryFn: () => null,
    enabled: false,
  });
  const opened = content.data;
  // Both start over with every message, because showing pictures is a decision about one of them.
  const [asText, setAsText] = useState(false);
  const [showsOnce, setShowsOnce] = useState(false);
  const [showsPeople, setShowsPeople] = useState(false);
  const peopleId = useId();
  const recipients = opened?.kind === "ready" ? opened.recipients : undefined;
  const hasHtml = opened?.kind === "ready" && opened.hasHtml;
  const showsHtml = hasHtml && !asText;
  const pictures = opened?.kind === "ready" ? opened.remotePictures : undefined;
  const withRemote = pictures?.kind === "shown" || (pictures?.kind === "blocked" && showsOnce);

  const plain = useRef<HTMLPreElement>(null);
  useFrameMatches(row.id, showsHtml ? query : "");
  useTextMatches(plain, opened?.kind === "ready" && !showsHtml ? opened.text : "", query);

  /** How often the user has wanted to load them again. */
  const [attempt, setAttempt] = useState(0);
  const client = useQueryClient();
  // The error may be resolved.
  useEffect(() => {
    client.setQueryData<ApiError | null>(keys.pictureError(row.id), null);
  }, [client, row.id, withRemote, attempt]);

  // Always the latest values, because the timer must not start again when they change.
  const markRead = useRef(() => {});
  markRead.current = () => {
    if (!row.seen && decided.current !== row.id) {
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
  useShownTime(row.id, isShown && !row.draft, row.seen, isNext);
  // A draft can change while it is shown, and nothing else can.
  const version = row.draft && !withRemote ? content.dataUpdatedAt : undefined;
  const address = messageAddress(row.id, withRemote, version);
  const listed = opened?.kind === "ready" ? opened.attachments.filter((a) => !a.isInline) : [];
  const [sender] = row.from;
  const names = row.from.map(personName).join(", ") || t("list.unknownSender");
  // With several people, there is only room for the names. Without a name, this is it already.
  const email = row.from.length === 1 && sender?.email !== names ? sender?.email : undefined;
  const isReady = opened?.kind === "ready";
  const list = opened?.kind === "ready" ? opened.unsubscribe : undefined;
  const leaveList = () => list && unsubscribing.leave(row, names, list);
  const print = () => {
    const everybody = (people: readonly Person[]) => people.map(personFull).join(", ");
    const lines: [MessageKey, string][] = [
      ["reader.from", everybody(row.from)],
      ["compose.to", everybody(recipients?.to ?? [])],
      ["compose.cc", everybody(recipients?.cc ?? [])],
      ["compose.bcc", everybody(recipients?.bcc ?? [])],
      ["print.date", fullDate(row.receivedAt, locale)],
      [
        "reader.attachments",
        listed.map(({ filename }) => filename ?? t("reader.unnamed")).join(", "),
      ],
    ];
    onPrint({
      messageId: row.id,
      isPlain: !showsHtml,
      hasRemote: showsHtml && withRemote,
      title: t("print.title"),
      subject: row.subject?.trim() || t("list.noSubject"),
      lines: lines.filter(([, text]) => text !== "").map(([label, text]) => [t(label), text]),
    });
  };
  useImperativeHandle<(() => void) | null, (() => void) | null>(printer, () =>
    isReady ? print : null,
  );
  const items = [
    ...(hasHtml
      ? [
          {
            label: t(asText ? "reader.showHtml" : "reader.showText"),
            onChoose: () => setAsText(!asText),
          },
        ]
      : []),
    ...(isReady ? [{ label: t("reader.print"), onChoose: print }] : []),
    ...actions,
  ];

  return (
    <div
      ref={card}
      data-card=""
      className={cn(
        "on-card absolute inset-x-0 top-0 z-2 flex origin-top flex-col overflow-hidden rounded-card bg-background",
        isLifted && "shadow-lift",
        // Above everything, because what the card shows goes up to its edge.
        "after:pointer-events-none after:absolute after:inset-0 after:z-10 after:rounded-card",
        "has-[>article:focus-visible]:after:outline-2 has-[>article:focus-visible]:after:-outline-offset-2",
        "has-[>article:focus-visible]:after:outline-ring",
      )}
    >
      <article
        aria-label={row.subject ?? t("list.noSubject")}
        data-pane-focus=""
        tabIndex={-1}
        className={cn(
          "relative flex min-h-0 flex-1 flex-col outline-transparent",
          // The frame of a formatted message scrolls by itself.
          !showsHtml && "overflow-y-auto",
        )}
      >
        <header className="sticky top-0 z-1 flex shrink-0 items-start gap-2 bg-background pt-3 pr-3 pb-2.5 pl-5">
          <div className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2">
            <p className="flex min-w-0 flex-1 items-baseline gap-2 @max-[500px]/reader:basis-full">
              <span className="sr-only">{t("reader.from")}: </span>
              <span
                title={names}
                className={cn("truncate font-semibold", email !== undefined && "max-w-[60%]")}
              >
                {names}
              </span>
              {email !== undefined && (
                <span
                  title={email}
                  // It gives way before the name does.
                  className="min-w-0 shrink-[9999] truncate text-[13px] text-muted-foreground"
                >
                  {email}
                </span>
              )}
              {list && <UnsubscribeButton view={list} onLeave={leaveList} />}
            </p>
            <time
              dateTime={new Date(row.receivedAt * 1000).toISOString()}
              className="shrink-0 text-[13px] text-muted-foreground tabular-nums"
            >
              {fullDate(row.receivedAt, locale)}
            </time>
            <div className="mt-0.5 flex basis-full">
              <MessagePeople
                row={row}
                recipients={recipients}
                isOpen={showsPeople}
                onToggle={() => setShowsPeople(!showsPeople)}
                id={peopleId}
              />
            </div>
          </div>
          {items.length > 0 && <More items={items} />}
        </header>
        {showsPeople && <PeopleList row={row} recipients={recipients} id={peopleId} />}
        {list && (
          <UnsubscribeNotice view={list} onLeave={leaveList} onOpen={unsubscribing.open} />
        )}
        <PromotionReason messageId={row.id} onKeep={onKeep} />
        {listed.length > 0 && <Attachments messageId={row.id} items={listed} />}
        {showsHtml && pictures?.kind === "blocked" && (
          <BlockedPictures pictures={pictures} isShown={showsOnce} onShow={setShowsOnce} />
        )}
        {showsHtml && withRemote && pictureFailure.data && (
          <PicturesFailed error={pictureFailure.data} onRetry={() => setAttempt(attempt + 1)} />
        )}
        {showsHtml ? (
          <MessageFrame
            // Loads the page again.
            key={attempt}
            title={t("reader.label")}
            address={address}
            // The mail is white in any theme. In the dark one it is a sheet of its own.
            className="rounded-b-card border-t dark:mx-3.5 dark:mb-3.5 dark:rounded-menu dark:border-t-0"
          />
        ) : (
          <div className="px-5 pt-2 pb-8">
            {content.isError && !isReady && (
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
                <pre
                  ref={plain}
                  data-whole-text=""
                  className="max-w-[74ch] font-sans text-[15px] leading-[1.7] break-words whitespace-pre-wrap"
                >
                  {opened.text}
                </pre>
              ) : (
                <p className="text-muted-foreground">{t("reader.noText")}</p>
              ))}
          </div>
        )}
      </article>
    </div>
  );
}

const BLOCKED: Record<BlockReason, MessageKey> = {
  junk: "reader.blockedJunk",
  unconfirmed: "reader.blockedUnconfirmed",
  disguised: "reader.blockedDisguised",
  default: "reader.remoteBlocked",
};

/** The proxy of the system blocks them. Without it, they would tell the sender too much. */
function PicturesFailed({ error, onRetry }: { error: ApiError; onRetry: () => void }) {
  const { t } = useI18n();
  return (
    <div className="mx-3.5 mb-3 flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1.5 rounded-card bg-accent py-1.5 pr-1.5 pl-4 text-[13px]">
      <ImageOff aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <p role="status" className="min-w-0 flex-1 basis-40 text-xs text-muted-foreground">
        {t("reader.picturesFailed", { reason: errorMessage(t, error.code) })}
      </p>
      <Button
        variant="outline"
        size="sm"
        className="ml-auto bg-background"
        onClick={({ currentTarget }) => {
          // It is about to go.
          currentTarget.closest("article")?.focus();
          onRetry();
        }}
      >
        {t("outbox.retry")}
      </Button>
    </div>
  );
}

/** Why the pictures are not shown, and what can be done about it. */
function BlockedPictures({
  pictures: { reason, sender },
  isShown,
  onShow,
}: {
  pictures: Extract<RemotePictures, { kind: "blocked" }>;
  /** Whether they are shown this once. */
  isShown: boolean;
  onShow: (isShown: boolean) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [error, setError] = useState<unknown>(null);
  const trust = async (address: string, button: HTMLElement) => {
    setError(null);
    try {
      await actionTrustSender(address);
    } catch (failure) {
      setError(failure);
      return;
    }
    if (document.activeElement === button) {
      // It is about to go.
      button.closest("article")?.focus();
    }
    await refreshPictures(client);
  };
  const Icon = isShown ? Image : ImageOff;
  return (
    <div className="mx-3.5 mb-3 flex shrink-0 flex-wrap items-center gap-x-3 gap-y-1.5 rounded-card bg-accent py-1.5 pr-1.5 pl-4 text-[13px]">
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      {error !== null ? (
        <p role="alert" className="min-w-0 flex-1 text-xs text-destructive">
          {errorMessage(t, error)}
        </p>
      ) : (
        !isShown && (
          <p className="min-w-0 flex-1 basis-40 text-xs text-muted-foreground">{t(BLOCKED[reason])}</p>
        )
      )}
      <div className="ml-auto flex flex-wrap justify-end gap-1.5">
        <Button variant="outline" size="sm" className="bg-background" onClick={() => onShow(!isShown)}>
          {t(isShown ? "reader.hideRemote" : "reader.showRemote")}
        </Button>
        {sender !== null && (
          <Button
            variant="outline"
            size="sm"
            className="bg-background"
            title={sender}
            onClick={({ currentTarget }) => void trust(sender, currentTarget)}
          >
            {t("reader.trustSender")}
          </Button>
        )}
      </div>
    </div>
  );
}

function More({ items }: { items: readonly CardAction[] }) {
  const { t } = useI18n();
  const [menu, setMenu] = useState<MenuPlace | null>(null);
  const close = useCallback(() => setMenu(null), []);
  const open = ({ currentTarget }: MouseEvent<HTMLElement>) => {
    const { right, bottom } = currentTarget.getBoundingClientRect();
    setMenu({ x: right, y: bottom });
  };
  const label = t("reader.more");
  return (
    <>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        title={label}
        onClick={open}
      >
        <Ellipsis />
      </Button>
      {menu && <Menu label={label} items={items} place={menu} onClose={close} />}
    </>
  );
}

function Attachments({ messageId, items }: { messageId: number; items: AttachmentView[] }) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  /** How many were saved together the last time. */
  const [saved, setSaved] = useState(0);
  const run = (action: Promise<unknown>) => {
    setError(null);
    setSaved(0);
    action.catch(setError);
  };
  const saveAll = async () => {
    setError(null);
    setSaved(0);
    try {
      const ids = items.map(({ id }) => id);
      // A notice reports what was not saved, because the user may be reading something else.
      setSaved((await actionSaveAttachments(messageId, ids))?.saved ?? 0);
    } catch (failure) {
      setError(failure);
    }
  };
  return (
    <section aria-label={t("reader.attachments")} className="shrink-0 px-5 pb-3">
      <div className="flex items-start gap-2">
        <ul className="relative flex max-h-29 min-w-0 flex-1 flex-wrap gap-2 overflow-y-auto">
          {items.map((item) => {
            const name = item.filename ?? t("reader.unnamed");
            const save = () => run(actionSaveAttachment(item.id));
            const open = () => run(actionOpenAttachment(item.id));
            const label = item.isViewable
              ? t("reader.openAttachment", { name })
              : t("reader.saveAttachment", { name });
            return (
              <li key={item.id} className="flex max-w-full items-center rounded-full bg-accent">
                <Button
                  variant="ghost"
                  className="min-w-0 shrink px-3 text-[13px] -outline-offset-2 hover:bg-selected"
                  aria-label={label}
                  title={label}
                  onClick={item.isViewable ? open : save}
                >
                  <Paperclip aria-hidden />
                  <span className="max-w-60 min-w-0 truncate">{name}</span>
                  <span className="text-xs text-muted-foreground">{fileSize(item.size, locale)}</span>
                </Button>
                {item.isViewable && (
                  <Button
                    variant="ghost"
                    size="icon"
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
        {items.length > 1 && <SaveAll messageId={messageId} onSave={saveAll} />}
      </div>
      {/* Always there, or screen readers would not notice the text. */}
      <p role="status" className="text-xs text-muted-foreground not-empty:mt-1">
        {saved > 0 && t("reader.savedAll", { count: saved.toLocaleString(locale) })}
      </p>
      {error !== null && (
        <p role="alert" className="mt-1 text-xs text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
    </section>
  );
}

/** Asks for a folder for all attachments, and shows how far that is. */
function SaveAll({ messageId, onSave }: { messageId: number; onSave: () => Promise<void> }) {
  const { t, locale } = useI18n();
  /** Also while the user is asked, which Rust does not tell. */
  const [isAsking, setAsking] = useState(false);
  const saves = useQuery({ queryKey: keys.saves, queryFn: querySaves }).data;
  // It may have been started before the user came back to this message.
  const running = saves?.find((save) => save.messageId === messageId && save.isRunning);
  const isBusy = isAsking || running !== undefined;
  const save = async () => {
    setAsking(true);
    await onSave();
    setAsking(false);
  };
  return (
    <Button
      variant="outline"
      className="text-[13px] tabular-nums aria-disabled:opacity-50"
      // Not `disabled`, which would lose the focus.
      aria-disabled={isBusy || undefined}
      onClick={() => void (isBusy || save())}
    >
      <Download aria-hidden />
      {running
        ? t("reader.savingAll", {
            done: running.done.toLocaleString(locale),
            total: running.total.toLocaleString(locale),
          })
        : t("reader.saveAll")}
    </Button>
  );
}
