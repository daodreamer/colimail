// A sheet comes up from the bottom of the window while the window steps back, and it can be pulled down
// again (DESIGN.md section 15.14, "设置面板"). `Dialog` decides what is open. This only moves things.
import { motion, springs, type Pose } from "@/motion";

export type Sheet = {
  panel: HTMLElement;
  shade: HTMLElement;
  /** The content of the window, outside of the dialog. */
  behind: HTMLElement | null;
};

/** How far the window steps back. */
const BACK = { s: 0.95, y: 14 };
/** How far below the window the sheet starts and ends. */
const BELOW = 20;
/** The speed at the end of a drag is that of the last moments. */
const RECENT_MS = 80;
/** For how many seconds what is let go is thought to go on, to see where that leads. */
const AHEAD = 0.2;

/** Where the window is when this much of the sheet is up, from 0 to 1. */
const windowAt = (part: number): Pose => ({ s: 1 - (1 - BACK.s) * part, y: BACK.y * part });
/** The speeds of the window and of the shade while the sheet has this one. */
const speedsAt = (v: number, height: number) => {
  const part = height > 0 ? -v / height : 0;
  return { behind: { s: (BACK.s - 1) * part, y: BACK.y * part }, shade: { o: part } };
};

export function rise({ panel, shade, behind }: Sheet): void {
  motion.set(panel, { y: panel.offsetHeight + BELOW });
  motion.to(panel, { y: 0 }, springs.sheet);
  motion.set(shade, { o: 0 });
  motion.to(shade, { o: 1 }, springs.sheet);
  if (behind) {
    behind.dataset.receded = "";
    motion.to(behind, windowAt(1), springs.sheet);
  }
}

/**
 * `v` is the speed with which the sheet was let go, in pixels per second. `onGone` is called when nothing
 * of it can be seen anymore. That is before the sheet has come to rest, which takes much longer, and
 * until then a click on the window would be lost.
 */
export function fall({ panel, shade, behind }: Sheet, v: number | undefined, onGone: () => void): void {
  const height = panel.offsetHeight;
  const speeds = v === undefined ? undefined : speedsAt(v, height);
  motion.to(
    panel,
    { y: height + BELOW },
    { ...springs.leave, v: v === undefined ? undefined : { y: v } },
  );
  if (behind) {
    motion.to(behind, windowAt(0), { ...springs.leave, v: speeds?.behind });
  }
  // It moves in step with the sheet, and the window arrives before it. Last, because it may be there at once.
  motion.to(shade, { o: 0 }, { ...springs.leave, v: speeds?.shade, onRest: onGone });
}

/** Puts the window where it belongs, wherever it is now. */
export function restore(behind: HTMLElement | null): void {
  if (behind?.dataset.receded !== undefined) {
    delete behind.dataset.receded;
    motion.set(behind, windowAt(0));
  }
}

function put({ panel, shade, behind }: Sheet, y: number): void {
  const height = panel.offsetHeight;
  const part = height > 0 ? 1 - Math.min(1, Math.max(0, y) / height) : 1;
  motion.set(panel, { y });
  motion.set(shade, { o: part });
  if (behind) {
    motion.set(behind, windowAt(part));
  }
}

/** Where the sheet is when it is pulled this far. Upwards it hardly gives way. */
const resisted = (distance: number) => (distance < 0 ? -2 * Math.sqrt(-distance) : distance);
/** The other way round. */
const pulled = (y: number) => (y < 0 ? -((y / 2) ** 2) : y);

/**
 * The sheet follows the pointer that was pressed with `start`, wherever that goes, until it is let go.
 * Then the sheet goes back up, or `onClose` gets the speed it has. The returned function ends this without
 * either.
 */
export function drag(sheet: Sheet, start: PointerEvent, onClose: (v: number) => void): () => void {
  const { panel } = sheet;
  // It may still be on its way.
  const from = motion.now(panel, "y");
  const origin = start.clientY - pulled(from);
  let past = [{ time: start.timeStamp, y: from }];
  put(sheet, from);

  const listening = new AbortController();
  const follow = ({ clientY, timeStamp }: PointerEvent) => {
    const y = resisted(clientY - origin);
    put(sheet, y);
    past = [...past.filter(({ time }) => timeStamp - time <= RECENT_MS), { time: timeStamp, y }];
    return y;
  };
  const drop = (y: number) => {
    listening.abort();
    const [first, last] = [past[0], past[past.length - 1]];
    const seconds = first && last ? (last.time - first.time) / 1000 : 0;
    const v = first && last && seconds > 0 ? (last.y - first.y) / seconds : 0;
    const height = panel.offsetHeight;
    if (y + v * AHEAD > height / 2) {
      onClose(v);
      return;
    }
    const speeds = speedsAt(v, height);
    motion.to(panel, { y: 0 }, { ...springs.back, v: { y: v } });
    motion.to(sheet.shade, { o: 1 }, { ...springs.back, v: speeds.shade });
    if (sheet.behind) {
      motion.to(sheet.behind, windowAt(1), { ...springs.back, v: speeds.behind });
    }
  };
  // On the window: the pointer leaves the sheet as soon as it is faster, and may leave the window.
  const on = (type: "pointermove" | "pointerup" | "pointercancel", listener: (event: PointerEvent) => void) =>
    window.addEventListener(
      type,
      (event) => {
        if (event.pointerId === start.pointerId) {
          listener(event);
        }
      },
      { signal: listening.signal },
    );
  on("pointermove", (event) => {
    if (event.buttons === 0) {
      // It was let go where nobody could tell.
      drop(motion.now(panel, "y"));
    } else {
      follow(event);
    }
  });
  on("pointerup", (event) => drop(follow(event)));
  // This has no position of its own.
  on("pointercancel", () => drop(motion.now(panel, "y")));
  return () => listening.abort();
}
