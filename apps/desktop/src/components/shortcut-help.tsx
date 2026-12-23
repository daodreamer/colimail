// The list of keyboard shortcuts, in a native modal dialog: it traps the focus and closes with
// Escape without any script of ours, and needs no inline styles that the CSP would block.
import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef } from "react";

import { queryAppVersion } from "@/api";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { SHORTCUTS } from "@/shortcuts";

export function ShortcutHelp({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useI18n();
  const dialog = useRef<HTMLDialogElement>(null);
  const version = useQuery({ queryKey: ["version"], queryFn: queryAppVersion });
  useEffect(() => {
    const element = dialog.current;
    if (!element) {
      return;
    }
    if (open && !element.open) {
      // happy-dom in tests lacks showModal.
      if (typeof element.showModal === "function") {
        element.showModal();
      } else {
        element.setAttribute("open", "");
      }
    } else if (!open && element.open) {
      element.close();
    }
  }, [open]);

  return (
    <dialog
      ref={dialog}
      aria-labelledby="shortcut-help-title"
      className="on-card m-auto w-96 max-w-[90vw] rounded-dialog border bg-background p-5.5 shadow-float backdrop:bg-shade"
      onClose={onClose}
      onClick={(event) => {
        // A click on the backdrop lands on the dialog itself.
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <h2 id="shortcut-help-title" className="mb-3 text-lg font-semibold">
        {t("shortcuts.title")}
      </h2>
      <dl className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-2 text-sm">
        {SHORTCUTS.map((shortcut) => (
          <div key={shortcut.id} className="contents">
            <dt>{t(shortcut.label)}</dt>
            <dd className="flex gap-1">
              {shortcut.keys().map((key) => (
                <kbd key={key} className="rounded-md border bg-muted px-1.5 font-mono text-xs">
                  {key}
                </kbd>
              ))}
            </dd>
          </div>
        ))}
      </dl>
      <div className="mt-4 flex items-center justify-between">
        <span className="text-xs text-muted-foreground">
          {version.data !== undefined && t("app.version", { version: version.data })}
        </span>
        <Button variant="outline" onClick={onClose}>
          {t("shortcuts.close")}
        </Button>
      </div>
    </dialog>
  );
}
