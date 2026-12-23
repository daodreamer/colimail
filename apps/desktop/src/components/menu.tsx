// A small menu of actions, opened by a button or by a click with the other mouse button.
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";

export type MenuItem = { label: string; onChoose: () => void };

/** Where to open it, in pixels from the top left corner of the window. */
export type MenuPlace = { x: number; y: number };

/**
 * It is open as long as it is rendered. The focus returns to where it was when it closes.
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
  return (
    <div
      ref={menu}
      role="menu"
      aria-label={label}
      className="on-card fixed z-50 min-w-36 rounded-menu border bg-background p-1 text-sm shadow-float"
      style={{ left: position.x, top: position.y }}
      onKeyDown={onKeyDown}
      onContextMenu={(event) => {
        event.preventDefault();
        event.stopPropagation();
      }}
    >
      {items.map((item) => (
        <button
          key={item.label}
          type="button"
          role="menuitem"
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
  );
}
