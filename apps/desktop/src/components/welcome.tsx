// What the main window shows as long as there is no account.
import { Plus } from "lucide-react";
import { useEffect, useRef, type ComponentProps, type ReactNode } from "react";

import { useCardEntrance } from "@/components/card-motion";
import { SettingsBar } from "@/components/settings-bar";
import { StatePage } from "@/components/state-page";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";

export function Welcome({
  onAddAccount,
  notices,
  ...settings
}: {
  onAddAccount: () => void;
  notices: ReactNode;
} & ComponentProps<typeof SettingsBar>) {
  const { t } = useI18n();
  const card = useCardEntrance();
  const add = useRef<HTMLButtonElement>(null);
  /** Whether the focus still has to come here from what was shown before. */
  const isAwaited = useRef(true);
  // Every time, because the last account may have been removed in a dialog that is still open. Nothing
  // outside of that can have the focus until it is closed.
  useEffect(() => {
    if (isAwaited.current && !document.querySelector("dialog[open]")) {
      isAwaited.current = false;
      if ((document.activeElement ?? document.body) === document.body) {
        add.current?.focus();
      }
    }
  });
  return (
    <StatePage
      title={t("welcome.title")}
      about={t("welcome.text")}
      card={card}
      below={
        <>
          <aside
            data-pane=""
            tabIndex={-1}
            aria-label={t("settings.label")}
            // Where the way to the settings is below the folders.
            className="shrink-0 self-start px-2.5 pb-2.5 -outline-offset-2"
          >
            <SettingsBar {...settings} />
          </aside>
          {/* They leave room at their right, as beside the cards. */}
          <div className="contents *:ml-2.5">{notices}</div>
        </>
      }
    >
      <Button ref={add} data-pane-focus="" className="w-full" onClick={onAddAccount}>
        <Plus aria-hidden />
        {t("add.title")}
      </Button>
    </StatePage>
  );
}
