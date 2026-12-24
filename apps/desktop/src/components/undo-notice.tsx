// Offers to undo what was just done with messages, at the lower edge of the window (DESIGN.md section
// 15.13). It is on top of everything, not among the notices: it comes and goes with every message that is
// archived, and the list and the message must not change their size each time.
import { Undo2 } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { actionUndo, queryUndo } from "@/api";
import type { Undoable } from "@/bindings/Undoable";
import type { UndoKind } from "@/bindings/UndoKind";
import type { UndoneView } from "@/bindings/UndoneView";
import { Button } from "@/components/ui/button";
import { useI18n, type MessageKey } from "@/i18n";
import { motion, springs } from "@/motion";
import { undoKey, useKeptFocus } from "@/shortcuts";

/** How long it is shown, unless the pointer or the focus is on it. The keys work as long as they like. */
export const OFFER_MS = 8000;
const RESULT_MS = 4000;
/** From how far below it comes in. */
const ENTER_Y = 24;

const TEXTS: Record<UndoKind, MessageKey> = {
  archive: "undo.archived",
  move: "undo.moved",
  junk: "undo.junk",
  not_junk: "undo.notJunk",
  delete: "undo.deleted",
};

type Shown = { kind: "offer"; step: Undoable } | { kind: "result"; undone: UndoneView | null; at: number };

export type Undo = {
  /** Call this with everything that may have moved messages. Once it has ended, that can be undone. */
  offer: (action: Promise<unknown>) => void;
  /** Undoes what was done last. */
  undo: () => void;
  shown: Shown | null;
  dismiss: () => void;
};

export function useUndo(onUndone: (undone: UndoneView) => void, onError: (error: unknown) => void): Undo {
  const [shown, setShown] = useState<Shown | null>(null);
  /** The last step that was offered. Rust also knows those from before this window was opened. */
  const last = useRef<number | null>(null);
  const callbacks = useRef({ onUndone, onError });
  callbacks.current = { onUndone, onError };
  useEffect(() => {
    queryUndo().then(
      (step) => (last.current ??= step?.id ?? 0),
      () => {},
    );
  }, []);
  const offer = useCallback((action: Promise<unknown>) => {
    // Something may have been moved even if not everything could be.
    const look = async () => {
      const step = await queryUndo();
      if (step && step.id > (last.current ?? 0)) {
        last.current = step.id;
        setShown({ kind: "offer", step });
      }
    };
    action.then(look, look).catch(() => {});
  }, []);
  const undo = useCallback(() => {
    // Always the last one, which is also the one that is offered.
    actionUndo(null).then(
      (undone) => {
        setShown({ kind: "result", undone, at: performance.now() });
        if (undone) {
          callbacks.current.onUndone(undone);
        }
      },
      (error: unknown) => callbacks.current.onError(error),
    );
  }, []);
  const dismiss = useCallback(() => setShown(null), []);
  return { offer, undo, shown, dismiss };
}

export function UndoNotice({
  undo: { shown, undo, dismiss },
  onLeave,
}: {
  undo: Undo;
  /** Takes the focus if the button had it. */
  onLeave: () => void;
}) {
  const { t, locale } = useI18n();
  const checkFocus = useKeptFocus("[data-undo]", onLeave);
  useEffect(checkFocus, [shown, checkFocus]);
  const number = (count: number) => count.toLocaleString(locale);
  let text = "";
  if (shown?.kind === "offer") {
    text = t(TEXTS[shown.step.kind], { count: number(shown.step.messages) });
  } else if (shown) {
    const { count = 0, left = 0 } = shown.undone ?? {};
    text =
      shown.undone === null
        ? t("undo.nothing")
        : left > 0
          ? t("undo.partly", { count: number(count), left: number(left) })
          : t("undo.done", { count: number(count) });
  }
  return (
    // It is always there, so that screen readers notice what comes into it.
    <div
      role="status"
      data-undo=""
      className="pointer-events-none absolute inset-x-0 bottom-5 z-45 flex justify-center px-5"
    >
      {shown && (
        <Card
          key={shown.kind === "offer" ? `offer-${shown.step.id}` : `result-${shown.at}`}
          time={shown.kind === "offer" ? OFFER_MS : RESULT_MS}
          onEnd={dismiss}
        >
          <span className="min-w-0 truncate">{text}</span>
          {shown.kind === "offer" && (
            <Button
              variant="soft"
              size="sm"
              title={`${t("undo.undo")} (${undoKey()})`}
              aria-keyshortcuts="Z"
              onClick={undo}
            >
              <Undo2 aria-hidden />
              {t("undo.undo")}
            </Button>
          )}
        </Card>
      )}
    </div>
  );
}

function Card({ time, onEnd, children }: { time: number; onEnd: () => void; children: ReactNode }) {
  const card = useRef<HTMLDivElement>(null);
  const [isHeld, setHeld] = useState(false);
  useLayoutEffect(() => {
    if (card.current) {
      motion.set(card.current, { y: ENTER_Y, o: 0 });
      motion.to(card.current, { y: 0, o: 1 }, springs.settle);
    }
  }, []);
  useEffect(() => {
    if (isHeld) {
      return undefined;
    }
    // From the beginning, so that nobody has to hurry after having looked at it.
    const timer = setTimeout(onEnd, time);
    return () => clearTimeout(timer);
  }, [isHeld, time, onEnd]);
  return (
    <div
      ref={card}
      className="on-card pointer-events-auto flex min-h-11 max-w-full items-center gap-4 rounded-notice bg-list px-4 py-1.5 text-sm shadow-float has-[button]:pr-1.5"
      onPointerEnter={() => setHeld(true)}
      onPointerLeave={(event) => setHeld(event.currentTarget.contains(document.activeElement))}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
    >
      {children}
    </div>
  );
}
