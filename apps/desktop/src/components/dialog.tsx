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
import { createPortal } from "react-dom";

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

const PlaceContext = createContext<HTMLElement | null>(null);

/**
 * The buttons of the dialog around this, which stay in view below the content however long that is.
 * They can be anywhere in what the dialog shows, so whoever knows what they do has them. In the page
 * they are not inside of the form there, so a button that submits it needs its ID as `form`.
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

/** Scrolls the element with this ref into view when there is something new to say in it. */
export function useInView<T extends HTMLElement>(news: string | null) {
  const element = useRef<T>(null);
  useEffect(() => {
    if (news !== null) {
      element.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [news]);
  return element;
}

/** What cannot be used for a while loses the focus. This gives it back, unless something else has it. */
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

/** What has gone wrong. It must not go unnoticed because the content is longer than the window. */
export function ErrorText({ id, children }: { id?: string; children: string }) {
  const element = useInView<HTMLParagraphElement>(children);
  return (
    <p ref={element} id={id} role="alert" className="text-destructive">
      {children}
    </p>
  );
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
 * out of the page. Its buttons are in {@link Actions}.
 */
export function Dialog({
  title,
  kind = "ask",
  closesOnShade = false,
  isPlain = false,
  hasOwnScroll = false,
  onLeave,
  onClose,
  children,
}: {
  title: string;
  kind?: keyof typeof WIDTHS;
  /** Whether a click next to it closes it. Only if nothing can be lost. */
  closesOnShade?: boolean;
  /** Without any animation, for when something is wrong with the page. */
  isPlain?: boolean;
  /** Whether something in it scrolls, below what stays in view. Then the content as a whole does not. */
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
  const latest = useRef({ onLeave, onClose });
  latest.current = { onLeave, onClose };
  const [listeners] = useState(() => new Set<() => void>());
  const [listen] = useState<Listen>(() => (work: () => void) => {
    listeners.add(work);
    return () => listeners.delete(work);
  });
  const titleId = useId();
  // It is there from the start, so that the first focus can go to a button in it.
  const [place] = useState(() => document.createElement("div"));
  const [putPlace] = useState(() => (around: HTMLElement | null) => around?.append(place));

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
    for (const first of panel.current?.querySelectorAll<HTMLElement>(USABLE) ?? []) {
      first.focus();
      // What is folded away cannot have it.
      if (document.activeElement === first) {
        break;
      }
    }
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
      {platform() !== "linux" && <DragArea className="absolute inset-x-0 top-0 h-14" />}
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
            className="on-card relative flex min-h-0 flex-col overflow-hidden rounded-dialog border bg-background pb-5.5 wrap-anywhere shadow-float"
            onClickCapture={refuse}
            onSubmitCapture={refuse}
          >
            <h2 id={titleId} className="shrink-0 px-5.5 pt-5.5 pb-2 text-lg font-semibold">
              {title}
            </h2>
            {/* The space around the content also keeps its focus outlines in view. Where it goes on below,
                it fades out, or a field would look as if it was cut in two. */}
            <div
              className={cn(
                "relative min-h-0 px-5.5 pt-1 pb-3",
                hasOwnScroll
                  ? "flex flex-col gap-2"
                  : "scroll-py-3 space-y-3 overflow-y-auto [mask-image:linear-gradient(to_top,transparent,black_0.75rem)] -outline-offset-2",
              )}
            >
              <LeaveContext value={listen}>
                <PlaceContext value={place}>{children(close)}</PlaceContext>
              </LeaveContext>
            </div>
            <div ref={putPlace} data-actions="" className="shrink-0 px-5.5 pt-2" />
          </div>
        </div>
      </div>
      <WindowControls />
    </dialog>
  );
}
