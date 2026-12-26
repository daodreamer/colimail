// What a window shows if it cannot be shown because of an error. Without this, React would leave
// the window empty. What is broken can be anything, so nothing here uses `motion.ts`.
import { Component, useEffect, useRef, useState, type ReactNode } from "react";

import { ExportLogs } from "@/components/export-logs";
import { StatePage } from "@/components/state-page";
import { Button } from "@/components/ui/button";
import { WindowControls } from "@/components/window-chrome";
import { SAVE_AGAIN_MS } from "@/compose/saver";
import type { Rescue } from "@/compose/recovery";
import { I18nProvider, useI18n } from "@/i18n";
import { refuseMenus } from "@/menu-target";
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
        <NoMenus />
      </I18nProvider>
    );
  }
}

/** There is nobody who could show one. */
function NoMenus() {
  useEffect(() => refuseMenus(), []);
  return null;
}

type Progress = "saving" | "saved" | "lost" | "failed";

function Crashed({ rescue, recovery }: { rescue: Rescue | null | "lost"; recovery?: Recovery }) {
  const { t } = useI18n();
  const [progress, setProgress] = useState<Progress>(
    rescue === null ? "saved" : rescue === "lost" ? "lost" : "saving",
  );
  const isSafe = progress === "saved" || progress === "lost";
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
          setProgress("failed");
          await new Promise((done) => setTimeout(done, SAVE_AGAIN_MS));
        }
      }
      if (!isOver) {
        setProgress("saved");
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

  const isBad = progress === "failed" || progress === "lost";
  return (
    <StatePage
      title={t("crash.title")}
      isAlert
      // Without a message in the window, there is nothing to say about one.
      about={
        rescue !== null && (
          <span className={isBad ? "text-destructive" : undefined}>{t(`crash.${progress}`)}</span>
        )
      }
    >
      <div className="flex flex-wrap justify-center gap-2">
        <Button ref={reload} disabled={!isSafe} onClick={() => location.reload()}>
          {t("crash.reload")}
        </Button>
        <ExportLogs variant="outline" isPlain />
      </div>
    </StatePage>
  );
}
