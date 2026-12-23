// What the main window shows if Rust could not open the data at the start.
import { TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { actionRequestQuit, actionRestart } from "@/api";
import type { StartProblem } from "@/bindings/StartProblem";
import { ExportLogs } from "@/components/export-logs";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

export function StartFailed({ problem }: { problem: StartProblem }) {
  const { t } = useI18n();
  const [error, setError] = useState<unknown>(null);
  const retry = useRef<HTMLButtonElement>(null);
  useEffect(() => retry.current?.focus(), []);
  return (
    <main className="flex h-full overflow-y-auto p-6">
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
      </div>
    </main>
  );
}
