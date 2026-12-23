// Slides in from the left over the window (DESIGN.md section 15.8, "窄窗口"). It is not a <dialog>: the
// buttons of the window and the menus on the page stay usable. Whoever renders it makes everything
// under it `inert` while it is open.
import { useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";

import { DragArea } from "@/components/window-chrome";
import { motion, springs } from "@/motion";
import { platform } from "@/platform";
import { focusPane } from "@/shortcuts";

/** To the left of the window, with its shadow. The width is that of the class below. */
const AWAY = -264 - 48;

const isMenuOpen = () => document.querySelector("[role=menu]") !== null;
const isDialogOpen = () => document.querySelector("dialog[open]:not([data-leaving])") !== null;

/**
 * `onClose` is called for Escape and for a click next to it, but not for those that close a menu or
 * a dialog which was opened from it. Once it is not open anymore, nothing in it can be used, and it
 * is gone when it cannot be seen anymore.
 */
export function Drawer({
  isOpen,
  label,
  onClose,
  children,
}: {
  isOpen: boolean;
  label: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const shade = useRef<HTMLDivElement>(null);
  const [isShown, setShown] = useState(isOpen);
  if (isOpen && !isShown) {
    setShown(true);
  }
  /** Whether it is somewhere on its way, so that it goes on from there. */
  const isIn = useRef(false);
  useLayoutEffect(() => {
    if (!panel.current || !shade.current) {
      return;
    }
    if (isOpen) {
      if (isIn.current) {
        focusPane(panel.current, { preventScroll: true });
      } else {
        isIn.current = true;
        // While it is still in its place, because this scrolls to what gets the focus.
        focusPane(panel.current);
        motion.set(panel.current, { x: AWAY });
        motion.set(shade.current, { o: 0 });
      }
      motion.to(panel.current, { x: 0 }, springs.sheet);
      motion.to(shade.current, { o: 1 }, springs.sheet);
    } else {
      const onRest = () => {
        isIn.current = false;
        setShown(false);
      };
      motion.to(shade.current, { o: 0 }, springs.leave);
      motion.to(panel.current, { x: AWAY }, { ...springs.leave, onRest });
    }
  }, [isOpen]);

  const close = useRef(onClose);
  close.current = onClose;
  /** Whether the click that is under way closes a menu. */
  const closesMenu = useRef(false);
  useEffect(() => {
    if (!isOpen) {
      return;
    }
    // Before the menu hears of it, which is not there yet when this starts to listen.
    const onPress = () => {
      closesMenu.current = isMenuOpen();
    };
    // Wherever the focus is. What had it may be gone.
    const onKeyDown = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !event.defaultPrevented &&
        !event.isComposing &&
        !isMenuOpen() &&
        !isDialogOpen()
      ) {
        event.preventDefault();
        close.current();
      }
    };
    window.addEventListener("pointerdown", onPress, true);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("pointerdown", onPress, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [isOpen]);

  if (!isShown) {
    return null;
  }
  return (
    <div className="absolute inset-0 z-20" inert={!isOpen}>
      <div
        ref={shade}
        data-shade=""
        className="absolute inset-0 bg-shade"
        // It cannot have the focus, so what has it keeps it.
        onMouseDown={(event) => event.preventDefault()}
        onClick={() => {
          if (!closesMenu.current) {
            onClose();
          }
        }}
      />
      {/* Only while it is open: afterwards, what is under it can be used at once. */}
      {isOpen && platform() !== "linux" && (
        <DragArea className="absolute inset-x-0 top-0 h-2.5" />
      )}
      {/* The window cannot be dragged where the drawer is. As in `Dialog`, it is not the one that
          moves that says so. */}
      {isOpen && <div aria-hidden className="no-drag absolute inset-y-0 left-0 w-66" />}
      <div
        ref={panel}
        role="dialog"
        aria-modal
        aria-label={label}
        tabIndex={-1}
        className="on-ground absolute inset-y-0 left-0 w-66 rounded-r-card bg-ground px-2.5 pb-2.5 shadow-float -outline-offset-2"
      >
        {children}
      </div>
    </div>
  );
}
