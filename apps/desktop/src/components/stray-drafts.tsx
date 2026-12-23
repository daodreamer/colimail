// Drafts that no folder shows, because their account has none for them. Nobody would find them.
import { useQuery } from "@tanstack/react-query";

import { queryStrayDrafts } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import { Notice } from "@/components/notices";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { keys } from "@/queries";

export function StrayDrafts({
  accounts,
  onEdit,
}: {
  accounts: readonly AccountView[];
  onEdit: (messageId: number) => void;
}) {
  const { t } = useI18n();
  const drafts = useQuery({ queryKey: keys.strayDrafts, queryFn: queryStrayDrafts }).data;
  if (!drafts || drafts.length === 0) {
    return null;
  }
  return (
    <Notice>
      <section aria-label={t("strays.label")}>
        <p className="py-1">{t("strays.text")}</p>
        <ul>
          {drafts.map(({ messageId, accountId, subject }) => (
            <li key={messageId} className="flex items-center gap-4 py-1">
              <span className="min-w-0 flex-1 truncate">
                {subject.trim() || t("list.noSubject")}
                <span className="ml-2 text-muted-foreground">
                  {accounts.find(({ id }) => id === accountId)?.email}
                </span>
              </span>
              <Button variant="outline" size="sm" onClick={() => onEdit(messageId)}>
                {t("draft.edit")}
              </Button>
            </li>
          ))}
        </ul>
      </section>
    </Notice>
  );
}
