// Theme, language and the shortcut list, at the bottom of the folder pane.
import { Keyboard, MessagesSquare } from "lucide-react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { updateSettings, useSettings, type Language, type Theme } from "@/settings";

const selectClass =
  "h-7 min-w-0 flex-1 rounded-md border bg-background px-1 text-xs outline-none focus-visible:ring-2 focus-visible:ring-ring";

export function SettingsBar({ onShowShortcuts }: { onShowShortcuts: () => void }) {
  const { t } = useI18n();
  const { theme, language, conversations } = useSettings();
  return (
    <div
      role="group"
      aria-label={t("settings.label")}
      className="flex items-center gap-1 border-t px-2 py-2"
    >
      <select
        aria-label={t("settings.theme")}
        title={t("settings.theme")}
        className={selectClass}
        value={theme}
        onChange={(event) => updateSettings({ theme: event.target.value as Theme })}
      >
        <option value="system">{t("settings.theme.system")}</option>
        <option value="light">{t("settings.theme.light")}</option>
        <option value="dark">{t("settings.theme.dark")}</option>
      </select>
      <select
        aria-label={t("settings.language")}
        title={t("settings.language")}
        className={selectClass}
        value={language}
        onChange={(event) => updateSettings({ language: event.target.value as Language })}
      >
        <option value="system">{t("settings.language.system")}</option>
        {/* Each language is named in itself. */}
        <option value="zh" lang="zh-CN">
          中文
        </option>
        <option value="en" lang="en">
          English
        </option>
      </select>
      <Button
        variant="ghost"
        size="icon"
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
        size="icon"
        aria-label={t("shortcuts.open")}
        title={t("shortcuts.open")}
        onClick={onShowShortcuts}
      >
        <Keyboard />
      </Button>
    </div>
  );
}
