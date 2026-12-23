// The messages of a conversation, to switch between. They are not shown below each other, because the
// frame of a message cannot tell how tall it is: it must not run scripts.
import { useEffect, useRef } from "react";

import type { MessageRow } from "@/bindings/MessageRow";
import { DraftMark } from "@/components/draft-mark";
import { personName, shortDate } from "@/format";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

export function ConversationList({
  messages,
  shownId,
  onChoose,
}: {
  /** The newest one first. */
  messages: readonly MessageRow[];
  shownId: number;
  onChoose: (messageId: number) => void;
}) {
  const { t, locale } = useI18n();
  const current = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    // Newer browsers return a promise, which React must not take for a cleanup function.
    void current.current?.scrollIntoView?.({ block: "nearest" });
  }, [shownId]);
  return (
    <section
      data-reader=""
      aria-label={t("reader.conversation")}
      className="on-card mb-2 flex max-h-[35%] shrink-0 flex-col rounded-card bg-list"
    >
      <h2 className="shrink-0 px-5 pt-2 pb-1 text-xs text-muted-foreground">
        {t("reader.inConversation", { count: messages.length.toLocaleString(locale) })}
      </h2>
      <ol className="relative min-h-0 overflow-y-auto px-2 pb-2">
        {messages.map((message) => (
          <li key={message.id}>
            <button
              ref={message.id === shownId ? current : undefined}
              type="button"
              aria-current={message.id === shownId ? "true" : undefined}
              className={cn(
                "flex h-7 w-full items-center gap-2 rounded-full px-3 text-left -outline-offset-2",
                message.id === shownId ? "bg-selected" : "hover:bg-accent",
                !message.seen && "font-semibold",
              )}
              onClick={() => onChoose(message.id)}
            >
              <span
                aria-hidden
                className={cn(
                  "size-2 shrink-0 rounded-full",
                  !message.seen && "bg-linear-to-b from-unread-from to-unread-to",
                )}
              />
              {!message.seen && <span className="sr-only">{t("list.unread")}</span>}
              <span className="w-40 shrink-0 truncate @max-[500px]/reader:w-24">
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
  );
}
