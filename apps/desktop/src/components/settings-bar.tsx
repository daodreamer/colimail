// The way to the settings and the shortcut list, always at the bottom of the folder pane.
import { Keyboard, Settings } from "lucide-react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { settingsKey } from "@/shortcuts";

export function SettingsBar({
  onShowSettings,
  onShowShortcuts,
}: {
  onShowSettings: () => void;
  onShowShortcuts: () => void;
}) {
  const { t } = useI18n();
  return (
    <div className="flex shrink-0 items-center gap-1 pt-2">
      <Button
        variant="ghost"
        className="mr-auto min-w-0 px-3"
        title={`${t("settings.label")} (${settingsKey()})`}
        onClick={onShowSettings}
      >
        <Settings aria-hidden />
        <span className="truncate">{t("settings.label")}</span>
      </Button>
      <Button
        variant="ghost"
        size="icon"
        aria-label={t("shortcuts.open")}
        aria-keyshortcuts="?"
        title={`${t("shortcuts.open")} (?)`}
        onClick={onShowShortcuts}
      >
        <Keyboard />
      </Button>
    </div>
  );
}
