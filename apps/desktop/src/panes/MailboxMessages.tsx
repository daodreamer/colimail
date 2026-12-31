// The messages of a folder, or of several inboxes, in the middle pane.
import { Inbox } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useState, type Ref } from "react";

import { queryMessageIds, queryMessages, queryMissing, queryPosition } from "@/api";
import type { Mailbox } from "@/bindings/Mailbox";
import { useI18n } from "@/i18n";
import { firstPages, useStart, type Lookup, type Remembered } from "@/list-memory";
import { useMailboxRows, useVersion } from "@/message-rows";
import { keys } from "@/queries";

import { Empty } from "./Empty";
import type { AccountLabel } from "./ListRow";
import {
  MessageList,
  type ListHandle,
  type ListState,
  type MarkRows,
  type RowCommands,
  type RowPlace,
} from "./MessageList";

/** Use its `name` as the `key` as well, so that another mailbox starts at its own position. */
export function MailboxMessages({
  name,
  mailbox,
  conversations,
  accountLabels,
  goal,
  onGoalReached,
  handle,
  onChange,
  onMark,
  onEdit,
  memory,
  isGoing,
  ...commands
}: {
  /** One for each mailbox and kind of rows. */
  name: string;
  mailbox: Mailbox;
  conversations: boolean;
  accountLabels?: ReadonlyMap<number, AccountLabel>;
  /** The message to choose. `onGoalReached` is called when that has happened, or cannot. */
  goal: number | null;
  onGoalReached: () => void;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  onEdit: (messageId: number) => void;
} & RowCommands &
  Remembered) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [place] = useState(() => memory.get(name));
  const [pages, setPages] = useState(() => firstPages(place));
  const paged = useMailboxRows(mailbox, conversations, pages);
  const readIds = useCallback(
    (offset: number, limit: number) => queryMessageIds(mailbox, conversations, offset, limit),
    [mailbox, conversations],
  );
  const version = useVersion(keys.messagesVersion(mailbox, conversations));
  const findMissing = useCallback(
    (rows: number[]) => queryMissing(mailbox, conversations, rows),
    [mailbox, conversations],
  );
  const [goalPlace, setGoalPlace] = useState<RowPlace | null>(null);
  useEffect(() => {
    if (goal === null) {
      return;
    }
    let isCurrent = true;
    const find = async () => {
      const index = await queryPosition(mailbox, conversations, goal);
      const key = index === null ? undefined : (await readIds(index, 1))[0];
      if (isCurrent && index !== null && key !== undefined) {
        setGoalPlace({ index, key });
      }
    };
    void find()
      .catch(() => {})
      .finally(() => isCurrent && onGoalReached());
    return () => {
      isCurrent = false;
    };
  }, [goal, mailbox, conversations, readIds, onGoalReached]);
  const readAgain = useCallback(
    () => void client.invalidateQueries({ queryKey: keys.messages(mailbox) }),
    [client, mailbox],
  );
  const lookup = useMemo<Lookup>(
    () => ({
      find: (messageId) => queryPosition(mailbox, conversations, messageId),
      rowAt: async (index) => (await queryMessages(mailbox, conversations, index, 1)).rows[0],
    }),
    [mailbox, conversations],
  );
  const { data, start, showPages } = useStart({
    place,
    paged,
    onShowPages: setPages,
    lookup,
    conversations,
    readsConversations: conversations,
    isGoing,
    hasGoal: goal !== null,
    isAtGoal: goalPlace !== null,
  });
  return (
    <MessageList
      goal={goalPlace}
      start={start}
      onLeave={(view) => memory.keep(name, view)}
      data={data}
      conversations={conversations}
      onShowPages={showPages}
      readIds={readIds}
      version={version}
      findMissing={findMissing}
      isGoing={isGoing}
      leaving={memory.leaving(name)}
      findRow={lookup.find}
      onReadAgain={readAgain}
      empty={<Empty icon={Inbox}>{t("list.empty")}</Empty>}
      accountLabels={accountLabels}
      handle={handle}
      onChange={onChange}
      onMark={onMark}
      onEdit={onEdit}
      {...commands}
    />
  );
}
