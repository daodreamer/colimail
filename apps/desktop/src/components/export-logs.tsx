// The button that saves the logs in a file, after saying what is in them. It works in every state of
// the application, so it needs nothing but Rust.
import { useState, type ComponentProps } from "react";

import { actionExportLogs } from "@/api";
import { Actions } from "@/components/account-form";
import { Dialog } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

export function ExportLogs({
  isPlain,
  ...look
}: Pick<ComponentProps<typeof Button>, "variant" | "size"> &
  Pick<ComponentProps<typeof Dialog>, "isPlain">) {
  const { t } = useI18n();
  const [isOpen, setOpen] = useState(false);
  return (
    <>
      <Button {...look} onClick={() => setOpen(true)}>
        {t("logs.export")}
      </Button>
      {isOpen && <ExportDialog isPlain={isPlain} onClose={() => setOpen(false)} />}
    </>
  );
}

function ExportDialog({
  isPlain,
  onClose,
}: Pick<ComponentProps<typeof Dialog>, "isPlain" | "onClose">) {
  const { t } = useI18n();
  const [isBusy, setBusy] = useState(false);
  const [isSaved, setSaved] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const save = async () => {
    setBusy(true);
    setSaved(false);
    setError(null);
    try {
      setSaved(await actionExportLogs());
    } catch (reason) {
      setError(reason);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Dialog title={t("logs.exportTitle")} isPlain={isPlain} onClose={onClose}>
      {(close) => (
        <div className="space-y-3 text-left text-sm">
          <p>{t("logs.contents")}</p>
          <p>{t("logs.omitted")}</p>
          <p>{t("logs.private")}</p>
          {isSaved && <p role="status">{t("logs.saved")}</p>}
          {error !== null && (
            <p role="alert" className="text-destructive">
              {t("logs.failed", { reason: errorMessage(t, error) })}
            </p>
          )}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t(isSaved ? "settings.close" : "confirm.cancel")}
            </Button>
            <Button aria-disabled={isBusy} onClick={() => void (isBusy || save())}>
              {t("logs.save")}
            </Button>
          </Actions>
        </div>
      )}
    </Dialog>
  );
}
