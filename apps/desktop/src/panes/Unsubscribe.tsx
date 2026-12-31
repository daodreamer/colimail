// Leaving the mailing list that a message comes from: a button next to the sender, and below them
// what came of it. The state belongs to the list and is kept by Rust, so it is right wherever the
// user goes meanwhile.
import { Check, CircleAlert } from "lucide-react";
import { useCallback, useLayoutEffect, useRef } from "react";

import type { LinkView } from "@/bindings/LinkView";
import type { UnsubscribeView } from "@/bindings/UnsubscribeView";
import { Button } from "@/components/ui/button";
import { longDate } from "@/format";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

/** What the user can do about a mailing list. */
export type LeaveList = {
  /** In the way that the message offers. */
  onLeave: () => void;
  onOpen: (link: LinkView) => void;
};

/** Only while nothing is known to have come of it. */
export function UnsubscribeButton({
  view: { state },
  onLeave,
}: { view: UnsubscribeView } & Pick<LeaveList, "onLeave">) {
  const { t } = useI18n();
  const isSending = state.kind === "sending";
  const isShown = isSending || state.kind === "ready";
  /** The message, if the button has gone with the focus. */
  const left = useRef<HTMLElement | null>(null);
  const watch = useCallback((button: HTMLButtonElement) => {
    const article = button.closest("article");
    return () => {
      left.current = document.activeElement === button ? article : null;
    };
  }, []);
  useLayoutEffect(() => {
    if (!isShown) {
      left.current?.focus({ preventScroll: true });
      left.current = null;
    }
  }, [isShown]);
  return (
    isShown && (
      <Button
        ref={watch}
        variant="outline"
        size="sm"
        // No higher than the line, which must not move once the message is here.
        className="-my-0.5 h-6 px-2.5 aria-disabled:opacity-50"
        // Not `disabled`, which would lose the focus.
        aria-disabled={isSending || undefined}
        onClick={() => isSending || onLeave()}
      >
        {t(isSending ? "unsubscribe.sending" : "unsubscribe.leave")}
      </Button>
    )
  );
}

export function UnsubscribeNotice({
  view: { way, link, state },
  onLeave,
  onOpen,
}: { view: UnsubscribeView } & LeaveList) {
  const { t, locale } = useI18n();
  const hasFailed = state.kind === "failed";
  const isRequested = state.kind === "requested";
  const isOver = isRequested && !state.again;
  const text =
    state.kind === "failed"
      ? t("unsubscribe.failed", { reason: errorMessage(t, state.error.code) })
      : state.kind === "requested"
        ? t(state.again ? "unsubscribe.again" : "unsubscribe.requested", {
            date: longDate(state.at, locale),
          })
        : state.kind === "sending"
          ? t("unsubscribe.sending")
          : "";
  const Icon = hasFailed ? CircleAlert : Check;
  return (
    <div
      className={cn(
        (hasFailed || isRequested) && "flex shrink-0 flex-wrap items-center text-[13px]",
        isOver && "gap-1.5 px-5 pb-3",
        (hasFailed || (isRequested && !isOver)) &&
          "mx-3.5 mb-3 gap-x-3 gap-y-1.5 rounded-card bg-accent py-1.5 pr-1.5 pl-4",
      )}
    >
      {(hasFailed || isRequested) && (
        <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      )}
      {/* Always there, or screen readers would not notice the text. The button shows that it is
          being sent. */}
      <p
        role="status"
        className={
          hasFailed || isRequested
            ? "min-w-0 flex-1 basis-40 text-xs text-muted-foreground"
            : "sr-only"
        }
      >
        {text}
      </p>
      {(hasFailed || (isRequested && !isOver)) && (
        <div className="ml-auto flex flex-wrap justify-end gap-1.5">
          {hasFailed && way === "one_click" && (
            <Button
              variant="outline"
              size="sm"
              className="bg-background"
              onClick={() => onOpen(link)}
            >
              {t("unsubscribe.browser")}
            </Button>
          )}
          <Button variant="outline" size="sm" className="bg-background" onClick={onLeave}>
            {t(isRequested ? "unsubscribe.repeat" : "outbox.retry")}
          </Button>
        </div>
      )}
    </div>
  );
}
