import { useI18n } from "@/i18n";

/** In front of who wrote a message that is a draft. */
export function DraftMark() {
  const { t } = useI18n();
  return <span className="mr-1 text-destructive">{t("draft.mark")}</span>;
}
