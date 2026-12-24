// Asks once what becomes of the drafts of version 1 (`src-tauri/src/version_one.rs`). Everything else
// of it is removed without a question.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { actionDecideOldDrafts, queryOldDrafts } from "@/api";
import type { OldDraftsView } from "@/bindings/OldDraftsView";
import { Actions, Dialog, ErrorText, useFocusBack } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";

/** Sent when Rust has found some. */
export const OLD_DRAFTS_EVENT = "old-drafts";

export function OldDraftsQuestion() {
  const client = useQueryClient();
  /** Without an answer, it is asked again when the window is opened the next time. */
  const [isDone, setDone] = useState(false);
  const drafts = useQuery({ queryKey: keys.oldDrafts, queryFn: queryOldDrafts }).data;
  useEffect(() => {
    const refresh = () => void client.invalidateQueries({ queryKey: keys.oldDrafts });
    const unlisten = listen(OLD_DRAFTS_EVENT, refresh);
    // The window says so itself if it cannot listen.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [client]);
  return drafts && !isDone ? <Question drafts={drafts} onClose={() => setDone(true)} /> : null;
}

function Question({ drafts, onClose }: { drafts: OldDraftsView; onClose: () => void }) {
  const { t } = useI18n();
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  useFocusBack(isBusy);
  const { count, directory } = drafts;
  return (
    <Dialog title={t("oldDrafts.title")} onClose={onClose}>
      {(close) => {
        const decide = (keep: boolean) => {
          setBusy(true);
          setError(null);
          actionDecideOldDrafts(keep)
            .then(close, setError)
            .finally(() => setBusy(false));
        };
        return (
          <>
            <p>{count === null ? t("oldDrafts.unreadable") : t("oldDrafts.text", { count })}</p>
            <p className="break-all text-muted-foreground select-text">{directory}</p>
            {error !== null && <ErrorText>{errorMessage(t, error)}</ErrorText>}
            <Actions>
              <Button variant="outline" disabled={isBusy} onClick={() => decide(true)}>
                {t("oldDrafts.keep")}
              </Button>
              <Button variant="destructive" disabled={isBusy} onClick={() => decide(false)}>
                {t("oldDrafts.delete")}
              </Button>
            </Actions>
          </>
        );
      }}
    </Dialog>
  );
}
