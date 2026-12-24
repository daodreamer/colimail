// Asks before a link in a message is opened. The text of a link can claim anything, so this shows
// where it really goes. Rust sends the event when somebody clicks one (`message_view.rs`).
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";

import { actionOpenLink } from "@/api";
import type { LinkView } from "@/bindings/LinkView";
import { Actions, Dialog, ErrorText, useAsked } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

export const LINK_EVENT = "link";

export function LinkDialog({
  onMail,
}: {
  /** The link starts a message. Nothing leaves this computer by that, so there is no question. */
  onMail: (address: string) => void;
}) {
  const { asked: link, key, ask, done } = useAsked<LinkView>();
  const write = useRef(onMail);
  write.current = onMail;
  useEffect(() => {
    const unlisten = listen<LinkView>(LINK_EVENT, ({ payload }) =>
      payload.isMail ? write.current(payload.address) : ask(payload),
    );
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
          <p className="text-[15px] font-semibold break-all">{link.target}</p>
          <div className="space-y-1 text-xs">
            <p className="text-muted-foreground">{t("link.address")}</p>
            <p className="break-all">{link.address}</p>
          </div>
          {error !== null && <ErrorText>{errorMessage(t, error)}</ErrorText>}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("link.cancel")}
            </Button>
            <Button onClick={() => void actionOpenLink(link.address).then(close, setError)}>
              {t("link.open")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}
