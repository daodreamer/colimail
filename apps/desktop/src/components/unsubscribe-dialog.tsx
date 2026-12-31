// Asks before the sender is told that the user wants no more messages, because that also tells
// them that somebody reads these.
import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { actionUnsubscribe } from "@/api";
import { Actions, Dialog, ErrorText, useFocusBack } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";

export function UnsubscribeDialog({
  messageId,
  sender,
  site,
  onClose,
}: {
  messageId: number;
  sender: string;
  /** The server that gets the request. */
  site: string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  useFocusBack(isBusy);
  const confirm = async (close: () => void) => {
    setBusy(true);
    setError(null);
    try {
      await actionUnsubscribe(messageId);
    } catch (failure) {
      setError(failure);
      setBusy(false);
      return;
    }
    // It is being sent now. An event reports the end.
    void client.invalidateQueries({ queryKey: keys.message(messageId) });
    close();
  };
  return (
    <Dialog title={t("unsubscribe.title", { name: sender })} onClose={onClose}>
      {(close) => (
        <>
          <p>{t("unsubscribe.text", { site })}</p>
          {error !== null && <ErrorText>{errorMessage(t, error)}</ErrorText>}
          <Actions>
            {/* First, so that it has the focus and Enter does no harm. */}
            <Button variant="outline" onClick={close}>
              {t("unsubscribe.cancel")}
            </Button>
            <Button disabled={isBusy} onClick={() => void confirm(close)}>
              {t("unsubscribe.leave")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}
