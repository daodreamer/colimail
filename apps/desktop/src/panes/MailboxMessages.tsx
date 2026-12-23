// The messages of a folder, or of all inboxes, in the middle pane.
import { useCallback, useState, type Ref } from "react";

import { queryMessageIds } from "@/api";
import type { Mailbox } from "@/bindings/Mailbox";
import { useI18n } from "@/i18n";
import { useMailboxRows } from "@/message-rows";

import { MessageList, type ListHandle, type ListState, type MarkRows } from "./MessageList";

/** Give it a `key` for each mailbox and kind of rows, so that another one starts at the top. */
export function MailboxMessages({
  mailbox,
  conversations,
  accountNames,
  handle,
  onChange,
  onMark,
  onEdit,
}: {
  mailbox: Mailbox;
  conversations: boolean;
  accountNames?: ReadonlyMap<number, string>;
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
  return (
    <MessageList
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
