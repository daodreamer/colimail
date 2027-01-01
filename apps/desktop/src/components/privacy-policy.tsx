import { actionOpenLink, apiError } from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import { Button } from "@/components/ui/button";
import { useI18n, type Locale } from "@/i18n";

const ADDRESS: Record<Locale, string> = {
  en: "https://colimail.net/privacy/",
  zh: "https://colimail.net/cn/privacy/",
};

/** Opens the privacy policy in the browser. Goes first in the buttons of a dialog, on the left. */
export function PrivacyPolicy({ onError }: { onError: (error: ApiError | null) => void }) {
  const { t, locale } = useI18n();
  const address = ADDRESS[locale];
  return (
    <Button
      variant="ghost"
      className="mr-auto -ml-3.5"
      title={address}
      onClick={() => {
        onError(null);
        actionOpenLink(address).catch((reason) => onError(apiError(reason)));
      }}
    >
      {t("privacy.policy")}
    </Button>
  );
}
