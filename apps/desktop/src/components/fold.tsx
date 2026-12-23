// A list that folds up under its heading, one row under the other (DESIGN.md section 15.9).
import { useLayoutEffect, useRef, type ReactNode } from "react";

import { motion, springs } from "@/motion";

/** With more rows than this, only the height changes. */
export const MOST_MOVING_ROWS = 40;
/** The height of a row in the folder pane, with the space above it. */
const ROW = 33;
/** The first rows do not vanish completely behind each other. */
const EDGE = 3;
const EDGES = 3;
const DELAY = 0.008;

/**
 * Where a row is when everything is folded: right above the list, which cuts it off. `top` is where
 * it is otherwise.
 */
const folded = (top: number, index: number) => ({
  y: -top - ROW + Math.min(index, EDGES) * EDGE,
  s: 0.94,
});

/** The rows are the elements with `data-fold-row`. Each needs a background that hides the next one. */
export function Fold({
  id,
  isFolded,
  children,
}: {
  id: string;
  isFolded: boolean;
  children: ReactNode;
}) {
  const box = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const shown = useRef<boolean | null>(null);
  useLayoutEffect(() => {
    const before = shown.current;
    shown.current = isFolded;
    if (before === isFolded || !box.current || !content.current) {
      return;
    }
    if (before === null) {
      if (isFolded) {
        motion.set(box.current, { h: 0 });
      }
      return;
    }
    move(box.current, content.current, isFolded);
  }, [isFolded]);
  return (
    <div ref={box} id={id} inert={isFolded} className="relative isolate overflow-hidden">
      <div ref={content}>{children}</div>
    </div>
  );
}

function move(box: HTMLElement, content: HTMLElement, isFolded: boolean): void {
  const rows = [...content.querySelectorAll<HTMLElement>("[data-fold-row]")];
  const last = rows.length - 1;
  const moves = rows.length <= MOST_MOVING_ROWS;
  // Read before anything is written.
  const tops = rows.map((row) => row.offsetTop);
  const height = content.offsetHeight;
  const isClosed = motion.now(box, "h") === 0;
  rows.forEach((row, index) => {
    const away = folded(tops[index] ?? 0, index);
    if (!moves) {
      // Unless there were fewer rows a moment ago, they are there already.
      if (motion.now(row, "y") !== 0 || motion.now(row, "s") !== 1) {
        motion.set(row, { y: 0, s: 1 });
      }
      return;
    }
    row.style.zIndex = String(rows.length - index);
    if (isFolded) {
      motion.to(row, away, { ...springs.fan, wait: (last - index) * DELAY });
    } else {
      if (isClosed) {
        // Nobody sees this. The list may have changed since it was folded.
        motion.set(row, away);
      }
      motion.to(row, { y: 0, s: 1 }, { ...springs.fan, wait: index * DELAY });
    }
  });
  if (isFolded) {
    motion.to(box, { h: 0 }, springs.fan);
  } else {
    // From then on, the content decides about the height again.
    const release = () => void (box.style.height = "");
    motion.to(box, { h: height }, { ...springs.fan, onRest: release });
  }
}
