// Messages that are not sent yet, or that need a decision. Those that are being sent only show
// after a while, because most are gone at once.
import { useEffect, useLayoutEffect, useRef, useState } from "react";

import {
  actionConfirmSent,
  actionDismissCopy,
  actionEditUnsent,
  actionRetrySending,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { OutboxEntry } from "@/bindings/OutboxEntry";
import type { OutboxState } from "@/bindings/OutboxState";
import { Notice, ProblemIcon } from "@/components/notices";
import { ScheduledActions } from "@/components/schedule";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n, type Translate } from "@/i18n";
import { isMissed, useOutbox, type Scheduled } from "@/outbox";
import { useSendTime } from "@/send-time";

/** Those that wait for their time are fine, so they are not shown here. */
type Entry = OutboxEntry & { state: Exclude<OutboxState, "scheduled"> };

const isEntry = (entry: OutboxEntry): entry is Entry => entry.state !== "scheduled";

/** After this time, sending takes longer than usual. */
export const USUAL_MS = 3000;

/** Whether there is nothing to say about it but that it is on its way. */
const isUsual = ({ state, code }: Entry) =>
  state === "sending" || (state === "queued" && code === null);

function describe(t: Translate, entry: Entry): string {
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

export function Outbox({
  accounts,
  hidesMissed = false,
}: {
  accounts: readonly AccountView[];
  /** Whether those that have missed their time are shown somewhere else. */
  hidesMissed?: boolean;
}) {
  const { t } = useI18n();
  const entries = useOutbox()
    .filter(isEntry)
    .filter((entry) => !(hidesMissed && isMissed(entry)));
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
    <Notice>
      <section aria-label={t("outbox.label")}>
        <h2 className="pt-1 font-semibold">{t("outbox.label")}</h2>
        {error !== null && (
          <div className="flex gap-2 py-1">
            <ProblemIcon />
            <p role="alert" className="min-w-0 flex-1 text-destructive">
              {errorMessage(t, error)}
            </p>
          </div>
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
    </Notice>
  );
}

function Missed({ entry }: { entry: Scheduled }) {
  const { t } = useI18n();
  return t("outbox.missed", { time: useSendTime()(entry.sendAt) });
}

function Item({
  entry,
  email,
  run,
}: {
  entry: Entry;
  email: string;
  run: (action: Promise<void>) => void;
}) {
  const { t } = useI18n();
  /** The user wants to send it again although it may have arrived. */
  const [isRepeating, setRepeating] = useState(false);
  // The focus goes to the harmless button that takes the place of the last one.
  const first = useRef<HTMLButtonElement>(null);
  const wasRepeating = useRef(false);
  useLayoutEffect(() => {
    if (wasRepeating.current !== isRepeating) {
      wasRepeating.current = isRepeating;
      first.current?.focus();
    }
  }, [isRepeating]);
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
    <li data-state={state} className="flex flex-wrap items-center gap-x-4 gap-y-1 py-1">
      <div className="flex min-w-60 flex-1 gap-2">
        {isProblem && <ProblemIcon />}
        <div className="min-w-0 flex-1">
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
            {isRepeating ? (
              t("outbox.repeatHint")
            ) : isMissed(entry) ? (
              <Missed entry={entry} />
            ) : (
              describe(t, entry)
            )}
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
      </div>
      <div className="flex shrink-0 gap-2">
        {isRepeating ? (
          <>
            <Button ref={first} variant="outline" size="sm" onClick={() => setRepeating(false)}>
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
        ) : isMissed(entry) ? (
          <ScheduledActions entry={entry} run={(action) => run(action())} />
        ) : (
          <>
            {isUncertain && (
              <>
                <Button ref={first} variant="outline" size="sm" onClick={() => setRepeating(true)}>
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
