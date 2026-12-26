import { useEffect, useRef, useState } from "react";

import { inContextMenu } from "@/components/popover";
import { cn } from "@/lib/utils";

/**
 * Shows the HTML of a message, or of one that is quoted. The sandbox forbids scripts, forms and
 * access to the application; `allow-popups` lets links ask for a new window, which Rust answers.
 * Never add `allow-scripts` or `allow-same-origin` (DESIGN.md section 7).
 */
export function MessageFrame({
  title,
  address,
  className,
}: {
  title: string;
  address: string;
  /** For what is around the frame, which cuts off its corners. */
  className?: string;
}) {
  const frame = useRef<HTMLIFrameElement>(null);
  const showsFocus = useFrameFocus(frame);
  return (
    <div
      data-focused={showsFocus || undefined}
      className={cn(
        "relative flex min-h-0 flex-1 flex-col overflow-hidden",
        // Over the page, which may have any colour, so there is a second line next to the ring.
        "after:pointer-events-none after:absolute after:inset-0 after:rounded-[inherit]",
        "data-focused:after:shadow-[inset_0_0_0_4px_var(--background)]",
        "data-focused:after:outline-2 data-focused:after:-outline-offset-2 data-focused:after:outline-ring",
        className,
      )}
    >
      <iframe
        ref={frame}
        // A new frame for each address leaves no history behind.
        key={address}
        title={title}
        src={address}
        sandbox="allow-popups"
        referrerPolicy="no-referrer"
        // The page is always light. In another scheme, browsers make the frame opaque.
        className="min-h-0 w-full flex-1 border-0 bg-mail [color-scheme:light]"
      />
    </div>
  );
}

/**
 * Whether the focus went into the frame with a key. Browsers do not tell: a frame never matches
 * `:focus-visible`. But the window loses the focus to it, right after the key.
 */
function useFrameFocus(frame: { current: HTMLIFrameElement | null }): boolean {
  const [showsFocus, setShowsFocus] = useState(false);
  useEffect(() => {
    let isTab = false;
    // A menu only borrows the focus. Afterwards everything is as it was.
    let isShown = false;
    let wasShown = false;
    const show = (shows: boolean) => {
      isShown = shows;
      setShowsFocus(shows);
    };
    const onKeyDown = ({ key }: KeyboardEvent) => {
      isTab = key === "Tab";
    };
    // The focus went somewhere else in this page, or out of it at its end.
    const onOther = () => {
      isTab = false;
      wasShown = false;
      show(false);
    };
    // Comes right before the page says what has the focus.
    const onFocus = () => {
      const before = isShown;
      onOther();
      wasShown = before;
    };
    const onFocusIn = ({ target }: FocusEvent) => {
      const before = wasShown || isShown;
      onOther();
      wasShown = before && inContextMenu(target);
    };
    const onBlur = () => {
      show((isTab || wasShown) && document.activeElement === frame.current);
      isTab = false;
      wasShown = false;
    };
    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("focusin", onFocusIn);
    window.addEventListener("focus", onFocus);
    window.addEventListener("pointerdown", onOther, true);
    window.addEventListener("blur", onBlur);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("focusin", onFocusIn);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("pointerdown", onOther, true);
      window.removeEventListener("blur", onBlur);
    };
  }, [frame]);
  return showsFocus;
}
