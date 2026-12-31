// How the rows of a message list move. It compares the rendered rows before and after a change by
// arithmetic, without measuring anything, and does nothing while the list scrolls.
import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";

import { rowKey, type ListRows } from "@/message-rows";
import { isStill, motion, springs } from "@/motion";
import type { Window } from "@/virtual";

/** Nothing moves by itself this soon after the user has scrolled, resized or chosen another row. */
export const QUIET_MS = 150;
/** A row that slid away comes back if the list has not changed after this time. */
export const LEAVE_MS = 1000;
/**
 * If the list has changed and still has the row, it comes back this soon. Not at once, because
 * the list may be from right before the row left.
 */
export const STILL_HERE_MS = 250;
/** With more rows than this, they are where they belong at once. */
const MOST_MOVING_ROWS = 40;
const DELAY = 0.012;
const LONGEST_DELAY = 0.096;
/** Far enough to the left to be gone, because it fades as well. */
const AWAY = -420;

export type View = {
  data: ListRows;
  conversations: boolean;
  rowHeight: number;
  viewport: number;
  scrollTop: number;
  visible: Window;
  /** The row that has the pill, if there is one and it is shown. */
  pill: { key: number; index: number } | null;
};

export const rowId = (key: number) => `message-${key}`;
/** The moving part of a row. Its outer element belongs to React. */
const bodyOf = (key: number) =>
  document.getElementById(rowId(key))?.firstElementChild as HTMLElement | null | undefined;

/** Calls back with the key and the position of every row that is rendered and read. */
function eachRow({ data, conversations, visible }: View, call: (key: number, index: number) => void) {
  for (let index = visible.first; index < visible.last; index++) {
    const row = data.row(index);
    if (row) {
      call(rowKey(row, conversations), index);
    }
  }
}

function moveRow(element: HTMLElement, distance: number, wait: number): void {
  motion.shift(element, { y: distance });
  motion.to(element, { y: 0 }, { ...springs.settle, wait });
}

/**
 * Moves the rows from their old places. Returns how far and after which delay each of them
 * goes.
 */
function closeUp(before: View, view: View): Map<number, { distance: number; wait: number }> {
  const moves = new Map<number, { distance: number; wait: number }>();
  const places = new Map<number, number>();
  eachRow(before, (key, index) => places.set(key, index));
  const added: number[] = [];
  let isMoving = false;
  eachRow(view, (key, index) => {
    const old = places.get(key);
    if (old === undefined) {
      added.push(key);
      return;
    }
    if (old !== index) {
      const wait = Math.min(moves.size * DELAY, LONGEST_DELAY);
      moves.set(key, { distance: (old - index) * view.rowHeight, wait });
    }
    // Search results make room for a row before it was read.
    const element = bodyOf(key);
    isMoving ||= old !== index || (element ? motion.isMoving(element) : false);
  });
  if (moves.size + added.length > MOST_MOVING_ROWS) {
    return new Map();
  }
  for (const [key, { distance, wait }] of moves) {
    const element = bodyOf(key);
    if (element) {
      moveRow(element, distance, wait);
    }
  }
  // They are where others are still moving away from, so they wait for that.
  for (const element of isMoving ? added.map(bodyOf) : []) {
    if (element) {
      motion.set(element, { o: 0 });
      motion.to(element, { o: 1 }, { ...springs.enter, wait: LONGEST_DELAY });
    }
  }
  return moves;
}

/** Call it after the effects that scroll the list. */
export function useListMotion(
  scroller: RefObject<HTMLElement | null>,
  /** Until when nothing moves by itself, on the clock of `performance.now`. */
  quietUntil: RefObject<number>,
  view: View,
) {
  const pill = useRef<HTMLDivElement>(null);
  const last = useRef<View | null>(null);
  const chosenAt = useRef(-QUIET_MS);
  /** The rows that slid away, with the timer that brings them back. */
  const away = useRef(new Map<number, { timer: number; until: number }>());

  const expect = useCallback((key: number, milliseconds: number) => {
    const known = away.current.get(key);
    const until = Math.min(known?.until ?? Infinity, performance.now() + milliseconds);
    if (known?.until === until) {
      return;
    }
    clearTimeout(known?.timer);
    const comeBack = () => {
      away.current.delete(key);
      const element = bodyOf(key);
      if (element) {
        motion.to(element, { x: 0, o: 1 }, springs.settle);
      }
    };
    const timer = window.setTimeout(comeBack, until - performance.now());
    away.current.set(key, { timer, until });
  }, []);
  useEffect(() => {
    const rows = away.current;
    return () => {
      rows.forEach(({ timer }) => clearTimeout(timer));
      rows.clear();
    };
  }, []);

  useLayoutEffect(() => {
    const before = last.current;
    last.current = view;
    const hasChanged = before?.data !== view.data;
    const isOther = before?.pill?.key !== view.pill?.key;
    if (!before || (!hasChanged && !isOther)) {
      return;
    }
    if (hasChanged) {
      for (const [key, { timer }] of away.current) {
        if (view.data.indexOf(key) === undefined) {
          clearTimeout(timer);
          away.current.delete(key);
        } else {
          expect(key, STILL_HERE_MS);
        }
      }
    }
    const now = performance.now();
    const isFast = isOther && now - chosenAt.current < QUIET_MS;
    if (isOther) {
      chosenAt.current = now;
    }
    const isQuiet = isStill() || now < quietUntil.current;
    const hasScrolled = () =>
      before.scrollTop !== view.scrollTop || scroller.current?.scrollTop !== view.scrollTop;
    const moves =
      hasChanged && !isQuiet && !hasScrolled() ? closeUp(before, view) : undefined;

    if (!pill.current || !view.pill || !before.pill) {
      return;
    }
    if (!isOther) {
      // Together with the row that it belongs to.
      const move = moves?.get(view.pill.key);
      if (move) {
        moveRow(pill.current, move.distance, move.wait);
      }
      return;
    }
    const distance = (before.pill.index - view.pill.index) * view.rowHeight;
    if (isQuiet || isFast || Math.abs(distance) > view.viewport) {
      motion.set(pill.current, { y: 0 });
    } else {
      motion.shift(pill.current, { y: distance });
      motion.to(pill.current, { y: 0 }, springs.slide);
    }
  });

  /** Lets rows slide away that are about to leave the list. If they do not, they come back. */
  const slideAway = useCallback(
    (keys: ReadonlySet<number>) => {
      const shown = last.current;
      if (!shown || isStill() || performance.now() < quietUntil.current) {
        return;
      }
      eachRow(shown, (key) => {
        const element = keys.has(key) && !away.current.has(key) ? bodyOf(key) : undefined;
        if (element) {
          motion.to(element, { x: AWAY, o: 0 }, springs.leave);
          expect(key, LEAVE_MS);
        }
      });
    },
    [expect, quietUntil],
  );
  return { pill, slideAway };
}
