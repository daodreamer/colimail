// The right pane: the actions for the chosen message, its subject, and its card with the rest of
// its conversation.
import { useQuery } from "@tanstack/react-query";
import {
  Archive,
  FolderInput,
  Forward,
  type LucideIcon,
  Mail,
  MailOpen,
  MessagesSquare,
  Pencil,
  Printer,
  Reply,
  ReplyAll,
  ShieldAlert,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type Ref,
  type RefObject,
} from "react";

import { queryConversation, queryMessage, type PrintRequest } from "@/api";
import bird from "@/assets/bird.png";
import type { AnswerKind } from "@/bindings/AnswerKind";
import type { Mark } from "@/bindings/Mark";
import type { MessageRow } from "@/bindings/MessageRow";
import { frameFocusOf, keepFrameFocus } from "@/components/message-frame";
import { StarIcon } from "@/components/star-icon";
import { Button } from "@/components/ui/button";
import { DragArea } from "@/components/window-chrome";
import { useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import type { Read, Reading } from "@/list-memory";
import { rowKey } from "@/message-rows";
import type { Removal } from "@/place";
import { keys } from "@/queries";
import { ariaKey, deleteKey, focusPane, printKey, useKeptFocus } from "@/shortcuts";

import { ConversationDeck } from "./ConversationDeck";
import { foldedAt, foldedBack } from "./deck";
import { useDeck } from "./deck-motion";
import { MessageCard, type CardAction, type Unsubscribing } from "./MessageCard";

export type ReaderHandle = {
  /** Marks the message as read or starred, or as not if it is. */
  toggle: (mark: Mark) => void;
  /** Opens a window that answers or forwards it, unless it is a draft. */
  answer: (kind: AnswerKind) => void;
  /** Prints it, once it is here. */
  print: () => void;
  /** Shows the next message of the conversation, which is an older one, or the one before. */
  step: (offset: 1 | -1) => void;
  /** Spreads out the messages of the conversation, or folds them up. */
  toggleDeck: () => void;
  /** The message that is shown, and where its card is. */
  shown: () => { message: MessageRow; box: DOMRect } | undefined;
  /**
   * The user has decided whether the rows with these `rowKey`s are read, so they are not marked
   * automatically.
   */
  decide: (keys: readonly number[]) => void;
  /** The user has removed this message, so another one of its conversation may follow. */
  leave: (messageId: number) => void;
  /** Says that the row with this `rowKey` comes next because the one before was removed. */
  expect: (key: number) => void;
};

/** Changes messages by their IDs. */
export type MarkMessages = (ids: readonly number[], mark: Mark, value: boolean) => void;

const ANSWERS = [
  { kind: "reply_all", label: "answer.replyAll", shortcut: "A", Icon: ReplyAll },
  { kind: "forward", label: "answer.forward", shortcut: "F", Icon: Forward },
] as const satisfies { kind: AnswerKind; label: MessageKey; shortcut: string; Icon: LucideIcon }[];

type RemovalItem = {
  removal: Removal;
  label: MessageKey;
  /** For one message of a conversation. */
  single: MessageKey;
  shortcut: string;
  Icon: LucideIcon;
  /** A narrow bar has no room for it. It is in the menu of the message as well. */
  isExtra?: boolean;
};

/** Where the messages are, as far as that changes what can be done. */
type From = { isTrash: boolean; isJunk: boolean };

function removals({ isTrash, isJunk }: From): RemovalItem[] {
  return [
    {
      removal: "archive",
      label: "remove.archive",
      single: "remove.archiveOne",
      shortcut: "E",
      Icon: Archive,
    },
    {
      removal: "move",
      label: "remove.move",
      single: "remove.moveOne",
      shortcut: "M",
      Icon: FolderInput,
    },
    {
      removal: isJunk ? "not_junk" : "junk",
      label: isJunk ? "remove.notJunk" : "remove.junk",
      single: isJunk ? "remove.notJunkOne" : "remove.junkOne",
      shortcut: "!",
      Icon: isJunk ? ShieldCheck : ShieldAlert,
      isExtra: true,
    },
    {
      removal: "delete",
      label: isTrash ? "remove.deleteForGood" : "remove.delete",
      single: isTrash ? "remove.deleteOneForGood" : "remove.deleteOne",
      shortcut: deleteKey(),
      Icon: Trash2,
    },
  ];
}

export function ReadingPane({
  row,
  isLost = false,
  resumed,
  reading,
  index,
  count,
  rowsAreConversations,
  conversations,
  handle,
  onMark,
  onMarkChosen,
  onRemoveChosen,
  onRemoveMessage,
  isTrash,
  query = "",
  isJunk,
  onEdit,
  onAnswer,
  onPrint,
  unsubscribing,
}: {
  /** The chosen row of the list. */
  row: MessageRow | undefined;
  /** Another program has removed that row from the list, so nothing is chosen there. */
  isLost?: boolean;
  /** What was read of `row` before, if it is chosen only because its list is shown again. */
  resumed?: Read | undefined;
  /** Where to say what is read. */
  reading?: RefObject<Reading | null>;
  /** Where that is in the list. */
  index: number | undefined;
  count: number;
  /** Whether the chosen rows of the list stand for conversations. */
  rowsAreConversations: boolean;
  /** Whether to show the conversation of a message. */
  conversations: boolean;
  handle?: Ref<ReaderHandle>;
  onMark: MarkMessages;
  /** Changes all chosen rows of the list. */
  onMarkChosen: (mark: Mark, value: boolean) => void;
  /** Removes the rows that are chosen in the list. */
  onRemoveChosen: (removal: Removal) => void;
  /** Removes one message of a conversation. */
  onRemoveMessage: (removal: Removal, message: MessageRow) => void;
  /** Deleting is final here. */
  isTrash: boolean;
  /** What was searched for, if the results are shown. */
  query?: string;
  /** The chosen rows are in the junk folder. */
  isJunk: boolean;
  /** Continues a draft in a window for writing. */
  onEdit: (messageId: number) => void;
  /** Answers or forwards a message in a window for writing. */
  onAnswer: (messageId: number, kind: AnswerKind) => void;
  /** Opens a window that prints a message. */
  onPrint: (request: PrintRequest) => void;
  unsubscribing: Unsubscribing;
}) {
  const { t, locale } = useI18n();
  const printer = useRef<(() => void) | null>(null);
  const read = count > 1 ? undefined : row;
  const { all, isRead, size, place, shown, isKept, group, isOpen, choose, turn, leave } = useConversation(
    read,
    rowsAreConversations,
    conversations,
    resumed?.id,
  );
  /** It can still be read, but not changed. */
  const isGone = isLost || isKept;
  // Once the user has decided whether a message is read, that does not change by itself.
  const decided = useRef<number | null>(null);
  const toggle = (mark: Mark) => {
    if (shown && !isGone) {
      if (mark === "seen") {
        decided.current = shown.id;
      }
      onMark([shown.id], mark, !shown[mark]);
    }
  };
  const answer = (kind: AnswerKind) => {
    // Nobody has sent a draft yet.
    if (shown && !shown.draft) {
      onAnswer(shown.id, kind);
    }
  };
  const shownId = shown?.id;
  const others = useMemo(
    () => (isRead ? all.filter(({ id }) => id !== shownId) : null),
    [all, isRead, shownId],
  );
  const awaited = useRef<string | null>(null);
  const { box, list, sheet, card } = useDeck({
    group,
    shownId,
    others: useMemo(() => others && others.map(({ id }) => id), [others]),
    count: size,
    isOpen,
    index,
    awaited,
    onOther: () => {
      decided.current = null;
    },
  });
  // After `onOther`. The user has not opened it again, so its state still counts.
  useLayoutEffect(() => {
    if (resumed && !resumed.mayMark && shownId === resumed.id) {
      decided.current = resumed.id;
    }
    // Only when it is shown again, not whenever the user comes back to it.
  }, [resumed]);
  useLayoutEffect(() => {
    if (reading) {
      reading.current =
        read && shown
          ? { key: rowKey(read, rowsAreConversations), id: shown.id, seen: shown.seen, decided }
          : null;
    }
  });
  /** The `group` in which another message is about to be shown, although the user did not choose it. */
  const following = useRef<string | null>(null);
  /** Whether the message that is shown now was such a one. */
  const isNext = useRef(false);
  const lastShown = useRef<number | undefined>(undefined);
  useLayoutEffect(() => {
    if (lastShown.current !== shownId) {
      isNext.current =
        (group !== null && following.current === group) || (resumed?.id === shownId && resumed !== undefined);
      lastShown.current = shownId;
      following.current = null;
    }
  });
  const pane = useRef<HTMLDivElement>(null);
  /** Whether the message gets the focus when the conversation is folded up. */
  const wantsFocus = useRef(false);
  const toggleDeck = () => {
    wantsFocus.current = true;
    turn();
  };
  const chooseStrip = useCallback(
    (id: number) => {
      wantsFocus.current = true;
      choose(id);
    },
    [choose],
  );
  useImperativeHandle(handle, () => ({
    toggle,
    answer,
    print: () => printer.current?.(),
    step: (offset) => {
      const next = all[place + offset];
      if (next) {
        // The strips cannot keep the focus, but who is in the list stays there.
        wantsFocus.current = isOpen && hasFocus(pane.current);
        choose(next.id);
      }
    },
    toggleDeck,
    shown: () =>
      shown && card.current
        ? { message: shown, box: card.current.getBoundingClientRect() }
        : undefined,
    decide: (keys) => {
      if (shown && keys.includes(rowKey(shown, rowsAreConversations))) {
        decided.current = shown.id;
      }
    },
    leave: (messageId) => {
      following.current = group;
      leave(messageId);
    },
    expect: (key) => {
      awaited.current = groupOf(key, rowsAreConversations);
      following.current = awaited.current;
    },
  }));
  const wasOpen = useRef({ group, isOpen });
  useLayoutEffect(() => {
    const before = wasOpen.current;
    wasOpen.current = { group, isOpen };
    if (isOpen && !before.isOpen) {
      // What is next to the message. Moving cards must not make anything scroll.
      list.current?.querySelector<HTMLElement>("li:last-child button")?.focus({ preventScroll: true });
    } else if (!isOpen && wantsFocus.current && before.isOpen && before.group === group) {
      card.current?.querySelector<HTMLElement>("article")?.focus({ preventScroll: true });
    }
    if (isOpen !== before.isOpen || before.group !== group) {
      wantsFocus.current = false;
    }
  }, [group, isOpen, list, card]);
  useEffect(() => {
    if (!isOpen) {
      return undefined;
    }
    // Whatever else Escape is for has handled it already, or is somewhere else.
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !event.defaultPrevented &&
        !event.isComposing &&
        !document.querySelector("dialog[open]:not([data-leaving])") &&
        hasFocus(pane.current)
      ) {
        event.preventDefault();
        wantsFocus.current = true;
        turn();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isOpen, turn]);
  // The card with the focus is gone when another message is shown.
  const deckId = useId();
  useKeptFocus("[data-reader]", (lost) => {
    const main = pane.current?.closest<HTMLElement>("[data-pane]");
    if (main) {
      const focus = frameFocusOf(lost);
      focusPane(main);
      if (focus) {
        keepFrameFocus(focus);
      }
    }
  });

  if (!shown) {
    return (
      <>
        <DragArea className="h-14 shrink-0" />
        <div ref={pane} data-reader="" className="relative flex min-h-0 flex-1 flex-col">
          {count > 1 ? (
            <Several
              count={count}
              areConversations={rowsAreConversations}
              from={{ isTrash, isJunk }}
              onMark={onMarkChosen}
              onRemove={onRemoveChosen}
            />
          ) : (
            <div className="m-auto p-4 text-center">
              <img src={bird} alt="" width={158} height={136} className="mx-auto mb-4" />
              <p
                className="rounded-full px-3 py-1 text-muted-foreground"
                data-pane-focus=""
                tabIndex={-1}
              >
                {t("reader.none")}
              </p>
            </div>
          )}
        </div>
      </>
    );
  }

  // The keys are for the row in the list. If that is a conversation, so are the buttons, and the
  // menu of the card is for its message. The size is known before the messages are.
  const isWhole = rowsAreConversations && size > 1;
  const isChosen = rowsAreConversations || shown.id === row?.id;
  const subject = shown.subject?.trim() || t("list.noSubject");
  const unread = all
    .filter(({ id, seen }) => !seen && !(isKept && id === shown.id))
    .map(({ id }) => id);
  // What is for the row in the list, or for the message that is shown.
  const from = { isTrash, isJunk: isWhole ? isJunk : shown.isJunk };
  const remove = (removal: Removal) =>
    isChosen ? onRemoveChosen(removal) : onRemoveMessage(removal, shown);
  // A draft is no mail that somebody has sent.
  const offered = removals(from).filter(({ isExtra }) => !(isExtra && shown.draft));
  const inMenu: CardAction[] = isGone
    ? []
    : isWhole
    ? removals({ isTrash, isJunk: shown.isJunk })
        .filter(({ isExtra }) => !(isExtra && shown.draft))
        .map(({ removal, single }) => ({
          label: t(single),
          onChoose: () => onRemoveMessage(removal, shown),
        }))
    : offered
        .filter(({ isExtra }) => isExtra)
        .map(({ removal, label }) => ({ label: t(label), onChoose: () => remove(removal) }));
  return (
    <>
      <DragArea className="flex h-14 shrink-0 items-center gap-0.5">
        <div data-reader="" className="contents">
          {shown.draft ? (
            <MainButton label={t("draft.edit")} Icon={Pencil} onClick={() => onEdit(shown.id)} />
          ) : (
            <>
              <MainButton
                label={t("answer.reply")}
                shortcut="R"
                Icon={Reply}
                onClick={() => answer("reply")}
              />
              {ANSWERS.map(({ kind, label, shortcut, Icon }) => (
                <BarButton
                  key={kind}
                  label={t(label)}
                  shortcut={shortcut}
                  onClick={() => answer(kind)}
                >
                  <Icon />
                </BarButton>
              ))}
            </>
          )}
          <span className="w-2 shrink-0" />
          {!isGone && (
            <>
              <BarButton
                label={t(shown.flagged ? "mark.unstar" : "mark.star")}
                shortcut="S"
                onClick={() => toggle("flagged")}
              >
                {/* It bounces when this message changes, not when there is another one. */}
                <StarIcon key={shown.id} flagged={shown.flagged} />
              </BarButton>
              <BarButton
                label={t(shown.seen ? "mark.unread" : "mark.read")}
                shortcut="U"
                onClick={() => toggle("seen")}
              >
                {shown.seen ? <Mail /> : <MailOpen />}
              </BarButton>
            </>
          )}
          <PrintButton messageId={shown.id} onClick={() => printer.current?.()} />
          {!isLost && offered.map(({ removal, label, shortcut, Icon, isExtra }) => (
            <BarButton
              key={removal}
              label={isWhole ? `${t("remove.conversation")}: ${t(label)}` : t(label)}
              // Next to the message that was found, the button is for another one than the key.
              shortcut={isChosen ? shortcut : undefined}
              hidesBelow={isExtra ? 484 : undefined}
              onClick={() => remove(removal)}
            >
              <Icon />
            </BarButton>
          ))}
        </div>
      </DragArea>
      <div data-reader="" className="flex min-h-10 shrink-0 items-start gap-3 pr-2 pb-2 pl-3">
        <h1
          title={subject}
          className="line-clamp-2 min-w-0 flex-1 text-[19px] leading-[1.35] font-semibold break-words"
        >
          {subject}
        </h1>
        {isGone && (
          <p
            role="status"
            className="flex h-7.5 shrink-0 items-center rounded-full bg-selected px-3 text-xs"
          >
            {t("reader.gone")}
          </p>
        )}
        {all.length > 1 && unread.length > 0 && (
          <Button variant="soft" size="sm" onClick={() => onMark(unread, "seen", true)}>
            {t("mark.allRead")}
          </Button>
        )}
        {size > 1 && (
          <Button
            variant="soft"
            size="sm"
            aria-expanded={isOpen}
            aria-controls={deckId}
            aria-keyshortcuts="O"
            title={withKey(t("reader.inConversation"), "O")}
            onClick={toggleDeck}
          >
            <MessagesSquare aria-hidden />
            {/* Both are there, so that the button does not change its width and move the
                subject. */}
            <span className="grid text-left *:col-start-1 *:row-start-1">
              <span aria-hidden={isOpen} className={cn(isOpen && "invisible")}>
                {t("reader.messages", { count: size.toLocaleString(locale) })}
              </span>
              <span aria-hidden={!isOpen} className={cn(!isOpen && "invisible")}>{t("reader.fold")}</span>
            </span>
          </Button>
        )}
      </div>
      <div
        ref={(element) => {
          box.current = element;
          pane.current = element;
        }}
        data-reader=""
        className="relative isolate min-h-0 flex-1"
      >
        {size > 1 && (
          <ConversationDeck
            key={group}
            id={deckId}
            list={list}
            messages={others}
            count={size}
            isOpen={isOpen}
            onChoose={chooseStrip}
          />
        )}
        {/* A blank sheet under the message, which is visible until the new one has come in. The
            old one is gone at once, so that there is never more than one frame. */}
        <div
          ref={sheet}
          aria-hidden
          data-sheet=""
          className="on-card absolute inset-x-0 bottom-0 z-1 rounded-card bg-background"
        />
        <MessageCard
          key={shown.id}
          card={card}
          isLifted={size > 1}
          row={shown}
          decided={decided}
          isNext={isNext}
          onMark={onMark}
          actions={inMenu}
          printer={printer}
          onPrint={onPrint}
          unsubscribing={unsubscribing}
          onKeep={() =>
            isGone ? onRemoveMessage("not_promotion", shown) : remove("not_promotion")
          }
          query={query}
        />
      </div>
    </>
  );
}

/** Whether something in the same pane has the focus. */
const hasFocus = (element: HTMLElement | null) =>
  element?.closest("[data-pane]")?.contains(document.activeElement) === true;

/** What is shown for a row, by its `rowKey`. */
const groupOf = (key: number, isConversation: boolean) => `${isConversation ? "c" : "m"}${key}`;

const isOlder = (one: MessageRow, other: MessageRow) =>
  one.receivedAt < other.receivedAt || (one.receivedAt === other.receivedAt && one.id < other.id);

/**
 * Which message of a conversation is shown, and whether all are spread out. Without a
 * conversation, that is the one in the list.
 */
function useConversation(
  row: MessageRow | undefined,
  rowIsConversation: boolean,
  isWanted: boolean,
  /** The message to begin with, instead of the one of the row. */
  firstId: number | undefined,
) {
  // If the row stands for the conversation, a new message in it must not replace the open one.
  const group = row ? groupOf(rowKey(row, rowIsConversation), rowIsConversation) : null;
  // Another conversation is folded up.
  const [chosen, setChosen] = useState<{
    group: string | null;
    id: number | undefined;
    wantsOpen: boolean;
    /** The message that the user has removed last. */
    leftId?: number;
  }>({ group, id: firstId ?? row?.id, wantsOpen: false });
  if (chosen.group !== group) {
    setChosen({ group, id: firstId ?? row?.id, wantsOpen: false });
  }
  const chosenId = chosen.group === group ? chosen.id : row?.id;
  const rowId = row?.id ?? 0;
  const messages = useQuery({
    queryKey: keys.conversation(rowId),
    queryFn: () => queryConversation(rowId),
    enabled: isWanted && row !== undefined,
    meta: { group },
    // What was read for another row of the same conversation, but not another conversation.
    placeholderData: (before, query) => (query?.meta?.group === group ? before : undefined),
  }).data;
  const single = row ? [row] : [];
  const isRead = !isWanted || messages !== undefined;
  const known = isWanted && messages && messages.length > 0 ? messages : single;
  const last = useRef<{ group: string | null; place: number; shown: MessageRow | undefined }>({
    group,
    place: 0,
    shown: undefined,
  });
  // Another program can delete the open message. It stays until the user goes on: another one must
  // not take its place and be marked as read.
  const { shown: before } = last.current;
  const kept =
    isRead &&
    last.current.group === group &&
    before?.id === chosenId &&
    chosen.leftId !== chosenId &&
    !known.some(({ id }) => id === chosenId)
      ? before
      : undefined;
  // Others may have come or gone as well, so its place is by its date, which is their order.
  const older = kept ? known.findIndex((message) => isOlder(message, kept)) : -1;
  const all = kept ? known.toSpliced(older === -1 ? known.length : older, 0, kept) : known;
  if (chosen.wantsOpen && isRead && all.length < 2) {
    // There is nothing left to spread out, and the next message starts folded.
    setChosen({ ...chosen, wantsOpen: false });
  }
  // If the user has removed the open message, the one that took its place is next.
  const found = all.findIndex((message) => message.id === chosenId);
  const place =
    found !== -1
      ? found
      : Math.max(0, Math.min(last.current.group === group ? last.current.place : 0, all.length - 1));
  const taken = all[place]?.id;
  if (found === -1 && isRead && chosen.group === group && taken !== undefined) {
    // That one stays open, wherever it is when others come or go.
    setChosen({ ...chosen, id: taken });
  }
  const shown = all[place];
  useLayoutEffect(() => {
    last.current = { group, place, shown };
  }, [group, place, shown]);
  const choose = useCallback((id: number) => setChosen({ group, id, wantsOpen: false }), [group]);
  const turn = useCallback(
    () =>
      setChosen((before) =>
        before.group === group ? { ...before, wantsOpen: !before.wantsOpen } : before,
      ),
    [group],
  );
  const leave = useCallback((id: number) => setChosen((before) => ({ ...before, leftId: id })), []);
  return {
    group,
    all,
    /** Whether `all` are all there are. */
    isRead,
    /** How many there are. The list knows that before they have been read. */
    size: !isRead && row ? row.threadSize : all.length,
    place,
    shown,
    /** Whether another program has deleted `shown`, or moved it out of the conversation. */
    isKept: kept !== undefined,
    isOpen: chosen.group === group && chosen.wantsOpen && isRead && all.length > 1,
    /** Shows it, with the others behind it. */
    choose,
    /** Spreads them out or folds them up, or does so once they have been read. */
    turn,
    /** Says that the user has removed this message. */
    leave,
  };
}

/** What several rows have in common: that something can be done with all of them. */
function Several({
  count,
  areConversations,
  from,
  onMark,
  onRemove,
}: {
  count: number;
  areConversations: boolean;
  from: From;
  onMark: (mark: Mark, value: boolean) => void;
  onRemove: (removal: Removal) => void;
}) {
  const { t, locale } = useI18n();
  const sheet = "on-card absolute inset-x-0 bottom-0 rounded-card bg-background shadow-lift";
  // As the messages of a conversation are.
  const back = foldedBack(3);
  const behind = [2, 1].map((deep) => foldedAt(back, deep));
  return (
    <div className="absolute inset-0 isolate">
      {/* Sheets that lie behind the one in front, as those of a conversation do. */}
      {behind.map(({ y, s }) => (
        <div
          key={y}
          aria-hidden
          className={cn(sheet, "origin-top")}
          style={{ top: y, transform: `scale(${s})` }}
        />
      ))}
      <div className={cn(sheet, "flex flex-col overflow-y-auto")} style={{ top: back }}>
        <div className="m-auto space-y-4 p-5 text-center">
          <p
            className="mx-auto w-fit rounded-full px-3 py-1 text-[19px] leading-[1.35] font-semibold"
            data-pane-focus=""
            tabIndex={-1}
          >
            {t(areConversations ? "reader.manyConversations" : "reader.manySelected", {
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
              <Button key={label} variant="outline" size="sm" onClick={() => onMark(mark, value)}>
                {t(label)}
              </Button>
            ))}
          </div>
          <div className="flex flex-wrap justify-center gap-2">
            {removals(from).map(({ removal, label, Icon }) => (
              <Button key={removal} variant="outline" size="sm" onClick={() => onRemove(removal)}>
                <Icon aria-hidden />
                {t(label)}
              </Button>
            ))}
          </div>
        </div>
      </div>
    </div>
  );
}

/**
 * As the pane gets narrower, the buttons get smaller first and then these go, so that they
 * never reach the buttons of the window.
 */
const HIDDEN_BELOW = {
  484: "@max-[484px]/reader:hidden",
  452: "@max-[452px]/reader:hidden",
} as const;

/**
 * Printing is for the message that is shown. Until its text is here the button only waits, so
 * that it keeps the focus.
 */
function PrintButton({ messageId, onClick }: { messageId: number; onClick: () => void }) {
  const { t } = useI18n();
  // The card reads it. This only looks at the result.
  const { data } = useQuery({
    queryKey: keys.message(messageId),
    queryFn: () => queryMessage(messageId),
    enabled: false,
  });
  return (
    <BarButton
      label={t("print.title")}
      shortcut={printKey()}
      isWaiting={data?.kind !== "ready"}
      hidesBelow={452}
      onClick={onClick}
    >
      <Printer />
    </BarButton>
  );
}

const withKey = (label: string, shortcut: string | undefined) =>
  shortcut === undefined ? label : `${label} (${shortcut})`;

/** The first button of the bar. In a narrow pane, there is only room for its icon. */
function MainButton({
  label,
  shortcut,
  Icon,
  onClick,
}: {
  label: string;
  shortcut?: string;
  Icon: LucideIcon;
  onClick: () => void;
}) {
  return (
    <Button
      variant="soft"
      className="@max-[580px]/reader:size-7.5 @max-[580px]/reader:px-0"
      aria-label={label}
      aria-keyshortcuts={shortcut}
      title={withKey(label, shortcut)}
      onClick={onClick}
    >
      <Icon aria-hidden />
      <span className="@max-[580px]/reader:hidden">{label}</span>
    </Button>
  );
}

function BarButton({
  label,
  shortcut,
  hidesBelow,
  isWaiting = false,
  onClick,
  children,
}: {
  label: string;
  shortcut?: string | undefined;
  /** The minimum width of the pane for it. It is also in the menu of the card. */
  hidesBelow?: keyof typeof HIDDEN_BELOW | undefined;
  /** It does nothing yet, but can have the focus. */
  isWaiting?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      variant="ghost"
      size="icon"
      className={cn(
        "@max-[580px]/reader:size-7.5",
        hidesBelow !== undefined && HIDDEN_BELOW[hidesBelow],
        isWaiting && "opacity-50 hover:bg-transparent active:scale-100",
      )}
      aria-label={label}
      aria-keyshortcuts={shortcut && ariaKey(shortcut)}
      aria-disabled={isWaiting || undefined}
      title={withKey(label, shortcut)}
      onClick={isWaiting ? undefined : onClick}
    >
      {children}
    </Button>
  );
}
