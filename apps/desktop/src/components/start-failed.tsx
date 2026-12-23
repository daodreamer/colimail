// What the main window shows if Rust could not open the data at the start.
import { TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { actionRequestQuit, actionRestart } from "@/api";
import type { StartProblem } from "@/bindings/StartProblem";
import { ExportLogs } from "@/components/export-logs";
import { Button } from "@/components/ui/button";
import { TopBar } from "@/components/window-chrome";
import { UpdateCheck, useUpdate } from "@/components/updates";
import { errorMessage, useI18n } from "@/i18n";

export function StartFailed({ problem }: { problem: StartProblem }) {
  const { t } = useI18n();
  const canUpdate = useUpdate().kind !== "unsupported";
  const [error, setError] = useState<unknown>(null);
  const retry = useRef<HTMLButtonElement>(null);
  useEffect(() => retry.current?.focus(), []);
  return (
    <div className="flex h-full flex-col">
      <TopBar />
      <main className="relative flex min-h-0 flex-1 overflow-y-auto p-6">
        <div className="m-auto w-[28rem] max-w-full space-y-4">
          <div className="space-y-3 text-center">
            <TriangleAlert className="mx-auto size-8 text-muted-foreground" aria-hidden />
            <h1 className="text-lg font-semibold">{t("start.title")}</h1>
          </div>
          <p role="alert">{errorMessage(t, problem.code)}</p>
          <div className="space-y-1 text-muted-foreground">
            <p>{t("start.kept")}</p>
            <p className="break-all select-text">{problem.dataDir}</p>
          </div>
          {error !== null && (
            <p role="alert" className="text-destructive">
              {errorMessage(t, error)}
            </p>
          )}
          <div className="flex flex-wrap justify-center gap-2">
            <Button
              ref={retry}
              onClick={() => {
                setError(null);
                actionRestart().catch(setError);
              }}
            >
              {t("start.retry")}
            </Button>
            <ExportLogs variant="outline" />
            <Button variant="outline" onClick={() => void actionRequestQuit().catch(() => {})}>
              {t("settings.quit")}
            </Button>
          </div>
          {/* A newer version may be what helps, and it does not look for one by itself now. */}
          {canUpdate && (
            <section aria-label={t("update.title")} className="border-t pt-4">
              <UpdateCheck />
            </section>
          )}
        </div>
      </main>
    </div>
  );
}
