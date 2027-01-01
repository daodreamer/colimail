// The messages that wait for the time that the user has chosen, or have missed it, in place of the
// list.
import { useQueryClient } from "@tanstack/react-query";
import { CalendarClock } from "lucide-react";
import { useRef, useState } from "react";

import type { AccountView } from "@/bindings/AccountView";
import { ErrorText } from "@/components/dialog";
import { ProblemIcon } from "@/components/notices";
import { ScheduledActions } from "@/components/schedule";
import { errorMessage, useI18n } from "@/i18n";
import { isMissed, scheduledOf, useOutbox, type Scheduled } from "@/outbox";
import { keys } from "@/queries";
import { useSendTime } from "@/send-time";
import { useKeptFocus } from "@/shortcuts";

import { Empty } from "./Empty";

export function ScheduledMessages({ accounts }: { accounts: readonly AccountView[] }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const entries = scheduledOf(useOutbox());
  const [error, setError] = useState<unknown>(null);
  const isBusy = useRef(false);
  const area = useRef<HTMLDivElement>(null);
  // Not to the next button, which Enter could trigger by accident.
  useKeptFocus("[data-scheduled]", () => area.current?.focus());
  const run = (action: () => Promise<void>) => {
    if (isBusy.current) {
      return;
    }
    isBusy.current = true;
    setError(null);
    void action()
      .catch(setError)
      // Until then, the list still shows what has just changed.
      .then(() => client.invalidateQueries({ queryKey: keys.outbox }))
      .finally(() => (isBusy.current = false));
  };
  return (
    <div
      ref={area}
      data-scheduled=""
      role="group"
      aria-label={t("scheduled.name")}
      tabIndex={-1}
      className="relative flex min-h-0 flex-1 flex-col overflow-y-auto rounded-card px-5.5 pb-3 -outline-offset-2"
    >
      <h2 className="pt-1 font-semibold">{t("scheduled.name")}</h2>
      <p className="text-xs text-muted-foreground">{t("schedule.hint")}</p>
      {error !== null && (
        <div className="pt-2">
          <ErrorText>{errorMessage(t, error)}</ErrorText>
        </div>
      )}
      {entries.length === 0 ? (
        <Empty icon={CalendarClock}>
          <p>{t("scheduled.empty")}</p>
        </Empty>
      ) : (
        <ul className="divide-y">
          {entries.map((entry) => (
            <Item
              key={entry.id}
              entry={entry}
              // Which one it is matters only if there are several.
              from={
                accounts.length > 1
                  ? accounts.find(({ id }) => id === entry.accountId)?.email
                  : undefined
              }
              run={run}
            />
          ))}
        </ul>
      )}
    </div>
  );
}

function Item({
  entry,
  from,
  run,
}: {
  entry: Scheduled;
  from: string | undefined;
  run: (action: () => Promise<void>) => void;
}) {
  const { t } = useI18n();
  const time = useSendTime()(entry.sendAt);
  const to = entry.recipients.join(", ");
  return (
    <li data-state={entry.state} className="py-3">
      {isMissed(entry) ? (
        <div className="flex gap-2 text-destructive">
          <ProblemIcon />
          <p className="min-w-0 flex-1">{t("outbox.missed", { time })}</p>
        </div>
      ) : (
        <p className="font-semibold tabular-nums">{time}</p>
      )}
      <p className="truncate">{entry.subject.trim() || t("list.noSubject")}</p>
      <p className="truncate text-xs text-muted-foreground" title={to}>
        {to}
      </p>
      {from !== undefined && (
        <p className="truncate text-xs text-muted-foreground" title={from}>
          {t("compose.from")} {from}
        </p>
      )}
      <div className="flex flex-wrap gap-1.5 pt-2">
        <ScheduledActions entry={entry} run={run} />
      </div>
    </li>
  );
}
