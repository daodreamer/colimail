// The messages of a folder, or of all inboxes, in the middle pane.
import { useCallback, useState, type Ref } from "react";

import { queryMessageIds } from "@/api";
import type { Mailbox } from "@/bindings/Mailbox";
import { useI18n } from "@/i18n";
import { useMailboxRows } from "@/message-rows";

import { MessageList, type ListHandle, type ListState } from "./MessageList";

/** Give it a `key` for each mailbox, so that another one starts at the top. */
export function MailboxMessages({
  mailbox,
  accountNames,
  handle,
  onChange,
}: {
  mailbox: Mailbox;
  accountNames?: ReadonlyMap<number, string>;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
}) {
  const { t } = useI18n();
  const [pages, setPages] = useState<readonly number[]>([0]);
  const data = useMailboxRows(mailbox, pages);
  const readIds = useCallback(
    (offset: number, limit: number) => queryMessageIds(mailbox, offset, limit),
    [mailbox],
  );
  return (
    <MessageList
      data={data}
      onShowPages={setPages}
      readIds={readIds}
      emptyText={t("list.empty")}
      accountNames={accountNames}
      handle={handle}
      onChange={onChange}
    />
  );
}
