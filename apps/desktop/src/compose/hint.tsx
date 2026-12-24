// What the window says about the message, at the top of the sheet.
import { TriangleAlert, X } from "lucide-react";
import { useEffect, useRef } from "react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

export function Hint({
  text,
  isProblem = false,
  isUrgent = isProblem,
  reveals = false,
  onDismiss,
}: {
  text: string;
  /** Whether something has not worked, or will not. */
  isProblem?: boolean;
  /** Whether it is read out at once. */
  isUrgent?: boolean;
  /** Scrolls to it. For what answers the user, who may be further down on the sheet. */
  reveals?: boolean;
  onDismiss?: () => void;
}) {
  const { t } = useI18n();
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (reveals) {
      box.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [reveals, text]);
  return (
    <div ref={box} className="flex items-start gap-2 rounded-notice bg-accent px-3.5 py-2">
      {isProblem && (
        <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />
      )}
      <p
        role={isUrgent ? "alert" : "status"}
        className={cn("min-w-0 flex-1 break-words", isProblem && "text-destructive")}
      >
        {text}
      </p>
      {onDismiss && (
        <Button
          variant="ghost"
          size="icon-sm"
          className="-my-1 -mr-1.5 hover:bg-selected"
          aria-label={t("picture.dismiss")}
          title={t("picture.dismiss")}
          onClick={onDismiss}
        >
          <X />
        </Button>
      )}
    </div>
  );
}
