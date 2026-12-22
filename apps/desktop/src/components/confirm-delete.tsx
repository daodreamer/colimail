// Asks before messages are gone for good.
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";

import { Dialog } from "./dialog";

export function ConfirmDelete({
  messages,
  onConfirm,
  onClose,
}: {
  messages: number;
  onConfirm: () => void;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  return (
    <Dialog title={t("confirm.title")} onClose={onClose}>
      {(close) => (
        <>
          <p>{t("confirm.text", { count: messages.toLocaleString(locale) })}</p>
          <div className="mt-4 flex justify-end gap-2">
            {/* First, so that it has the focus and Enter does no harm. */}
            <Button variant="outline" onClick={close}>
              {t("confirm.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                onConfirm();
                close();
              }}
            >
              {t("confirm.delete")}
            </Button>
          </div>
        </>
      )}
    </Dialog>
  );
}
