// The list of keyboard shortcuts.
import { useQuery } from "@tanstack/react-query";

import { queryAppVersion } from "@/api";
import { Dialog } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { SHORTCUTS } from "@/shortcuts";

export function ShortcutHelp({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const version = useQuery({ queryKey: ["version"], queryFn: queryAppVersion });
  return (
    <Dialog
      title={t("shortcuts.title")}
      closesOnShade
      onClose={onClose}
      footer={(close) => (
        <div className="flex items-center justify-between">
          <span className="text-xs text-muted-foreground">
            {version.data !== undefined && t("app.version", { version: version.data })}
          </span>
          <Button variant="outline" onClick={close}>
            {t("shortcuts.close")}
          </Button>
        </div>
      )}
    >
      {() => (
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
      )}
    </Dialog>
  );
}
