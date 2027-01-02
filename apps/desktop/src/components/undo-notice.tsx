// Offers to undo the last action on messages or folders. It is on top of everything and not among the notices,
// because it must not resize the list and the message each time.
import { Undo2 } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { actionMoveFolder, actionUndo, queryFolderDestinations, queryUndo } from "@/api";
import type { FolderView } from "@/bindings/FolderView";
import type { Undoable } from "@/bindings/Undoable";
import type { UndoKind } from "@/bindings/UndoKind";
import type { UndoneView } from "@/bindings/UndoneView";
import { Button } from "@/components/ui/button";
import { ownName, paneName, parentOf } from "@/folders";
import { useI18n, type MessageKey } from "@/i18n";
import { motion, springs } from "@/motion";
import { useFolders } from "@/place";
import { undoKey, useKeptFocus } from "@/shortcuts";

/** How long it is shown, unless the pointer or the focus is on it. The keys work longer. */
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
  promotion: "undo.promotion",
  not_promotion: "undo.notPromotion",
};

/** What happens from now on with what the senders of sorted messages send. */
const FUTURE: Partial<Record<UndoKind, { one: MessageKey; several: MessageKey }>> = {
  promotion: { one: "undo.promotionSender", several: "undo.promotionSenders" },
  not_promotion: { one: "undo.notPromotionSender", several: "undo.notPromotionSenders" },
};

/** A folder was moved. Rust only knows how to undo what was done with messages. */
type FolderStep = {
  folder: FolderView;
  /** Where it was, `null` if it was in no other folder, or `undefined` if it cannot return. */
  from: FolderView | null | undefined;
  to: FolderView | null;
  /** The last step with messages when it was moved. Later ones are undone first. */
  after: number;
};
/** As many as Rust remembers of those with messages. */
const FOLDER_STEPS = 20;

async function canReturn({ folder, from }: FolderStep): Promise<boolean> {
  if (from === undefined) {
    return false;
  }
  const { top, folders } = await queryFolderDestinations(folder.id);
  return from ? folders.includes(from.id) : top;
}

type Shown =
  | { kind: "offer"; step: Undoable; senders: readonly string[] }
  | { kind: "result"; undone: UndoneView | null; at: number }
  | { kind: "folder"; step: FolderStep; isOffer: boolean; at: number }
  | { kind: "folder-back"; folder: FolderView; at: number };

export type Undo = {
  /**
   * Call this with everything that may have moved messages, and with the senders for whom it also
   * decides about others.
   */
  offer: (action: Promise<unknown>, senders?: Promise<readonly string[]>) => void;
  /** Call this after a folder was moved. `from` is `undefined` if nothing can be put there. */
  offerFolder: (
    folder: FolderView,
    from: FolderView | null | undefined,
    to: FolderView | null,
  ) => void;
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
  const offer = useCallback((action: Promise<unknown>, about?: Promise<readonly string[]>) => {
    // Something may have been moved even if not everything could be.
    const look = async () => {
      const senders = (await about?.catch(() => [])) ?? [];
      const step = await queryUndo();
      if (step && step.id > (last.current ?? 0)) {
        last.current = step.id;
        setShown({ kind: "offer", step, senders });
      }
    };
    action.then(look, look).catch(() => {});
  }, []);
  const folderSteps = useRef<FolderStep[]>([]);
  const offerFolder = useCallback<Undo["offerFolder"]>((folder, from, to) => {
    const look = async () => {
      const step = { folder, from, to, after: (await queryUndo())?.id ?? 0 };
      const isOffer = await canReturn(step);
      folderSteps.current = [...folderSteps.current, step].slice(-FOLDER_STEPS);
      setShown({ kind: "folder", step, isOffer, at: performance.now() });
    };
    look().catch(() => {});
  }, []);
  const undoFolder = useCallback(async (step: FolderStep) => {
    if (await canReturn(step)) {
      await actionMoveFolder(step.folder.id, step.from?.id ?? null);
      setShown({ kind: "folder-back", folder: step.folder, at: performance.now() });
    } else {
      setShown({ kind: "result", undone: null, at: performance.now() });
    }
  }, []);
  const undoMail = useCallback(() => {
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
  const undo = useCallback(() => {
    if (folderSteps.current.length === 0) {
      undoMail();
      return;
    }
    const look = async () => {
      const last = (await queryUndo())?.id ?? 0;
      const step = folderSteps.current.at(-1);
      if (step && step.after >= last) {
        folderSteps.current.pop();
        await undoFolder(step);
      } else {
        undoMail();
      }
    };
    look().catch((error: unknown) => callbacks.current.onError(error));
  }, [undoFolder, undoMail]);
  const dismiss = useCallback(() => setShown(null), []);
  return { offer, offerFolder, undo, shown, dismiss };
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
  const moved = shown?.kind === "folder" ? shown.step : null;
  const folders = useFolders(moved?.folder.accountId ?? null).data;
  const arrived = useRef<FolderStep | null>(null);
  useEffect(() => {
    if (!moved || !folders) {
      return;
    }
    const now = folders.find(({ id }) => id === moved.folder.id);
    if (now && parentOf(now, folders)?.id === moved.to?.id) {
      arrived.current = moved;
    } else if (arrived.current === moved) {
      // The server has refused it, which a notice under this one explains.
      dismiss();
    }
  }, [moved, folders, dismiss]);
  const number = (count: number) => count.toLocaleString(locale);
  let text = "";
  let future = "";
  if (shown?.kind === "offer") {
    text = t(TEXTS[shown.step.kind], { count: number(shown.step.messages) });
    const { senders } = shown;
    const texts = FUTURE[shown.step.kind];
    if (texts && senders.length > 0) {
      future =
        senders.length === 1 ? t(texts.one, { sender: senders[0] ?? "" }) : t(texts.several);
    }
  } else if (shown?.kind === "folder") {
    const { folder, to } = shown.step;
    text = to
      ? t("undo.folderMoved", { name: ownName(folder), to: paneName(to, t) })
      : t("undo.folderToTop", { name: ownName(folder) });
  } else if (shown?.kind === "folder-back") {
    text = t("undo.folderBack", { name: ownName(shown.folder) });
  } else if (shown) {
    const { count = 0, left = 0 } = shown.undone ?? {};
    text =
      shown.undone === null
        ? t("undo.nothing")
        : left > 0
          ? t("undo.partly", { count: number(count), left: number(left) })
          : t("undo.done", { count: number(count) });
  }
  const isOffer = shown?.kind === "offer" || (shown?.kind === "folder" && shown.isOffer);
  return (
    // It is always there, so that screen readers notice what comes into it.
    <div
      role="status"
      data-undo=""
      className="pointer-events-none absolute inset-x-0 bottom-5 z-45 flex justify-center px-5"
    >
      {shown && (
        <Card
          key={shown.kind === "offer" ? `offer-${shown.step.id}` : `${shown.kind}-${shown.at}`}
          time={isOffer ? OFFER_MS : RESULT_MS}
          onEnd={dismiss}
        >
          <div className="min-w-0">
            <p className="truncate">{text}</p>
            {future && (
              <p className="max-w-110 text-xs text-muted-foreground wrap-anywhere">{future}</p>
            )}
          </div>
          {isOffer && (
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
