// Messages that were not sent yet, or where the user has to decide something. Messages that are sent
// without a problem are gone before anybody could read this, so those only show after a while.
import { useQuery } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import {
  actionConfirmSent,
  actionDismissCopy,
  actionEditUnsent,
  actionRetrySending,
  queryOutbox,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { OutboxEntry } from "@/bindings/OutboxEntry";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n, type Translate } from "@/i18n";
import { keys } from "@/queries";

/** After this time, sending takes longer than usual. */
export const USUAL_MS = 3000;

/** Whether there is nothing to say about it but that it is on its way. */
const isUsual = ({ state, code }: OutboxEntry) =>
  state === "sending" || (state === "queued" && code === null);

function describe(t: Translate, entry: OutboxEntry): string {
  const reason = entry.code === null ? "" : errorMessage(t, entry.code);
  switch (entry.state) {
    case "sending":
      return t("outbox.sending");
    case "queued":
      if (entry.code === null) {
        return t("outbox.queued");
      }
      return entry.code === "login_required"
        ? t(entry.mayHaveArrived ? "outbox.needsLoginAgain" : "outbox.needsLogin")
        : t(entry.mayHaveArrived ? "outbox.waitingAgain" : "outbox.waiting", { reason });
    case "failed":
      return t(entry.mayHaveArrived ? "outbox.failedAgain" : "outbox.failed", { reason });
    case "unknown":
      return t(
        !entry.savesItself
          ? "outbox.unknown"
          : entry.wasSearched
            ? "outbox.notFound"
            : "outbox.searching",
      );
    case "uncopied":
      return t("outbox.uncopied", { reason });
  }
}

export function Outbox({ accounts }: { accounts: readonly AccountView[] }) {
  const { t } = useI18n();
  const entries = useQuery({ queryKey: keys.outbox, queryFn: queryOutbox }).data ?? [];
  const hasUsual = entries.some(isUsual);
  const [isSlow, setSlow] = useState(false);
  useEffect(() => {
    if (!hasUsual) {
      setSlow(false);
      return;
    }
    const timer = setTimeout(() => setSlow(true), USUAL_MS);
    return () => clearTimeout(timer);
  }, [hasUsual]);
  const [error, setError] = useState<unknown>(null);
  const shown = entries.filter((entry) => isSlow || !isUsual(entry));
  if (shown.length === 0) {
    return null;
  }
  const run = (action: Promise<void>) => {
    setError(null);
    action.catch(setError);
  };
  return (
    <section
      aria-label={t("outbox.label")}
      className="relative max-h-56 shrink-0 overflow-y-auto border-b bg-muted text-sm"
    >
      <h2 className="px-4 pt-1.5 font-semibold">{t("outbox.label")}</h2>
      {error !== null && (
        <p role="alert" className="px-4 py-1 text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
      <ul>
        {shown.map((entry) => (
          <Item
            key={entry.id}
            entry={entry}
            email={accounts.find(({ id }) => id === entry.accountId)?.email ?? ""}
            run={run}
          />
        ))}
      </ul>
    </section>
  );
}

function Item({
  entry,
  email,
  run,
}: {
  entry: OutboxEntry;
  email: string;
  run: (action: Promise<void>) => void;
}) {
  const { t } = useI18n();
  /** The user wants to send it again although it may have arrived. */
  const [isRepeating, setRepeating] = useState(false);
  const { id, state } = entry;
  /** Whether the user has to be warned, and can know better. */
  const isUncertain = state === "unknown" || (state === "failed" && entry.mayHaveArrived);
  const isProblem = state === "failed" || state === "unknown" || state === "uncopied";
  const edit = (
    <Button variant="outline" size="sm" onClick={() => run(actionEditUnsent(id))}>
      {t(state === "queued" ? "outbox.takeBack" : "outbox.edit")}
    </Button>
  );
  return (
    <li data-state={state} className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-1.5">
      <div className="min-w-60 flex-1">
        <p className="truncate">
          {entry.subject.trim() || t("list.noSubject")}
          <span className="ml-2 text-muted-foreground">
            {t("outbox.route", { from: email, to: entry.recipients.join(", ") })}
          </span>
        </p>
        <p
          role={isProblem ? "alert" : "status"}
          className={isProblem ? "text-destructive" : "text-muted-foreground"}
        >
          {isRepeating ? t("outbox.repeatHint") : describe(t, entry)}
        </p>
        {entry.rejected.map(({ address, serverText }) => (
          <p key={address} className="break-words">
            {t("outbox.rejected", { address, text: serverText })}
          </p>
        ))}
        {entry.serverText && (
          <p className="break-words text-muted-foreground">
            {t("outbox.serverSays", { text: entry.serverText })}
          </p>
        )}
      </div>
      <div className="flex shrink-0 gap-2">
        {isRepeating ? (
          <>
            <Button variant="outline" size="sm" onClick={() => setRepeating(false)}>
              {t("outbox.repeatCancel")}
            </Button>
            <Button
              variant="destructive"
              size="sm"
              onClick={() => {
                setRepeating(false);
                run(actionRetrySending(id));
              }}
            >
              {t("outbox.repeatConfirm")}
            </Button>
          </>
        ) : (
          <>
            {isUncertain && (
              <>
                <Button variant="outline" size="sm" onClick={() => setRepeating(true)}>
                  {t("outbox.repeat")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => run(actionConfirmSent(id))}>
                  {t("outbox.confirmSent")}
                </Button>
              </>
            )}
            {((state === "failed" && !isUncertain) || (state === "queued" && entry.code !== null)) && (
              <Button variant="outline" size="sm" onClick={() => run(actionRetrySending(id))}>
                {t("outbox.retry")}
              </Button>
            )}
            {(state === "queued" || state === "failed" || state === "unknown") && edit}
            {state === "uncopied" && (
              <>
                <Button variant="outline" size="sm" onClick={() => run(actionRetrySending(id))}>
                  {t("outbox.retryCopy")}
                </Button>
                <Button variant="ghost" size="sm" onClick={() => run(actionDismissCopy(id))}>
                  {t("failure.dismiss")}
                </Button>
              </>
            )}
          </>
        )}
      </div>
    </li>
  );
}
