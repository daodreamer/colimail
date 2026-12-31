// Says once that promotions are kept apart, when there are some for the first time.
import { useEffect, useState } from "react";

import { Notice } from "@/components/notices";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { usePromotions } from "@/place";
import { updateSettings, useSettings } from "@/settings";

export function PromotionsNotice({
  isOpen,
  onShow,
}: {
  /** Whether the promotions are open, so that there is nothing left to say. */
  isOpen: boolean;
  onShow: () => void;
}) {
  const { t } = useI18n();
  const { knowsPromotions } = useSettings();
  const hasSome = usePromotions().messages > 0;
  const [isShown, setShown] = useState(false);
  useEffect(() => {
    if (!hasSome || knowsPromotions) {
      return undefined;
    }
    const tell = () => {
      if (document.visibilityState === "visible") {
        // At once, so that it does not come again after a restart or in another window.
        updateSettings({ knowsPromotions: true });
        setShown(!isOpen);
      }
    };
    tell();
    document.addEventListener("visibilitychange", tell);
    return () => document.removeEventListener("visibilitychange", tell);
  }, [hasSome, knowsPromotions, isOpen]);
  if (isShown && (isOpen || !hasSome)) {
    setShown(false);
  }
  if (!isShown) {
    return null;
  }
  return (
    <Notice>
      <section
        aria-label={t("promotions.name")}
        className="flex flex-wrap items-center gap-x-4 gap-y-1 py-1"
      >
        <p role="status" className="min-w-60 flex-1 break-words">
          {t("promotions.notice")}
        </p>
        <div className="flex shrink-0 gap-2">
          <Button variant="outline" size="sm" onClick={onShow}>
            {t("promotions.show")}
          </Button>
          <Button variant="ghost" size="sm" onClick={() => setShown(false)}>
            {t("failure.dismiss")}
          </Button>
        </div>
      </section>
    </Notice>
  );
}
