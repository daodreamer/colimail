// Asks before a link in a message is opened. The text of a link can claim anything, so this shows
// where it really goes. Rust sends the event when somebody clicks one (`message_view.rs`).
import { listen } from "@tauri-apps/api/event";
import { useEffect, useState } from "react";

import { actionOpenLink } from "@/api";
import type { LinkView } from "@/bindings/LinkView";
import { Dialog, useAsked } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

export const LINK_EVENT = "link";

export function LinkDialog() {
  const { asked: link, key, ask, done } = useAsked<LinkView>();
  useEffect(() => {
    const unlisten = listen<LinkView>(LINK_EVENT, ({ payload }) => ask(payload));
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [ask]);
  return link && <OpenLink key={key} link={link} onClose={done} />;
}

function OpenLink({ link, onClose }: { link: LinkView; onClose: () => void }) {
  const { t } = useI18n();
  const [error, setError] = useState<unknown>(null);
  return (
    <Dialog kind="form" title={t("link.title")} onClose={onClose}>
      {(close) => (
        <>
          <p className="mb-3 text-[15px] font-semibold break-all">{link.target}</p>
          <p className="text-xs text-muted-foreground">{t("link.address")}</p>
          <p className="relative max-h-32 overflow-y-auto text-xs break-all">{link.address}</p>
          {error !== null && (
            <p role="alert" className="mt-2 text-sm text-destructive">
              {errorMessage(t, error)}
            </p>
          )}
          <div className="mt-4 flex justify-end gap-2">
            <Button variant="outline" onClick={close}>
              {t("link.cancel")}
            </Button>
            <Button onClick={() => void actionOpenLink(link.address).then(close, setError)}>
              {t("link.open")}
            </Button>
          </div>
        </>
      )}
    </Dialog>
  );
}
