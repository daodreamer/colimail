// The messages of a folder, or of all inboxes, in the middle pane.
import { useCallback, useEffect, useState, type Ref } from "react";

import { queryMessageIds, queryPosition } from "@/api";
import type { Mailbox } from "@/bindings/Mailbox";
import { useI18n } from "@/i18n";
import { useMailboxRows } from "@/message-rows";

import {
  MessageList,
  type ListHandle,
  type ListState,
  type MarkRows,
  type RowPlace,
} from "./MessageList";

/** Give it a `key` for each mailbox and kind of rows, so that another one starts at the top. */
export function MailboxMessages({
  mailbox,
  conversations,
  accountNames,
  goal,
  onGoalReached,
  handle,
  onChange,
  onMark,
  onEdit,
}: {
  mailbox: Mailbox;
  conversations: boolean;
  accountNames?: ReadonlyMap<number, string>;
  /** The message to choose. `onGoalReached` is called when that has happened, or cannot. */
  goal: number | null;
  onGoalReached: () => void;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  onEdit: (messageId: number) => void;
}) {
  const { t } = useI18n();
  const [pages, setPages] = useState<readonly number[]>([0]);
  const data = useMailboxRows(mailbox, conversations, pages);
  const readIds = useCallback(
    (offset: number, limit: number) => queryMessageIds(mailbox, conversations, offset, limit),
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
  return (
    <MessageList
      goal={goalPlace}
      data={data}
      conversations={conversations}
      onShowPages={setPages}
      readIds={readIds}
      emptyText={t("list.empty")}
      accountNames={accountNames}
      handle={handle}
      onChange={onChange}
      onMark={onMark}
      onEdit={onEdit}
    />
  );
}
