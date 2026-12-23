// Asks before a link in a message is opened. The text of a link can claim anything, so this shows
// where it really goes. Rust sends the event when somebody clicks one (`message_view.rs`).
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";

import { actionOpenLink } from "@/api";
import type { LinkView } from "@/bindings/LinkView";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

export const LINK_EVENT = "link";

export function LinkDialog() {
  const { t } = useI18n();
  const dialog = useRef<HTMLDialogElement>(null);
  const [link, setLink] = useState<LinkView | null>(null);
  const [error, setError] = useState<unknown>(null);

  useEffect(() => {
    const unlisten = listen<LinkView>(LINK_EVENT, ({ payload }) => {
      setError(null);
      setLink(payload);
    });
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, []);
  useEffect(() => {
    const element = dialog.current;
    if (link && element && !element.open) {
      element.showModal();
    }
  }, [link]);

  const close = () => dialog.current?.close();
  const open = () => {
    if (link) {
      actionOpenLink(link.address).then(close, setError);
    }
  };
  return (
    <dialog
      ref={dialog}
      aria-labelledby="link-dialog-title"
      className="on-card m-auto w-[30rem] max-w-[90vw] rounded-dialog border bg-background p-5.5 shadow-float backdrop:bg-shade"
      onClose={() => setLink(null)}
    >
      <h2 id="link-dialog-title" className="text-lg font-semibold">
        {t("link.title")}
      </h2>
      <p className="my-3 text-[15px] font-semibold break-all">{link?.target}</p>
      <p className="text-xs text-muted-foreground">{t("link.address")}</p>
      <p className="relative max-h-32 overflow-y-auto text-xs break-all">{link?.address}</p>
      {error !== null && (
        <p role="alert" className="mt-2 text-sm text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
      <div className="mt-4 flex justify-end gap-2">
        <Button variant="outline" onClick={close}>
          {t("link.cancel")}
        </Button>
        <Button onClick={open}>{t("link.open")}</Button>
      </div>
    </dialog>
  );
}
