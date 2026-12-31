// Says below the sender why a message is among the promotions, and takes it out of them.
import { useQuery } from "@tanstack/react-query";
import { Tag } from "lucide-react";

import { queryPromotionReason } from "@/api";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { usePromotions } from "@/place";
import { keys } from "@/queries";

export function PromotionReason({ messageId, onKeep }: { messageId: number; onKeep: () => void }) {
  const { t } = useI18n();
  const { areApart } = usePromotions();
  const why = useQuery({
    queryKey: keys.promotionReason(messageId),
    queryFn: () => queryPromotionReason(messageId),
    enabled: areApart === true,
  }).data;
  if (!areApart || !why) {
    return null;
  }
  return (
    <div className="flex shrink-0 items-center gap-1.5 px-5 pb-2">
      <Tag aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />
      <p className="min-w-0 text-xs text-muted-foreground wrap-anywhere">
        {t(`promotions.why.${why.reason}`, { sender: why.sender ?? "" })}
      </p>
      <Button
        variant="ghost"
        size="sm"
        className="h-6 shrink-0 px-2.5"
        onClick={({ currentTarget }) => {
          // It is about to go.
          currentTarget.closest("article")?.focus({ preventScroll: true });
          onKeep();
        }}
      >
        {t("remove.notPromotion")}
      </Button>
    </div>
  );
}
