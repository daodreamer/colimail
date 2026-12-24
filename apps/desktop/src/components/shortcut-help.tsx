// The list of keyboard shortcuts.
import { useQuery } from "@tanstack/react-query";

import { queryAppVersion } from "@/api";
import { Actions, Dialog } from "@/components/dialog";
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
    >
      {(close) => (
        <>
          <dl className="grid grid-cols-[1fr_auto] items-center gap-x-4 gap-y-2">
            {SHORTCUTS.map((shortcut) => (
              <div key={shortcut.id} className="contents">
                <dt>{t(shortcut.label)}</dt>
                <dd className="flex justify-end gap-1">
                  {shortcut.keys().map((key) => (
                    <kbd
                      key={key}
                      className="min-w-6 rounded-full border bg-muted px-2 text-center font-sans text-xs whitespace-nowrap"
                    >
                      {key}
                    </kbd>
                  ))}
                </dd>
              </div>
            ))}
          </dl>
          <Actions>
            <span className="mr-auto text-xs text-muted-foreground">
              {version.data !== undefined && t("app.version", { version: version.data })}
            </span>
            <Button variant="outline" onClick={close}>
              {t("shortcuts.close")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}
