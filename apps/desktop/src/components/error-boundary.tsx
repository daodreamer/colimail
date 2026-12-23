// What a window shows if it cannot be shown because of an error. Without this, React would leave
// the window empty.
import { TriangleAlert } from "lucide-react";
import { Component, useEffect, useRef, useState, type ReactNode } from "react";

import { errorCode } from "@/api";
import { ExportLogs } from "@/components/export-logs";
import { Button } from "@/components/ui/button";
import { TopBar, WindowControls } from "@/components/window-chrome";
import { SAVE_AGAIN_MS } from "@/compose/saver";
import type { Rescue } from "@/compose/recovery";
import { errorMessage, I18nProvider, useI18n } from "@/i18n";
import { reportPageError } from "@/page-errors";
import { getSettings } from "@/settings";

/** What a window needs that would lose something. */
export type Recovery = {
  /** Called right after the error. `null` if there is nothing to save. */
  rescue: () => Rescue | null;
  /** Calls `work` when the window should close, until the returned function is called. */
  onClose: (work: () => void) => () => void;
  close: () => Promise<void>;
};

type Props = { recovery?: Recovery; children: ReactNode };
type State = {
  hasFailed: boolean;
  /** `undefined` until it is known, and "lost" if the content could not be read. */
  rescue: Rescue | null | "lost" | undefined;
};

export class ErrorBoundary extends Component<Props, State> {
  override state: State = { hasFailed: false, rescue: undefined };

  static getDerivedStateFromError(): Partial<State> {
    return { hasFailed: true };
  }

  override componentDidCatch(error: unknown): void {
    let rescue: State["rescue"];
    try {
      rescue = this.props.recovery?.rescue() ?? null;
    } catch {
      rescue = "lost";
    }
    this.setState({ rescue });
    reportPageError(error, true);
  }

  override render(): ReactNode {
    const { hasFailed, rescue } = this.state;
    if (!hasFailed) {
      return this.props.children;
    }
    // Whatever was around the content is gone as well.
    return (
      <I18nProvider language={getSettings().language}>
        {rescue !== undefined && <Crashed rescue={rescue} recovery={this.props.recovery} />}
        <WindowControls />
      </I18nProvider>
    );
  }
}

type Progress = { kind: "saving" | "saved" | "lost" } | { kind: "failed"; error: unknown };

function Crashed({ rescue, recovery }: { rescue: Rescue | null | "lost"; recovery?: Recovery }) {
  const { t } = useI18n();
  const [progress, setProgress] = useState<Progress>({
    kind: rescue === null ? "saved" : rescue === "lost" ? "lost" : "saving",
  });
  const isSafe = progress.kind === "saved" || progress.kind === "lost";
  const reload = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (isSafe) {
      reload.current?.focus();
    }
  }, [isSafe]);
  useEffect(() => {
    if (rescue === null || rescue === "lost") {
      return;
    }
    let isOver = false;
    const save = async () => {
      // At first without waiting for files, which can take long.
      for (const prepare of [async () => {}, rescue.settled]) {
        await prepare();
        while (!isOver && !(await rescue.save())) {
          setProgress({ kind: "failed", error: rescue.failure() });
          await new Promise((done) => setTimeout(done, SAVE_AGAIN_MS));
        }
      }
      if (!isOver) {
        setProgress({ kind: "saved" });
      }
    };
    void save();
    return () => {
      isOver = true;
    };
  }, [rescue]);
  const isWanted = useRef(false);
  const closeIfSafe = useRef(() => {});
  closeIfSafe.current = () => {
    if (isWanted.current && isSafe) {
      void recovery?.close().catch(() => {});
    }
  };
  useEffect(
    () =>
      recovery?.onClose(() => {
        isWanted.current = true;
        closeIfSafe.current();
      }),
    [recovery],
  );
  // The user may have wanted that while it was being saved.
  useEffect(() => closeIfSafe.current(), [isSafe]);

  const texts = {
    saving: () => t("crash.saving"),
    saved: () => t(rescue === null ? "crash.mailSafe" : "crash.saved"),
    lost: () => t("crash.lost"),
    failed: () =>
      t("crash.failed", {
        reason: errorMessage(t, progress.kind === "failed" ? errorCode(progress.error) : ""),
      }),
  };
  const isBad = progress.kind === "failed" || progress.kind === "lost";
  return (
    <div className="flex h-full flex-col bg-background">
      <TopBar />
      <main className="relative flex min-h-0 flex-1 overflow-y-auto p-6">
        <div className="m-auto w-96 max-w-full space-y-4 text-center">
          <TriangleAlert className="mx-auto size-8 text-muted-foreground" aria-hidden />
          <h1 className="text-lg font-semibold">{t("crash.title")}</h1>
          <div role="alert" className="space-y-2">
            <p>{t("crash.text")}</p>
            <p className={isBad ? "text-destructive" : "text-muted-foreground"}>
              {texts[progress.kind]()}
            </p>
          </div>
          <div className="flex flex-wrap justify-center gap-2">
            <Button ref={reload} disabled={!isSafe} onClick={() => location.reload()}>
              {t("crash.reload")}
            </Button>
            <ExportLogs variant="outline" isPlain />
          </div>
        </div>
      </main>
    </div>
  );
}
