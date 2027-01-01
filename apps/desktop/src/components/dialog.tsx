// The only modal dialog. The <dialog> fills the window and does not move. `showModal` disables
// everything outside of it, so it has the buttons of the window as well.
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type PointerEvent,
  type ReactNode,
  type RefObject,
  type SyntheticEvent,
} from "react";
import { X } from "lucide-react";
import { createPortal } from "react-dom";

import { drag, fall, restore, rise, type Sheet } from "@/components/sheet-motion";
import { Button } from "@/components/ui/button";
import { DragArea, WindowControls } from "@/components/window-chrome";
import { useI18n } from "@/i18n";
import { finishOnKey } from "@/leaving";
import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";
import { platform } from "@/platform";

type Listen = (work: () => void) => () => void;
const LeaveContext = createContext<Listen | null>(null);

/**
 * Calls `work` as soon as the surrounding dialog starts to close. The component stays until the
 * dialog is invisible.
 */
export function useOnLeave(work: () => void): void {
  const listen = useContext(LeaveContext);
  const latest = useRef(work);
  latest.current = work;
  useEffect(() => listen?.(() => latest.current()), [listen]);
}

const PlaceContext = createContext<HTMLElement | null>(null);

/**
 * The buttons of the surrounding dialog, which stay in view below the content. They are not
 * inside of the form in the page, so a submit button needs its ID as `form`.
 */
export function Actions({ children }: { children: ReactNode }) {
  const place = useContext(PlaceContext);
  return (
    place &&
    createPortal(
      <div className="flex flex-wrap items-center justify-end gap-2">{children}</div>,
      place,
    )
  );
}

