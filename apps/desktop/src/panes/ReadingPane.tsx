// The right pane: what can be done with the chosen message, its subject, and the message as a card
// (`MessageCard.tsx`), with what else is in its conversation.
import { useQuery } from "@tanstack/react-query";
import {
  Archive,
  FolderInput,
  Forward,
  type LucideIcon,
  Mail,
  MailOpen,
  Pencil,
  Reply,
  ReplyAll,
  Trash2,
} from "lucide-react";
import {
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type Ref,
} from "react";

import { queryConversation } from "@/api";
import bird from "@/assets/bird.png";
import type { AnswerKind } from "@/bindings/AnswerKind";
import type { Mark } from "@/bindings/Mark";
import type { MessageRow } from "@/bindings/MessageRow";
import { StarIcon } from "@/components/star-icon";
import { Button } from "@/components/ui/button";
import { DragArea } from "@/components/window-chrome";
import { useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";
import { keys } from "@/queries";
import { deleteKey, focusPane, useKeptFocus } from "@/shortcuts";

import { ConversationList } from "./ConversationList";
import { MessageCard, type CardAction } from "./MessageCard";

/** Messages that follow each other faster than this are not animated, as when J is held. */
export const FAST_MS = 150;
/** From where another message comes in, and how large it is there. */
const ENTER = { y: 44, s: 0.985 };

export type ReaderHandle = {
  /** Marks the message as read or starred, or as not if it is. */
  toggle: (mark: Mark) => void;
  /** Opens a window that answers or forwards it, unless it is a draft. */
  answer: (kind: AnswerKind) => void;
  /** Shows the next message of the conversation, which is an older one, or the one before. */
  step: (offset: 1 | -1) => void;
};

/** Changes messages by their IDs. */
export type MarkMessages = (ids: readonly number[], mark: Mark, value: boolean) => void;

/** How messages leave their folder. */
export type Removal = "archive" | "move" | "delete";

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
};

