// The only modal dialog (DESIGN.md section 15.14). The <dialog> itself fills the window and does not
// move: `showModal` makes everything outside of it unusable, so the buttons of the window have to be
// in it once more.
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
  type SyntheticEvent,
} from "react";

import { DragArea, WindowControls } from "@/components/window-chrome";
import { finishOnKey } from "@/leaving";
import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";
import { platform } from "@/platform";

type Listen = (work: () => void) => () => void;
const LeaveContext = createContext<Listen | null>(null);

/**
 * Calls `work` as soon as the dialog around this component starts to close. The component itself is
 * there until the dialog cannot be seen anymore.
 */
export function useOnLeave(work: () => void): void {
  const listen = useContext(LeaveContext);
  const latest = useRef(work);
  latest.current = work;
  useEffect(() => listen?.(() => latest.current()), [listen]);
}

/**
 * What a dialog is about, for dialogs that something else than the user can open: another question may
 * come up while the last one is still on its way out. Use `key` for the dialog, so that it is a new
 * one, and `done` for its `onClose`, which leaves the next question alone.
 */
export function useAsked<T>() {
  const [asked, setAsked] = useState<{ about: T; key: number } | null>(null);
  const next = useRef(0);
  const ask = useCallback((about: T) => setAsked({ about, key: next.current++ }), []);
  const key = asked?.key;
  const done = () => setAsked((now) => (now?.key === key ? null : now));
  return { asked: asked?.about ?? null, key, ask, done };
}

/** Much longer than it takes to fade. Then it closes even if there are no frames. */
const PATIENCE_MS = 1000;

/** What can have the focus at first. Of radio buttons, that is the one that is chosen. */
const USABLE = [
  "button:not(:disabled)",
  "input:not(:disabled, [type=radio]:not(:checked))",
  "select:not(:disabled)",
  "a[href]",
].join();

const WIDTHS = { ask: "w-[26rem]", form: "w-[30rem]" } as const;

/**
 * It is open as long as it is rendered. The children get a function that closes it, as Escape does.
 * From then on nothing in it can be used. `onClose` is called when it is gone, and has to take it
 * out of the page.
 */
export function Dialog({
  title,
  kind = "ask",
  closesOnShade = false,
  isPlain = false,
  onLeave,
  onClose,
  footer,
  children,
}: {
  title: string;
  kind?: keyof typeof WIDTHS;
  /** Whether a click next to it closes it. Only if nothing can be lost. */
  closesOnShade?: boolean;
  /** Without any animation, for when something is wrong with the page. */
  isPlain?: boolean;
  /** Called when it starts to close, for what cannot wait. */
  onLeave?: () => void;
  onClose: () => void;
  /** Always in view, below the content. */
  footer?: (close: () => void) => ReactNode;
  children: (close: () => void) => ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const shade = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const phase = useRef<"open" | "leaving" | "closed">("open");
  const forget = useRef(() => {});
  const latest = useRef({ onLeave, onClose });
  latest.current = { onLeave, onClose };
  const [listeners] = useState(() => new Set<() => void>());
  const [listen] = useState<Listen>(() => (work: () => void) => {
    listeners.add(work);
    return () => listeners.delete(work);
  });
  const titleId = useId();

  /** Returns whether it was open until now. */
  const leave = () => {
    if (phase.current !== "open") {
      return false;
    }
    phase.current = "leaving";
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
    // This also gives the focus back.
    dialog.current?.close();
    latest.current.onClose();
  };
  const close = () => {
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
        motion.to(shade.current, { o: 0 }, springs.dismiss);
        motion.to(panel.current, { s: 0.97, o: 0 }, { ...springs.dismiss, onRest: finish });
        return;
      } catch (error) {
        // It has to close whatever happens.
        reportError(error);
      }
    }
    finish();
  };

  // Not earlier: a menu that has opened this returns the focus first, and it has to return there.
  useEffect(() => {
    const element = dialog.current;
    if (!element) {
      return;
    }
    phase.current = "open";
    element.showModal();
    // The browser would take the content itself if that can be scrolled.
    panel.current?.querySelector<HTMLElement>(USABLE)?.focus();
    const moved = [shade.current, panel.current];
    if (!isPlain && moved[0] && moved[1]) {
      try {
        motion.set(moved[0], { o: 0 });
        motion.to(moved[0], { o: 1 }, springs.pop);
        motion.set(moved[1], { s: 0.94, o: 0 });
        motion.to(moved[1], { s: 1, o: 1 }, springs.pop);
      } catch (error) {
        reportError(error);
        for (const one of moved) {
          one?.removeAttribute("style");
        }
      }
    }
    // Only when it appears.
  }, []);
  // Before it is taken out of the page, so that the focus still returns.
  useLayoutEffect(() => {
    const element = dialog.current;
    return () => {
      phase.current = "closed";
      forget.current();
      element?.close();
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
      className="fixed inset-0 m-0 size-full max-h-none max-w-none overflow-hidden bg-transparent p-0 text-foreground backdrop:bg-transparent"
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
      {platform() !== "linux" && <DragArea className="absolute inset-x-0 top-0 h-10" />}
      <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-8">
        <div
          className={cn(
            "pointer-events-auto relative flex max-h-full max-w-full flex-col",
            WIDTHS[kind],
          )}
        >
          {/* The window cannot be dragged here. It is not the panel that says so: that one moves
              without a new layout, and what is scrolled out of view in it would count as well. */}
          <div aria-hidden className="no-drag absolute inset-0" />
          <div
            ref={panel}
            className="on-card relative flex min-h-0 flex-col overflow-hidden rounded-dialog border bg-background shadow-float"
            onClickCapture={refuse}
            onSubmitCapture={refuse}
          >
            <h2 id={titleId} className="shrink-0 px-5.5 pt-5.5 pb-2 text-lg font-semibold">
              {title}
            </h2>
            {/* The space around the content also keeps its focus outlines in view. */}
            <div
              className={cn(
                "relative min-h-0 overflow-y-auto px-5.5 pt-1 pb-5.5",
                // The buttons of the forms for accounts cover its end, but not what has the focus.
                kind === "form" && "scroll-pb-20",
              )}
            >
              <LeaveContext value={listen}>{children(close)}</LeaveContext>
            </div>
            {footer && <div className="shrink-0 px-5.5 pt-4 pb-5.5">{footer(close)}</div>}
          </div>
        </div>
      </div>
      <WindowControls />
    </dialog>
  );
}
