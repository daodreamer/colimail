// What the main window shows until the master password was entered. It knows nothing about the
// accounts, because Rust does not either.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { LockKeyhole } from "lucide-react";
import { useEffect, useId, useState, type ReactNode } from "react";

import { actionRequestQuit, actionStartOver, actionUnlock, queryStartProblem } from "@/api";
import { Actions } from "@/components/account-form";
import { Dialog } from "@/components/dialog";
import { ExportLogs } from "@/components/export-logs";
import { PasswordForm, useProtection } from "@/components/master-password";
import { StartFailed } from "@/components/start-failed";
import { Button } from "@/components/ui/button";
import { TopBar } from "@/components/window-chrome";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";

/** Sent when the data was opened (`src-tauri/src/gate.rs`). */
export const OPENED_EVENT = "opened";

/** Shows the children once the data is open, or why it cannot be opened. */
export function Gate({ children }: { children: ReactNode }) {
  // It does not change until the application is started again.
  const problem = useQuery({
    queryKey: ["start-problem"],
    queryFn: queryStartProblem,
    staleTime: Number.POSITIVE_INFINITY,
  });
  if (problem.isPending) {
    return <Waiting />;
  }
  return problem.data ? <StartFailed problem={problem.data} /> : <Locked>{children}</Locked>;
}

/** Looks like the window before there was a page, so that nothing flashes. */
function Waiting() {
  return (
    <div className="h-full bg-ground">
      <TopBar />
    </div>
  );
}

function Locked({ children }: { children: ReactNode }) {
  const client = useQueryClient();
  const { data, isPending } = useProtection();
  useEffect(() => {
    // An earlier window may have sent the password.
    const refresh = () => void client.invalidateQueries({ queryKey: keys.protection });
    const unlisten = listen(OPENED_EVENT, refresh);
    // The window says so itself if it cannot listen.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [client]);
  if (isPending) {
    return <Waiting />;
  }
  return data?.locked ? <LockScreen /> : children;
}

function LockScreen() {
  const { t } = useI18n();
  const client = useQueryClient();
  const [isForgotten, setForgotten] = useState(false);
  const [isStartingOver, setStartingOver] = useState(false);
  const forgottenId = useId();
  const refresh = () => void client.invalidateQueries({ queryKey: keys.protection });
  return (
    <div className="flex h-full flex-col">
      <TopBar />
      <main className="relative flex min-h-0 flex-1 overflow-y-auto p-6">
        <div className="m-auto w-80 max-w-full space-y-4">
          <div className="space-y-1 text-center">
            <LockKeyhole className="mx-auto mb-3 size-8 text-muted-foreground" aria-hidden />
            <h1 className="text-lg font-semibold">{t("lock.title")}</h1>
            <p className="text-muted-foreground">{t("lock.text")}</p>
          </div>
          <PasswordForm
            fields={[{ label: t("lock.password") }]}
            submit={([password = ""]) => actionUnlock(password)}
            onDone={refresh}
          >
            {(isBusy) => (
              <Button type="submit" className="w-full" disabled={isBusy}>
                {t("lock.unlock")}
              </Button>
            )}
          </PasswordForm>
          {/* The text of the buttons is in line with the field above. */}
          <div className="-mx-3 flex flex-wrap justify-between">
            <Button
              variant="ghost"
              size="sm"
              aria-expanded={isForgotten}
              aria-controls={forgottenId}
              onClick={() => setForgotten(!isForgotten)}
            >
              {t("lock.forgotten")}
            </Button>
            <ExportLogs variant="ghost" size="sm" />
            <Button
              variant="ghost"
              size="sm"
              onClick={() => void actionRequestQuit().catch(() => {})}
            >
              {t("settings.quit")}
            </Button>
          </div>
          <div id={forgottenId} hidden={!isForgotten} className="space-y-3 rounded-group border p-4">
            <p>{t("lock.forgottenText")}</p>
            <p>{t("lock.startOverText")}</p>
            <Button variant="destructive" onClick={() => setStartingOver(true)}>
              {t("lock.startOver")}
            </Button>
          </div>
        </div>
        {isStartingOver && (
          <StartOver onClose={() => setStartingOver(false)} onDone={refresh} />
        )}
      </main>
    </div>
  );
}

function StartOver({ onClose, onDone }: { onClose: () => void; onDone: () => void }) {
  const { t } = useI18n();
  const id = useId();
  const [isSure, setSure] = useState(false);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  return (
    <Dialog title={t("startOver.title")} onClose={onClose}>
      {(close) => (
        <div className="space-y-3">
          <p>{t("startOver.text")}</p>
          <div className="flex gap-2">
            <input
              id={id}
              type="checkbox"
              className="mt-0.5 size-4 shrink-0 accent-primary"
              checked={isSure}
              onChange={(event) => setSure(event.target.checked)}
            />
            <label htmlFor={id}>{t("startOver.sure")}</label>
          </div>
          {error !== null && (
            <p role="alert" className="text-destructive">
              {errorMessage(t, error)}
            </p>
          )}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("confirm.cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={!isSure || isBusy}
              onClick={() => {
                setBusy(true);
                setError(null);
                actionStartOver().then(onDone, (reason: unknown) => {
                  setBusy(false);
                  setError(reason);
                });
              }}
            >
              {t("startOver.confirm")}
            </Button>
          </Actions>
        </div>
      )}
    </Dialog>
  );
}
