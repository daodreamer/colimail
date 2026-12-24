// Whom a message is for: a line of names in the header of its card, and everybody with their addresses
// once that is opened.
import { ChevronDown } from "lucide-react";
import { useId, useState } from "react";

import type { MessageRow } from "@/bindings/MessageRow";
import type { Person } from "@/bindings/Person";
import type { RecipientsView } from "@/bindings/RecipientsView";
import { Button } from "@/components/ui/button";
import { personFull } from "@/format";
import { useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { someNames } from "@/message-people";

/** How many people of a kind are listed until the user asks for all. */
const LISTED = 50;
/** As many as Rust gives for a row, so that the line stays the same when the message has been read. */
const NAMED = 3;

export function MessagePeople({
  row,
  recipients,
  isOpen,
  onToggle,
  id,
}: {
  row: MessageRow;
  /** Everybody, once the message is here. */
  recipients: RecipientsView | undefined;
  isOpen: boolean;
  onToggle: () => void;
  /** Of the list that it opens. */
  id: string;
}) {
  const { t, locale } = useI18n();
  const names = (people: readonly Person[], count: number) =>
    someNames(t, locale, people.slice(0, NAMED), count);
  const parts = [
    row.toCount > 0 && t("people.to", { names: names(row.to, row.toCount) }),
    row.ccCount > 0 && t("people.cc", { names: names(row.cc, row.ccCount) }),
    recipients &&
      recipients.bcc.length > 0 &&
      t("people.bcc", { names: names(recipients.bcc, recipients.bcc.length) }),
  ].filter((part) => part !== false && part !== undefined);
  return (
    <button
      type="button"
      aria-expanded={isOpen}
      aria-controls={id}
      title={t(isOpen ? "people.hide" : "people.show")}
      className="-ml-2 flex h-6 max-w-full items-center gap-1 rounded-full px-2 text-left text-xs text-muted-foreground hover:bg-accent"
      onClick={onToggle}
    >
      {parts.length === 0 ? (
        <span className="truncate">{t("people.none")}</span>
      ) : (
        parts.map((part, index) => (
          // The names give way, but every kind of recipient stays in sight.
          <span key={index} className="min-w-12 truncate not-last-of-type:mr-2">
            {part}
          </span>
        ))
      )}
      <ChevronDown
        aria-hidden
        className={cn(
          "size-3.5 shrink-0 transition-[rotate] duration-200 motion-reduce:transition-none",
          isOpen && "rotate-180",
        )}
      />
    </button>
  );
}

/** Everybody that the message names. */
export function PeopleList({
  row,
  recipients,
  id,
}: {
  row: MessageRow;
  recipients: RecipientsView | undefined;
  id: string;
}) {
  const kinds: { label: MessageKey; people: readonly Person[] }[] = [
    { label: "reader.from", people: row.from },
    { label: "compose.to", people: recipients?.to ?? row.to },
    { label: "compose.cc", people: recipients?.cc ?? row.cc },
    { label: "compose.bcc", people: recipients?.bcc ?? [] },
  ];
  const { t } = useI18n();
  return (
    <dl
      id={id}
      // It never pushes the text of the message out of the card.
      className="relative mx-5 mb-3 grid max-h-40 shrink-0 grid-cols-[auto_1fr] gap-x-4 gap-y-1 overflow-y-auto text-[13px]"
    >
      {kinds.map(
        ({ label, people }) =>
          people.length > 0 && (
            <div key={label} className="contents">
              <dt className="text-muted-foreground">{t(label)}</dt>
              <dd className="min-w-0 break-words">
                <Everybody people={people} />
              </dd>
            </div>
          ),
      )}
    </dl>
  );
}

function Everybody({ people }: { people: readonly Person[] }) {
  const { t, locale } = useI18n();
  const [showsAll, setShowsAll] = useState(false);
  const listId = useId();
  const listed = showsAll ? people : people.slice(0, LISTED);
  return (
    <>
      {/* As text that can be copied into another message. */}
      <span id={listId} tabIndex={-1} className="outline-transparent">
        {listed.map(personFull).join(", ")}
      </span>
      {listed.length < people.length && (
        <Button
          variant="outline"
          size="sm"
          className="ml-2"
          onClick={() => {
            setShowsAll(true);
            // The button is about to go.
            document.getElementById(listId)?.focus({ preventScroll: true });
          }}
        >
          {t("people.all", { count: people.length.toLocaleString(locale) })}
        </Button>
      )}
    </>
  );
}
