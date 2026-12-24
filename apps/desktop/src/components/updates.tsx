// New versions of the application (`src-tauri/src/updates.rs`). They are only downloaded and
// installed if the user wants that.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import {
  actionCheckUpdate,
  actionDownloadUpdate,
  actionInstallUpdate,
  actionOpenLink,
  queryAppVersion,
  queryUpdate,
} from "@/api";
import type { UpdateState } from "@/bindings/UpdateState";
import { Notice, ProblemIcon } from "@/components/notices";
import { Hint, Row } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n, type Translate } from "@/i18n";
import { keys } from "@/queries";

/** Sent whenever the state has changed. */
export const UPDATE_EVENT = "update";

const RELEASES = "https://github.com/daodreamer/colimail/releases/tag/v";

export function useUpdate(): UpdateState {
  const client = useQueryClient();
  useEffect(() => {
    const refresh = () => void client.invalidateQueries({ queryKey: keys.update });
    const unlisten = listen(UPDATE_EVENT, refresh);
    // The window says so itself if it cannot listen.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [client]);
  const query = useQuery({ queryKey: keys.update, queryFn: queryUpdate });
  return query.data ?? { kind: "unsupported" };
}

function describe(t: Translate, state: UpdateState): string {
  switch (state.kind) {
    case "unsupported":
    case "unknown":
      return "";
    case "checking":
      return t("update.checking");
    case "current":
      return t("update.current");
    case "available":
      return t("update.available", { version: state.version });
    case "downloading":
      return state.progress === null
        ? t("update.downloading", { version: state.version })
        : t("update.progress", { version: state.version, progress: state.progress });
    case "ready":
      return t("update.ready", { version: state.version });
    case "installing":
      return t("update.installing", { version: state.version });
    case "failed":
      return t(`update.failed.${state.step}`, {
        version: state.version ?? "",
        reason: errorMessage(t, state.code),
      });
  }
}

const run = (action: Promise<void>) => void action.catch(() => {});

/** What can be done next. If something fails, an event says so. */
function Actions({ state }: { state: UpdateState }) {
  const { t } = useI18n();
  const version = "version" in state ? state.version : null;
  const download = (label: "update.download" | "update.retry") => (
    <Button variant="outline" size="sm" onClick={() => run(actionDownloadUpdate())}>
      {t(label)}
    </Button>
  );
  return (
    <>
      {state.kind === "available" && download("update.download")}
      {state.kind === "failed" && state.step !== "check" && download("update.retry")}
      {state.kind === "ready" && (
        <Button size="sm" onClick={() => run(actionInstallUpdate())}>
          {t("update.install")}
        </Button>
      )}
      {(state.kind === "available" || state.kind === "ready") && version !== null && (
        <Button variant="ghost" size="sm" onClick={() => run(actionOpenLink(RELEASES + version))}>
          {t("update.notes")}
        </Button>
      )}
    </>
  );
}

/** Only there if the user should know something. */
export function UpdateBar() {
  const { t } = useI18n();
  const state = useUpdate();
  const [dismissed, setDismissed] = useState<string | null>(null);
  const isWorthIt =
    state.kind === "available" ||
    state.kind === "downloading" ||
    state.kind === "ready" ||
    state.kind === "installing" ||
    (state.kind === "failed" && state.step !== "check");
  // Another version, or a new problem, is something else.
  const topic = "version" in state ? `${state.kind} ${state.version}` : state.kind;
  if (!isWorthIt || topic === dismissed) {
    return null;
  }
  const canWait = state.kind !== "downloading" && state.kind !== "installing";
  return (
    <Notice>
      <section
        aria-label={t("update.title")}
        className="flex flex-wrap items-center gap-x-4 gap-y-1 py-1"
      >
        <div className="flex min-w-60 flex-1 gap-2">
          {state.kind === "failed" && <ProblemIcon />}
          <p role="status" className="min-w-0 flex-1 break-words">
            {describe(t, state)}
          </p>
        </div>
        <div className="flex shrink-0 gap-2 empty:hidden">
          <Actions state={state} />
          {canWait && (
            <Button variant="ghost" size="sm" onClick={() => setDismissed(topic)}>
              {t("update.later")}
            </Button>
          )}
        </div>
      </section>
    </Notice>
  );
}

/** Which version this is, and a way to look for a newer one. In the settings it is a row. */
export function UpdateCheck({ isRow = false }: { isRow?: boolean }) {
  const { t } = useI18n();
  const state = useUpdate();
  const version = useQuery({ queryKey: ["version"], queryFn: queryAppVersion }).data;
  const canCheck =
    state.kind === "unknown" ||
    state.kind === "checking" ||
    state.kind === "current" ||
    (state.kind === "failed" && state.step === "check");
  const about = version !== undefined && <p>{t("app.version", { version })}</p>;
  const text = (
    <p role="status" className={state.kind === "failed" ? "text-destructive" : undefined}>
      {describe(t, state)}
    </p>
  );
  const buttons = (
    <>
      <Actions state={state} />
      {canCheck && (
        <Button
          variant="outline"
          size="sm"
          // A disabled button would lose the focus.
          aria-disabled={state.kind === "checking"}
          onClick={() => {
            if (state.kind !== "checking") {
              run(actionCheckUpdate());
            }
          }}
        >
          {t("update.check")}
        </Button>
      )}
    </>
  );
  if (isRow) {
    return (
      <Row
        text={about}
        hint={state.kind === "unsupported" ? <Hint>{t("update.unsupported")}</Hint> : text}
      >
        {buttons}
      </Row>
    );
  }
  return (
    <div className="space-y-2">
      {about}
      {text}
      <div className="flex flex-wrap gap-2">{buttons}</div>
    </div>
  );
}
