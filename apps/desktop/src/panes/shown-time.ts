import { useEffect, useRef, type RefObject } from "react";

import { actionShown } from "@/api";

import { READ_DELAY_MS } from "./read-delay";

/** After this long, the user has certainly looked at a message. */
export const LOOK_MS = 5000;
/** Nothing tells when the focus goes from the frame of a message to another program. */
const TICK_MS = 250;

/**
 * Tells for how long the user has seen a message, which says whether they want what its sender
 * writes. The time does not count while they are in another window.
 */
export function useShownTime(
  id: number,
  isShown: boolean,
  seen: boolean,
  /** Whether it is only shown because the one before it has gone. */
  isNext: RefObject<boolean>,
) {
  const latest = useRef(seen);
  latest.current = seen;
  useEffect(() => {
    if (!isShown) {
      return undefined;
    }
    const wasUnread = !latest.current;
    const cameByItself = isNext.current;
    const start = performance.now();
    let last = start;
    let total = 0;
    let timer: ReturnType<typeof setInterval> | undefined;
    const count = () => {
      const now = performance.now();
      if (document.hasFocus() && document.visibilityState === "visible") {
        // Timers rest while the computer sleeps, and hardly run in the background.
        total += Math.min(now - last, 2 * TICK_MS);
      }
      last = now;
    };
    const end = () => {
      clearInterval(timer);
      timer = undefined;
      // Before that, it is as unread as it was.
      if (performance.now() - start >= READ_DELAY_MS) {
        // It only helps to sort later messages.
        actionShown(id, Math.round(total), cameByItself, wasUnread).catch(() => {});
      }
    };
    timer = setInterval(() => {
      count();
      if (total >= LOOK_MS) {
        end();
      }
    }, TICK_MS);
    return () => {
      if (timer !== undefined) {
        count();
        end();
      }
    };
  }, [id, isShown, isNext]);
}