function removals(isTrash: boolean): RemovalItem[] {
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
  onEdit,
  onAnswer,
}: {
  /** The chosen row of the list. */
  row: MessageRow | undefined;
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
  /** Continues a draft in a window for writing. */
  onEdit: (messageId: number) => void;
  /** Answers or forwards a message in a window for writing. */
  onAnswer: (messageId: number, kind: AnswerKind) => void;
}) {
  const { t } = useI18n();
  const read = count > 1 ? undefined : row;
  const { all, size, place, shown, group, choose } = useConversation(
    read,
    rowsAreConversations,
    conversations,
  );
  // Once the user has said whether a message is read, that does not change by itself.
  const decided = useRef<number | null>(null);
  const toggle = (mark: Mark) => {
    if (shown) {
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
  useImperativeHandle(handle, () => ({
    toggle,
    answer,
    step: (offset) => {
      const next = all[place + offset];
      if (next) {
        choose(next.id);
      }
    },
  }));
  const card = useEntrance(shown?.id, group, index, place, () => {
    decided.current = null;
  });
  // The card with the focus is gone when another message is shown.
  const pane = useRef<HTMLDivElement>(null);
  useKeptFocus("[data-reader]", () => {
    const main = pane.current?.closest<HTMLElement>("[data-pane]");
    if (main) {
      focusPane(main);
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
              isTrash={isTrash}
              onMark={onMarkChosen}
              onRemove={onRemoveChosen}
            />
          ) : (
            <div className="m-auto p-4 text-center">
              <img src={bird} alt="" width={158} height={136} className="mx-auto mb-4 opacity-40" />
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

  // The keys are for the row in the list. If that is a conversation, so are the buttons, and what is
  // for one of its messages is in the menu of the card. The size is known before the messages are.
  const isWhole = rowsAreConversations && size > 1;
  const isChosen = rowsAreConversations || shown.id === row?.id;
  const subject = shown.subject?.trim() || t("list.noSubject");
  const unread = all.filter((message) => !message.seen).map((message) => message.id);
  const singly: CardAction[] = isWhole
    ? removals(isTrash).map(({ removal, single }) => ({
        label: t(single),
        onChoose: () => onRemoveMessage(removal, shown),
      }))
    : [];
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
          {removals(isTrash).map(({ removal, label, shortcut, Icon }) => (
            <BarButton
              key={removal}
              label={isWhole ? `${t("remove.conversation")}: ${t(label)}` : t(label)}
              // Next to the message that was found, the button is for another one than the key.
              shortcut={isChosen ? shortcut : undefined}
              onClick={() =>
                isChosen ? onRemoveChosen(removal) : onRemoveMessage(removal, shown)
              }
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
        {all.length > 1 && unread.length > 0 && (
          <Button variant="soft" size="sm" onClick={() => onMark(unread, "seen", true)}>
            {t("mark.allRead")}
          </Button>
        )}
      </div>
      {all.length > 1 && <ConversationList messages={all} shownId={shown.id} onChoose={choose} />}
      <div ref={pane} data-reader="" className="relative isolate min-h-0 flex-1">
        {/* A blank sheet under the message. The old message is gone at once, so that there is never more
            than one frame, and until the new one has come in this is what can be seen. */}
        <div aria-hidden data-sheet="" className="on-card absolute inset-0 rounded-card bg-background" />
        <MessageCard
          key={shown.id}
          card={card}
          row={shown}
          decided={decided}
          onMark={onMark}
          actions={singly}
        />
      </div>
    </>
  );
}

/** Which message of a conversation is shown. Without a conversation, that is the one in the list. */
function useConversation(
  row: MessageRow | undefined,
  rowIsConversation: boolean,
  isWanted: boolean,
) {
  // If the row stands for the conversation, a new message in it must not replace what is read.
  const group = row ? (rowIsConversation ? `c${row.threadId}` : `m${row.id}`) : null;
  const [chosen, setChosen] = useState({ group, id: row?.id });
  if (chosen.group !== group) {
    setChosen({ group, id: row?.id });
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
  const all = isWanted && messages && messages.length > 0 ? messages : single;
  // If what was read is gone, the one that took its place is next.
  const last = useRef({ group, place: 0 });
  const found = all.findIndex((message) => message.id === chosenId);
  const place =
    found !== -1
      ? found
      : Math.max(0, Math.min(last.current.group === group ? last.current.place : 0, all.length - 1));
  useLayoutEffect(() => {
    last.current = { group, place };
  }, [group, place]);
  return {
    group,
    all,
    /** How many there are. The list knows that before they have been read. */
    size: isWanted && !messages && row ? row.threadSize : all.length,
    place,
    shown: all[place],
    choose: (id: number) => setChosen({ group, id }),
  };
}

/** Lets the card of another message come in from where that is in the list. Returns its `ref`. */
function useEntrance(
  shownId: number | undefined,
  group: string | null,
  index: number | undefined,
  place: number,
  onOther: () => void,
) {
  const card = useRef<HTMLDivElement>(null);
  const last = useRef({ shownId, group, index, place, at: -FAST_MS });
  // Every time, because the same message can be somewhere else in the list, which is no reason to move.
  useLayoutEffect(() => {
    const before = last.current;
    const isOther = before.shownId !== shownId;
    const now = isOther ? performance.now() : before.at;
    last.current = { shownId, group, index, place, at: now };
    if (!isOther) {
      return;
    }
    onOther();
    if (!card.current || now - before.at < FAST_MS) {
      return;
    }
    const steps =
      before.group === group ? place - before.place : (index ?? 0) - (before.index ?? index ?? 0);
    motion.set(card.current, { y: steps < 0 ? -ENTER.y : ENTER.y, s: ENTER.s, o: 0 });
    motion.to(card.current, { y: 0, s: 1, o: 1 }, springs.enter);
  });
  return card;
}

/** What several rows have in common: that something can be done with all of them. */
function Several({
  count,
  areConversations,
  isTrash,
  onMark,
  onRemove,
}: {
  count: number;
  areConversations: boolean;
  isTrash: boolean;
  onMark: (mark: Mark, value: boolean) => void;
  onRemove: (removal: Removal) => void;
}) {
  const { t, locale } = useI18n();
  const sheet = "on-card absolute inset-x-0 bottom-0 rounded-card bg-background shadow-lift";
  return (
    <div className="absolute inset-0 isolate">
      {/* Sheets that lie behind the one in front, as those of a conversation do. */}
      <div aria-hidden className={cn(sheet, "top-0 origin-top scale-[.93]")} />
      <div aria-hidden className={cn(sheet, "top-[9px] origin-top scale-[.965]")} />
      <div className={cn(sheet, "top-[18px] flex flex-col overflow-y-auto")}>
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
            {removals(isTrash).map(({ removal, label, Icon }) => (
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
      className="@max-[500px]/reader:size-7.5 @max-[500px]/reader:px-0"
      aria-label={label}
      aria-keyshortcuts={shortcut}
      title={withKey(label, shortcut)}
      onClick={onClick}
    >
      <Icon aria-hidden />
      <span className="@max-[500px]/reader:hidden">{label}</span>
    </Button>
  );
}

function BarButton({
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
      className="@max-[500px]/reader:size-7.5"
      aria-label={label}
      aria-keyshortcuts={shortcut}
      title={withKey(label, shortcut)}
      onClick={onClick}
    >
      {children}
    </Button>
  );
}
