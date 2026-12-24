// How the card of a `StatePage` moves. The page of an error does not use this.
import { useLayoutEffect, useRef, type RefObject } from "react";

import { motion, springs } from "@/motion";

/** How far below its place it starts. */
const ENTER_Y = 24;
/** In pixels per second. */
const SHAKE_SPEED = 900;

/** The card with this ref comes in when it appears. */
export function useCardEntrance(): RefObject<HTMLDivElement | null> {
  const card = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (card.current) {
      motion.set(card.current, { y: ENTER_Y, o: 0 });
      motion.to(card.current, { y: 0, o: 1 }, springs.enter);
    }
  }, []);
  return card;
}

/** Shakes its head: what was entered is wrong. */
export function shake(card: HTMLElement): void {
  motion.to(card, { x: 0 }, { ...springs.shake, v: { x: SHAKE_SPEED } });
}
