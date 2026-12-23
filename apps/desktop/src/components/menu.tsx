// A small menu of actions, opened by a button or by a click with the other mouse button.
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";

import { motion, springs } from "@/motion";

export type MenuItem = {
  label: string;
  /** Says more than the label to those who do not see where the menu belongs. */
  name?: string;
  onChoose: () => void;
};

/** Where to open it, in pixels from the top left corner of the window. */
export type MenuPlace = { x: number; y: number };

/**
 * It is open as long as it is rendered. The focus returns to where it was when it closes.
 *
 * It is at the end of the page, because panes and cards cut off what is inside of them, and those
 * that move would take it along. For React it is still where it is rendered, so its events also go
 * to what is around that.
 */
export function Menu({
  label,
  items,
  place,
  onClose,
}: {
  label: string;
  items: readonly MenuItem[];
  place: MenuPlace;
  onClose: () => void;
}) {
  const menu = useRef<HTMLDivElement>(null);
  const surface = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(place);
  const close = useRef(onClose);
  close.current = onClose;

  // Before it is painted, so that it does not jump if there is no room.
  useLayoutEffect(() => {
    const element = menu.current;
    if (element) {
      const { width, height } = element.getBoundingClientRect();
      setPosition({
        x: Math.max(0, Math.min(place.x, window.innerWidth - width)),
        y: Math.max(0, Math.min(place.y, window.innerHeight - height)),
      });
    }
  }, [place]);
  useLayoutEffect(() => {
    if (surface.current) {
      motion.set(surface.current, { s: 0.92, o: 0 });
      motion.to(surface.current, { s: 1, o: 1 }, springs.pop);
    }
  }, []);
  useEffect(() => {
    const before = document.activeElement;
    menu.current?.querySelector("button")?.focus();
    const onPress = (event: Event) => {
      if (!menu.current?.contains(event.target as Node)) {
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

  const onKeyDown = (event: KeyboardEvent) => {
    // The shortcuts of the window are not for the menu.
    event.stopPropagation();
    const buttons = [...(menu.current?.querySelectorAll("button") ?? [])];
    const index = buttons.indexOf(document.activeElement as HTMLButtonElement);
    const next = {
      ArrowDown: (index + 1) % buttons.length,
      ArrowUp: (index - 1 + buttons.length) % buttons.length,
      Home: 0,
      End: buttons.length - 1,
    }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      buttons[next]?.focus();
    } else if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      onClose();
    }
  };
  return createPortal(
    // React decides where this is, and `motion` moves the element inside (rule U-3).
    <div
      ref={menu}
      role="menu"
      aria-label={label}
      className="on-card fixed z-50 w-max max-w-full min-w-36 text-sm"
      style={{ left: position.x, top: position.y }}
      onKeyDown={onKeyDown}
      onMouseDown={(event) => {
        // Its edge cannot have the focus. Without the focus, the keys would not work any more.
        if (!(event.target as Element).closest("button")) {
          event.preventDefault();
        }
      }}
      onContextMenu={(event) => {
        event.preventDefault();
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
        {items.map((item) => (
          <button
            key={item.label}
            type="button"
            role="menuitem"
            aria-label={item.name}
            tabIndex={-1}
            className="block w-full rounded-item px-3 py-1.5 text-left -outline-offset-2 hover:bg-accent focus:bg-accent"
            onClick={() => {
              onClose();
              item.onChoose();
            }}
          >
            {item.label}
          </button>
        ))}
      </div>
    </div>,
    document.body,
  );
}
