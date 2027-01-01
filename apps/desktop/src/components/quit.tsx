// Asks before the application ends while messages were not sent yet, or should be sent soon.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { actionQuit, actionStay, queryQuitting } from "@/api";
import { Actions, Dialog, useFocusBack } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { useOutbox } from "@/outbox";
import { keys } from "@/queries";

/** Messages that wait for a later time are not mentioned. */
const SOON_SECONDS = 24 * 60 * 60;

/** Sent when the question has come up or is gone. */
export const QUIT_EVENT = "quit";

export function QuitQuestion() {
  const { t } = useI18n();
  const client = useQueryClient();
  const [isEnding, setEnding] = useState(false);
  useFocusBack(isEnding);
  /** The answer counts at once, but the dialog is still there while it fades. */
  const [isLeaving, setLeaving] = useState(false);
  /** Another question gets another dialog. */
  const [round, setRound] = useState(0);
  const isAsked = useQuery({ queryKey: keys.quitting, queryFn: queryQuitting }).data === true;
  const outbox = useOutbox();
  useEffect(() => {
    const refresh = () => void client.invalidateQueries({ queryKey: keys.quitting });
    const unlisten = listen(QUIT_EVENT, refresh);
    // The window says so itself if it cannot listen.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [client]);
  if (!isAsked && !isLeaving) {
    return null;
  }
  const count = outbox.filter(({ state }) => state === "queued" || state === "sending").length;
  const soon = Date.now() / 1000 + SOON_SECONDS;
  const scheduled = outbox.filter(
    ({ state, sendAt }) => state === "scheduled" && sendAt !== null && sendAt <= soon,
  ).length;
  const stay = () => {
    setLeaving(true);
    // Until the event comes. If it is asked again, that is another question.
    client.setQueryData(keys.quitting, false);
    actionStay().catch(() => void client.invalidateQueries({ queryKey: keys.quitting }));
  };
  const onClose = () => {
    setLeaving(false);
    setRound((before) => before + 1);
  };
  return (
    <Dialog key={round} title={t("quit.title")} onLeave={stay} onClose={onClose}>
      {(close) => (
        <>
          {count > 0 && <p>{t("quit.text", { count })}</p>}
          {scheduled > 0 && (
            <p>
              {t(scheduled === 1 ? "quit.scheduledOne" : "quit.scheduled", { count: scheduled })}
            </p>
          )}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("quit.stay")}
            </Button>
            <Button
              variant="destructive"
              disabled={isEnding}
              onClick={() => {
                setEnding(true);
                void actionQuit().catch(() => setEnding(false));
              }}
            >
              {t(isEnding ? "quit.ending" : "quit.confirm")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}
