// The notices of the main window, below the list and the message.
import { TriangleAlert } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { motion, springs } from "@/motion";
import { useKeptFocus } from "@/shortcuts";

/** From how far below a notice comes in. */
const ENTER_Y = 24;

/**
 * The place for all notices. Only this scrolls. It is always there, so that only its height
 * changes.
 */
export function Notices({
  onLeave,
  children,
}: {
  /** Takes the focus when the notice that had it was the last one. */
  onLeave: () => void;
  children: ReactNode;
}) {
  const { t } = useI18n();
  const area = useRef<HTMLDivElement>(null);
  // A notice is usually gone after its button was used. The focus does not go to the next button,
  // which Enter could trigger by accident.
  const checkFocus = useKeptFocus("[data-notices]", () => {
    if (area.current?.querySelector("button")) {
      area.current.focus();
    } else {
      onLeave();
    }
  });
  useEffect(() => {
    // Each notice changes on its own, without this being rendered.
    const observer = new MutationObserver(checkFocus);
    if (area.current) {
      observer.observe(area.current, { childList: true, subtree: true });
    }
    return () => observer.disconnect();
  }, [checkFocus]);
  return (
    <div className="@container flex max-h-2/5 shrink-0 flex-col">
      <div
        ref={area}
        data-notices=""
        role="group"
        aria-label={t("notices.label")}
        tabIndex={-1}
        className="relative min-h-0 overflow-x-hidden overflow-y-auto -outline-offset-2 focus-visible:rounded-notice not-has-[>:empty]:mb-2.5"
      >
        {/* As wide as the cards above, with the scroll bar in the gap. A notice on its way must
            not cause a scroll bar. */}
        <div className="flex w-[calc(100cqw-10px)] flex-col gap-1.5 overflow-clip">{children}</div>
      </div>
    </div>
  );
}

/** One card, for everything that one component has to say. */
export function Notice({ children }: { children: ReactNode }) {
  const card = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (card.current) {
      motion.set(card.current, { y: ENTER_Y, o: 0 });
      motion.to(card.current, { y: 0, o: 1 }, springs.settle);
    }
  }, []);
  return (
    <div ref={card} className="on-card shrink-0 rounded-notice bg-list px-4 py-1.5 text-sm">
      {children}
    </div>
  );
}

/** Stands before what has gone wrong, whose text says so. */
export function ProblemIcon() {
  return <TriangleAlert aria-hidden className="mt-0.5 size-4 shrink-0 text-destructive" />;
}

/** Something that did not work, and that the user has just asked for. */
export function ErrorNotice({ onDismiss, children }: { onDismiss: () => void; children: ReactNode }) {
  const { t } = useI18n();
  return (
    <Notice>
      <div className="flex flex-wrap items-center gap-x-4 gap-y-1 py-1">
        <div className="flex min-w-60 flex-1 gap-2">
          <ProblemIcon />
          <p role="alert" className="min-w-0 flex-1 break-words text-destructive">
            {children}
          </p>
        </div>
        <Button variant="ghost" size="sm" onClick={onDismiss}>
          {t("failure.dismiss")}
        </Button>
      </div>
    </Notice>
  );
}
