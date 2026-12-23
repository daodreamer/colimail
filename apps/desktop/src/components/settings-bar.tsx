// The way to the settings and the shortcut list, at the bottom of the folder pane.
import { Keyboard, MessagesSquare, Settings } from "lucide-react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { updateSettings, useSettings } from "@/settings";
import { settingsKey } from "@/shortcuts";

export function SettingsBar({
  onShowSettings,
  onShowShortcuts,
}: {
  onShowSettings: () => void;
  onShowShortcuts: () => void;
}) {
  const { t } = useI18n();
  const { conversations } = useSettings();
  return (
    <div className="flex items-center gap-1 border-t px-2 py-2">
      <Button
        variant="ghost"
        size="sm"
        className="mr-auto min-w-0"
        title={`${t("settings.label")} (${settingsKey()})`}
        onClick={onShowSettings}
      >
        <Settings aria-hidden />
        <span className="truncate">{t("settings.label")}</span>
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={t("settings.conversations")}
        aria-pressed={conversations}
        title={t("settings.conversations")}
        className={cn(conversations && "bg-selected")}
        onClick={() => updateSettings({ conversations: !conversations })}
      >
        <MessagesSquare />
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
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
