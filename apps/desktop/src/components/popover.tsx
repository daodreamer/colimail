// Something small on top of the page, such as a menu.
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";

import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";

/** Where to open it, in pixels from the top left corner of the window. */
export type Place = { x: number; y: number };

/** Marks a menu that is on top of others, which stay open for it. */
const CONTEXT = "data-context-menu";
export const inContextMenu = (target: EventTarget | null): boolean =>
  target instanceof Element && target.closest(`[${CONTEXT}]`) !== null;
/** Whether such a menu is open. It has the focus only for a while. */
export const hasContextMenu = (): boolean => document.querySelector(`[${CONTEXT}]`) !== null;

/**
 * Open as long as it is rendered. The first element that matches `focus` gets the focus, which
 * is returned at the end.
 *
 * It is at the end of the page or dialog, because panes and cards would cut it off. React
 * events still go to where it is rendered.
 */
export function Popover({
  role,
  label,
  describedBy,
  place,
  opener,
  about,
  focus = "button",
  className,
  onKeyDown,
  onClose,
  children,
}: {
  role: "menu" | "dialog";
  label: string;
  /** The ID of something in it that says more. */
  describedBy?: string | undefined;
  place: Place;
  /** A press on it is left to it, so that it can close this again. */
  opener?: Element | null;
  /** What was right-clicked. The popover is shown in the dialog of that. */
  about?: Element;
  focus?: string;
  className?: string;
  /** Escape and Tab close it before this is called. */
  onKeyDown?: (event: KeyboardEvent, element: HTMLElement) => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const outer = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(place);
  const close = useRef(onClose);
  close.current = onClose;

  // Before painting, so that it does not jump if there is no room. Its content can change.
  useLayoutEffect(() => {
    const element = outer.current;
    if (!element) {
      return;
    }
    const { width, height } = element.getBoundingClientRect();
    // A popover of a button does not touch the edge. A menu is where the mouse is.
    const edge = opener ? 8 : 0;
    const next = {
      x: Math.max(0, Math.min(place.x, window.innerWidth - width - edge)),
      y: Math.max(0, Math.min(place.y, window.innerHeight - height - edge)),
    };
    setPosition((now) => (now.x === next.x && now.y === next.y ? now : next));
  }, [place, opener, children]);
  useLayoutEffect(() => {
    if (surface.current) {
      motion.set(surface.current, { s: 0.92, o: 0 });
      motion.to(surface.current, { s: 1, o: 1 }, springs.pop);
    }
  }, []);
  // The keys only work with the focus inside, and the focused element can become disabled.
  useEffect(() => {
    const element = outer.current;
    const active = document.activeElement;
    if (element?.contains(active) && active?.matches(":disabled")) {
      (element.querySelector<HTMLElement>(focus) ?? element).focus();
    }
  }, [children, focus]);
  useEffect(() => {
    const before = document.activeElement;
    (outer.current?.querySelector<HTMLElement>(focus) ?? outer.current)?.focus();
    const onPress = (event: Event) => {
      const target = event.target as Node;
      if (
        !outer.current?.contains(target) &&
        !opener?.contains(target) &&
        !inContextMenu(target)
      ) {
        close.current();
      }
    };
    const onLeave = () => close.current();
    window.addEventListener("pointerdown", onPress, true);
    window.addEventListener("resize", onLeave);
    window.addEventListener("blur", onLeave);
    return () => {
      window.removeEventListener("pointerdown", onPress, true);
      window.removeEventListener("resize", onLeave);
      window.removeEventListener("blur", onLeave);
      // Unless something else has taken it, such as a dialog that an item has opened.
      if (before instanceof HTMLElement && document.activeElement === document.body) {
        before.focus();
      }
    };
  }, []);

  return createPortal(
    // React decides where this is, and `motion` moves the element inside.
    <div
      ref={outer}
      role={role}
      tabIndex={-1}
      {...(about && { [CONTEXT]: "" })}
      aria-label={label}
      aria-describedby={describedBy}
      className={cn("on-card no-drag fixed z-50 w-max max-w-full rounded-menu text-sm", className)}
      style={{ left: position.x, top: position.y }}
      onKeyDown={(event) => {
        // The shortcuts of the window are not for this.
        event.stopPropagation();
        if (event.nativeEvent.isComposing) {
          return;
        }
        if (event.key === "Escape" || event.key === "Tab") {
          event.preventDefault();
          onClose();
        } else {
          onKeyDown?.(event, event.currentTarget);
        }
      }}
      onMouseDown={(event) => {
        // Its edge cannot have the focus, and the keys only work with it.
        if (!(event.target as Element).closest("button, input")) {
          event.preventDefault();
        }
      }}
      onContextMenu={(event) => {
        // A field in it has the usual menu.
        if (!(event.target as Element).closest("input")) {
          event.preventDefault();
        }
        event.stopPropagation();
      }}
    >
      <div
        ref={surface}
        role="none"
        className="rounded-menu border bg-background p-1 shadow-float"
        // It grows out of the place where it was opened.
        style={{ transformOrigin: `${place.x - position.x}px ${place.y - position.y}px` }}
      >
        {children}
      </div>
    </div>,
    // A dialog is above everything else, and the only thing that can be used.
    (opener ?? about)?.closest("dialog") ?? document.body,
  );
}

/** The arrow keys, Home and End move between the buttons, `columns` of them in each row. */
export function moveBetweenButtons(event: KeyboardEvent, element: HTMLElement, columns = 1): void {
  const buttons = [...element.querySelectorAll<HTMLElement>("button:not(:disabled)")].filter(
    (button) => !button.closest("[inert]"),
  );
  const index = buttons.indexOf(document.activeElement as HTMLElement);
  const count = buttons.length;
  const sideways = columns > 1 ? { ArrowRight: index + 1, ArrowLeft: index - 1 } : {};
  const targets: Record<string, number | undefined> = {
    ArrowDown: columns > 1 ? Math.min(index + columns, count - 1) : index + 1,
    ArrowUp: columns > 1 ? Math.max(index - columns, 0) : index - 1,
    ...sideways,
    Home: 0,
    End: count - 1,
  };
  const next = targets[event.key];
  if (next !== undefined && count > 0) {
    event.preventDefault();
    buttons[(next + count) % count]?.focus();
  }
}