/** Scrolls the element with this ref into view when its text changes. */
export function useInView<T extends HTMLElement>(news: string | null) {
  const element = useRef<T>(null);
  useEffect(() => {
    if (news !== null) {
      element.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [news]);
  return element;
}

/** Disabled elements lose the focus. This gives it back, unless something else has it. */
export function useFocusBack(isBusy: boolean): void {
  const used = useRef<Element | null>(null);
  useLayoutEffect(() => {
    if (isBusy) {
      // The browser only takes it away when it draws the page.
      used.current = document.activeElement;
    } else if (used.current instanceof HTMLElement && document.activeElement === document.body) {
      used.current.focus({ preventScroll: true });
    }
  }, [isBusy]);
}

/** An error. It scrolls into view, because the content can be longer than the window. */
export function ErrorText({ id, children }: { id?: string; children: string }) {
  const element = useInView<HTMLParagraphElement>(children);
  return (
    <p ref={element} id={id} role="alert" className="text-destructive">
      {children}
    </p>
  );
}

/**
 * Keeps the subject of a dialog while it closes, for dialogs that open by themselves. Use `key`
 * for the dialog and `done` for its `onClose`, so that another question gets a new dialog.
 */
export function useAsked<T>() {
  const [asked, setAsked] = useState<{ about: T; key: number } | null>(null);
  const next = useRef(0);
  const ask = useCallback((about: T) => setAsked({ about, key: next.current++ }), []);
  const key = asked?.key;
  const done = () => setAsked((now) => (now?.key === key ? null : now));
  return { asked: asked?.about ?? null, key, ask, done };
}

/**
 * Also returns the focus. The browser does not do that for the frame of a message, nor for an
 * element that has moved in the page meanwhile.
 */
function closeModal(dialog: HTMLDialogElement | null, before: Element | null): void {
  dialog?.close();
  if (before instanceof HTMLElement && document.activeElement === document.body) {
    before.focus({ preventScroll: true });
  }
}

/** Much longer than the fade. Then it closes even if there are no frames. */
const PATIENCE_MS = 1000;

/** What can have the focus at first. Of radio buttons, the chosen one. */
const USABLE = [
  "button:not(:disabled)",
  "input:not(:disabled, [type=radio]:not(:checked))",
  "select:not(:disabled)",
  "a[href]",
].join();

const WIDTHS = { ask: "w-[26rem]", form: "w-[30rem]" } as const;

/**
 * Open as long as it is rendered. The children get a function that closes it, as Escape does.
 * `onClose` is called when it is invisible, and has to remove it. Its buttons are in {@link
 * Actions}.
 *
 * A sheet comes up from the bottom instead. It has a bar with a close button, can be pulled
 * down, and has no {@link Actions}.
 */
export function Dialog({
  title,
  kind = "ask",
  behind,
  closesOnShade = kind === "sheet",
  isPlain = false,
  hasOwnScroll = false,
  onLeave,
  onClose,
  children,
}: {
  title: string;
  kind?: keyof typeof WIDTHS | "sheet";
  /** What steps back while a sheet is up. The dialog must not be inside of it. */
  behind?: RefObject<HTMLElement | null>;
  /** Whether a click next to it closes it. Only if nothing can be lost. */
  closesOnShade?: boolean;
  /** Without any animation, for when something is wrong with the page. */
  isPlain?: boolean;
  /** Whether something inside scrolls by itself, so that the content as a whole does not. */
  hasOwnScroll?: boolean;
  /** Called when it starts to close, for what cannot wait. */
  onLeave?: () => void;
  onClose: () => void;
  children: (close: () => void) => ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const shade = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const phase = useRef<"open" | "leaving" | "closed">("open");
  const forget = useRef(() => {});
  /** Ends the drag that is under way. */
  const letGo = useRef(() => {});
  const isSheet = kind === "sheet";
  const { t } = useI18n();
  const latest = useRef({ onLeave, onClose });
  latest.current = { onLeave, onClose };
  const [listeners] = useState(() => new Set<() => void>());
  const [listen] = useState<Listen>(() => (work: () => void) => {
    listeners.add(work);
    return () => listeners.delete(work);
  });
  const titleId = useId();
  /** What had the focus until it was opened. */
  const before = useRef<Element | null>(null);
  // Always there, so that the first focus can go to a button in it.
  const [place] = useState(() => document.createElement("div"));
  const [putPlace] = useState(() => (around: HTMLElement | null) => around?.append(place));

  /** Everything that moves, if this is a sheet that is in the page. */
  const sheet = (): Sheet | null =>
    isSheet && panel.current && shade.current
      ? { panel: panel.current, shade: shade.current, behind: behind?.current ?? null }
      : null;

  /** Returns whether it was open. */
  const leave = () => {
    if (phase.current !== "open") {
      return false;
    }
    phase.current = "leaving";
    letGo.current();
    for (const work of [...listeners]) {
      work();
    }
    latest.current.onLeave?.();
    return true;
  };
  const finish = () => {
    leave();
    if (phase.current === "closed") {
      return;
    }
    phase.current = "closed";
    forget.current();
    // Before the next layout, when Windows learns where it can be dragged.
    restore(behind?.current ?? null);
    closeModal(dialog.current, before.current);
    latest.current.onClose();
  };
  /** `v` is the speed that a sheet already has. */
  const leaveWith = (v?: number) => {
    if (!leave()) {
      return;
    }
    if (!isPlain && dialog.current && panel.current && shade.current) {
      dialog.current.dataset.leaving = "";
      const { activeElement } = document;
      if (activeElement instanceof HTMLElement && panel.current.contains(activeElement)) {
        activeElement.blur();
      }
      panel.current.inert = true;
      const stop = finishOnKey(finish);
      const timer = setTimeout(finish, PATIENCE_MS);
      forget.current = () => {
        stop();
        clearTimeout(timer);
      };
      try {
        const moving = sheet();
        if (moving) {
          fall(moving, v, finish);
        } else {
          motion.to(shade.current, { o: 0 }, springs.dismiss);
          motion.to(panel.current, { s: 0.97, o: 0 }, { ...springs.dismiss, onRest: finish });
        }
        return;
      } catch (error) {
        // It has to close whatever happens.
        reportError(error);
      }
    }
    finish();
  };
  const close = () => leaveWith();
  const pull = (event: PointerEvent) => {
    const moving = sheet();
    const isFree = !(event.target as Element).closest("button");
    if (moving && isFree && event.button === 0 && event.isPrimary && phase.current === "open") {
      letGo.current();
      letGo.current = drag(moving, event.nativeEvent, leaveWith);
    }
  };

  // Not earlier: a menu that has opened this returns the focus first.
  useEffect(() => {
    const element = dialog.current;
    if (!element) {
      return;
    }
    phase.current = "open";
    before.current = document.activeElement;
    element.showModal();
    // The browser would take the content itself if that can be scrolled.
    const usable = [...(panel.current?.querySelectorAll<HTMLElement>(USABLE) ?? [])];
    // The first button is the one in the bar of a sheet, which is not what the sheet is about.
    const inContent = usable.filter((one) => !one.closest("[data-bar]"));
    for (const first of inContent.length > 0 ? inContent : usable) {
      first.focus();
      // What is folded away cannot have it.
      if (document.activeElement === first) {
        break;
      }
    }
    const moved = [shade.current, panel.current];
    if (!isPlain && moved[0] && moved[1]) {
      const moving = sheet();
      try {
        if (moving) {
          rise(moving);
          return;
        }
        motion.set(moved[0], { o: 0 });
        motion.to(moved[0], { o: 1 }, springs.pop);
        motion.set(moved[1], { s: 0.94, o: 0 });
        motion.to(moved[1], { s: 1, o: 1 }, springs.pop);
      } catch (error) {
        reportError(error);
        for (const one of [...moved, moving?.behind]) {
          one?.removeAttribute("style");
        }
      }
    }
    // Only when it appears.
  }, []);
  // Before it is taken out of the page, so that the focus still returns.
  useLayoutEffect(() => {
    const element = dialog.current;
    const window = behind?.current ?? null;
    return () => {
      phase.current = "closed";
      forget.current();
      letGo.current();
      restore(window);
      closeModal(element, before.current);
    };
  }, []);

  /** What was clicked twice only counts once. */
  const refuse = (event: SyntheticEvent) => {
    if (phase.current !== "open") {
      event.preventDefault();
      event.stopPropagation();
    }
  };
  return (
    <dialog
      ref={dialog}
      aria-labelledby={titleId}
      // Not `overflow-hidden`, which can still be scrolled: WebKit scrolls to the focus while a
      // sheet is below the window.
      className="fixed inset-0 m-0 size-full max-h-none max-w-none overflow-clip bg-transparent p-0 text-foreground backdrop:bg-transparent"
      onCancel={(event) => {
        // React also reports what happens to a dialog that was opened from this one.
        if (event.target === event.currentTarget) {
          event.preventDefault();
          close();
        }
      }}
      onClose={(event) => {
        // The browser closes it without asking if Escape is pressed twice.
        if (event.target === event.currentTarget && !event.currentTarget.open) {
          finish();
        }
      }}
    >
      <div
        ref={shade}
        data-shade=""
        className="absolute inset-0 bg-shade"
        onClick={closesOnShade ? close : undefined}
      />
      {platform() !== "linux" && <DragArea className="absolute inset-x-0 top-0 h-14" />}
      <div
        className={cn(
          "pointer-events-none absolute inset-0 flex justify-center",
          isSheet ? "items-end px-3" : "items-center p-8",
        )}
      >
        <div
          className={cn(
            "pointer-events-auto relative flex max-w-full flex-col",
            isSheet
              ? "h-[min(40rem,100%-2.75rem)] w-180"
              : cn("max-h-full", WIDTHS[kind]),
          )}
        >
          {/* Excludes this area from dragging the window. Not on the panel, which moves without
              a new layout and would also count what is scrolled out of view. */}
          <div aria-hidden className="no-drag absolute inset-0" />
          <div
            ref={panel}
            className={cn(
              "on-card relative flex min-h-0 flex-col overflow-hidden wrap-anywhere",
              isSheet
                ? // It goes on below, for when it is pulled up.
                  "flex-1 rounded-t-sheet bg-sheet shadow-[0_4rem_0_var(--sheet)] dark:border dark:border-b-0"
                : "rounded-dialog border bg-background pb-5.5 shadow-float",
            )}
            onClickCapture={refuse}
            onSubmitCapture={refuse}
          >
            {isSheet ? (
              <div
                data-bar=""
                className="relative flex h-14.5 shrink-0 touch-none items-center gap-4 pt-2 pr-3 pl-6 select-none"
                onPointerDown={pull}
                // The focus stays where it is.
                onMouseDown={(event) => event.preventDefault()}
              >
                <div
                  aria-hidden
                  className="absolute top-2 left-1/2 h-1.25 w-10 -translate-x-1/2 rounded-full bg-input"
                />
                <h2 id={titleId} className="min-w-0 flex-1 truncate text-lg font-semibold">
                  {title}
                </h2>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("settings.close")}
                  aria-keyshortcuts="Escape"
                  title={`${t("settings.close")} (Esc)`}
                  onClick={close}
                >
                  <X />
                </Button>
              </div>
            ) : (
              <h2 id={titleId} className="shrink-0 px-5.5 pt-5.5 pb-2 text-lg font-semibold">
                {title}
              </h2>
            )}
            {/* The space keeps focus outlines in view. The content fades out where it goes on
                below. */}
            <div
              className={cn(
                "relative min-h-0",
                isSheet ? "flex-1 px-5 pt-1 pb-6" : "px-5.5 pt-1 pb-3",
                isSheet && "scroll-py-3 overflow-y-auto -outline-offset-2",
                !isSheet && hasOwnScroll && "flex flex-col gap-2",
                !isSheet &&
                  !hasOwnScroll &&
                  "scroll-py-3 space-y-3 overflow-y-auto [mask-image:linear-gradient(to_top,transparent,black_0.75rem)] -outline-offset-2",
              )}
            >
              <LeaveContext value={listen}>
                <PlaceContext value={place}>{children(close)}</PlaceContext>
              </LeaveContext>
            </div>
            {!isSheet && <div ref={putPlace} data-actions="" className="shrink-0 px-5.5 pt-2" />}
          </div>
        </div>
      </div>
      <WindowControls />
    </dialog>
  );
}
