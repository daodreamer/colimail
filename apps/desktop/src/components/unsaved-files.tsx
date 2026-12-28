// Says which attachments were not saved, when all of a message were to be. The user may read another
// message by then, or have opened the window again.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useState } from "react";

import { actionDismissSave, actionSaveAgain, querySaves } from "@/api";
import type { SaveView } from "@/bindings/SaveView";
import { Notice, ProblemIcon } from "@/components/notices";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";

/** The name of the event in `src-tauri/src/saving.rs`. */
export const SAVING_EVENT = "saving";

/** This is always in the main window, so it also refreshes what others show of the same query. */
export function UnsavedFiles() {
  const client = useQueryClient();
  useEffect(() => {
    const refresh = () => void client.invalidateQueries({ queryKey: keys.saves });
    const unlisten = listen(SAVING_EVENT, refresh);
    // The window says so itself if it cannot listen.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [client]);
  const saves = useQuery({ queryKey: keys.saves, queryFn: querySaves }).data ?? [];
  const failed = saves.filter((save) => save.failed.length > 0);
  if (failed.length === 0) {
    return null;
  }
  return (
    <Notice>
      <ul>
        {failed.map((save) => (
          <Unsaved key={save.id} save={save} />
        ))}
      </ul>
    </Notice>
  );
}

function Unsaved({ save: { id, isRunning, done, total, failed } }: { save: SaveView }) {
  const { t, locale } = useI18n();
  /** While the user is asked for a folder. */
  const [isAsking, setAsking] = useState(false);
  const isBusy = isAsking || isRunning;
  const again = async (elsewhere: boolean) => {
    if (!isBusy) {
      setAsking(true);
      // What goes wrong is in the next answer of `querySaves`.
      await actionSaveAgain(id, elsewhere).catch(() => {});
      setAsking(false);
    }
  };
  const names = new Map<string, string[]>();
  for (const { name, code } of failed) {
    names.set(code, [...(names.get(code) ?? []), name ?? t("reader.unnamed")]);
  }
  const reasons = [...names.keys()].map((code) => errorMessage(t, code));
  const disabled = { "aria-disabled": isBusy || undefined, className: "aria-disabled:opacity-50" };
  return (
    <li className="py-1">
      {/* The buttons come before the names, of which there can be more than the window has room for. */}
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
        <div className="flex min-w-60 flex-1 gap-2">
          <ProblemIcon />
          {/* New after every try, so that screen readers say it again. */}
          <p
            key={String(isRunning)}
            role={isRunning ? undefined : "alert"}
            className="min-w-0 flex-1 break-words"
          >
            {t("saves.failed", {
              count: failed.length.toLocaleString(locale),
              reason: reasons.join(t("saves.and")),
            })}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" size="sm" {...disabled} onClick={() => void again(false)}>
            {isRunning
              ? t("reader.savingAll", {
                  done: done.toLocaleString(locale),
                  total: total.toLocaleString(locale),
                })
              : t("failure.retry")}
          </Button>
          <Button variant="outline" size="sm" {...disabled} onClick={() => void again(true)}>
            {t("saves.elsewhere")}
          </Button>
          <Button
            variant="ghost"
            size="sm"
            {...disabled}
            onClick={() => void (isBusy || actionDismissSave(id).catch(() => {}))}
          >
            {t("failure.dismiss")}
          </Button>
        </div>
      </div>
      {[...names].map(([code, list]) => (
        <div key={code} className="mt-1 pl-6 text-[13px] text-muted-foreground">
          {names.size > 1 && <p className="text-foreground">{errorMessage(t, code)}</p>}
          <ul className="flex flex-wrap gap-x-4" aria-label={errorMessage(t, code)}>
            {list.map((name, index) => (
              // Several can have the same name.
              <li key={index} className="min-w-0 break-words">
                {name}
              </li>
            ))}
          </ul>
        </div>
      ))}
    </li>
  );
}
