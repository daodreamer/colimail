// Drags rows of the list to a folder with the mouse or a pen. `Shell` decides what happens where
// they are dropped. It does not use the drag and drop of the browser, which could take the content
// out of the window.
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

import { DragCard, type CardText } from "./drag-card";
import { whileFrames } from "./motion";
import { AIM_MS, type RowChoice } from "./panes/MessageList";

/** Until the pointer has moved this far, it is still a click. */
export const DRAG_DISTANCE = 6;
/** How long the pointer rests on a folded account until it opens. */
export const OPEN_AFTER_MS = 600;
/** The folder pane scrolls while the pointer is this close to its edge. */
const EDGE = 36;
/** Pixels per second, at the edge itself. */
const SCROLL_SPEED = 700;

export type RowDrag = {
  /** The rows that are being dragged, if there are any. */
  rows: RowChoice | null;
  /** The `data-drop` of the place under the pointer, if they can be dropped there. */
  over: string | null;
  /** Whether the pointer is on a place that does not take them. */
  isRefused: boolean;
  /** Accounts that are open until the end, although they are folded. */
  opened: ReadonlySet<number>;
  /** The mouse was pressed on a row. If it moves, these rows go along, however the list changes. */
  press: (event: ReactPointerEvent<HTMLElement>, rows: RowChoice) => void;
  /** Another program has removed some of them. */
  lose: (gone: ReadonlySet<number>) => void;
  cancel: () => void;
};

/** What depends on what the rows are and where they come from. */
export type DragRules = {
  /**
   * Does what dropping these rows on the place with this `data-drop` does. Nothing if they cannot
   * be dropped there.
   */
  dropOn: (rows: RowChoice, place: string) => (() => void) | undefined;
  /** The account of all of them, if there is only one. Its folders are opened for them. */
  accountOf: (rows: RowChoice) => number | undefined;
  /** `isTaken` says that they can be dropped on what is under the pointer. */
  textOf: (rows: RowChoice, isTaken: boolean) => CardText;
};

type Point = { x: number; y: number };
type Press = {
  pointerId: number;
  source: HTMLElement;
  start: Point;
  at: Point;
  rows: RowChoice;
  /** Once it has moved far enough. */
  card: DragCard | null;
  over: HTMLElement | null;
  /**
   * When another place has come under the resting pointer, because the folders have moved. For
   * `AIM_MS`, nothing is dropped there: the user has aimed at the one before.
   */
  shiftedAt: number;
  /** The folded account under the pointer. */
  resting: { accountId: number; timer: number } | null;
  /** Ends the listeners. */
  end: AbortController;
};

const NOTHING = { over: null, isRefused: false, opened: new Set<number>() };

const closest = (point: Point, selector: string) =>
  document.elementFromPoint(point.x, point.y)?.closest<HTMLElement>(selector) ?? null;

export function useRowDrag(rules: DragRules): RowDrag {
  const latest = useRef(rules);
  latest.current = rules;
  const [rows, setRows] = useState<RowChoice | null>(null);
  const [shown, setShown] = useState<Pick<RowDrag, "over" | "isRefused" | "opened">>(NOTHING);
  const press = useRef<Press | null>(null);

  /** Looks at what is under the pointer, which has moved or not. */
  const look = useCallback((now: Press, hasMoved: boolean) => {
    const place = closest(now.at, "[data-drop]");
    const name = place?.dataset.drop;
    const takes = name !== undefined && latest.current.dropOn(now.rows, name) !== undefined;
    const over = takes ? place : null;
    if (over !== now.over) {
      now.shiftedAt = hasMoved ? -Infinity : performance.now();
      now.over = over;
      now.card?.write(latest.current.textOf(now.rows, over !== null));
    }
    const isRefused = place !== null && !takes;
    setShown((before) =>
      before.over === (over?.dataset.drop ?? null) && before.isRefused === isRefused
        ? before
        : { ...before, over: over?.dataset.drop ?? null, isRefused },
    );

    const heading = closest(now.at, "[data-account-id][aria-expanded=false]");
    const id = heading ? Number(heading.dataset.accountId) : undefined;
    // Those of other accounts have no folder for these rows.
    const accountId = id === latest.current.accountOf(now.rows) ? id : undefined;
    if (now.resting?.accountId !== accountId) {
      clearTimeout(now.resting?.timer);
      now.resting =
        accountId === undefined
          ? null
          : {
              accountId,
              timer: window.setTimeout(
                () =>
                  setShown((before) => ({
                    ...before,
                    opened: new Set([...before.opened, accountId]),
                  })),
                OPEN_AFTER_MS,
              ),
            };
    }
  }, []);

  /** Ends everything that belongs to it, whatever has happened to the rows. */
  const stop = useCallback((now: Press, isLetGo: boolean) => {
    press.current = null;
    now.end.abort();
    clearTimeout(now.resting?.timer);
    if (now.card) {
      setRows(null);
      setShown(NOTHING);
      keepClicksAway(isLetGo);
    }
  }, []);
  const giveUp = useCallback(
    (isLetGo: boolean) => {
      const now = press.current;
      if (now) {
        stop(now, isLetGo);
        now.card?.goBack();
      }
    },
    [stop],
  );
  const cancel = useCallback(() => giveUp(false), [giveUp]);
  useEffect(() => cancel, [cancel]);

  const begin = (now: Press) => {
    now.card = new DragCard(now.start, latest.current.textOf(now.rows, false));
    // From here on, nothing else reacts to the pointer, and it can leave the window.
    now.source.setPointerCapture(now.pointerId);
    setRows(now.rows);
    whileFrames((seconds) => {
      if (press.current !== now) {
        return false;
      }
      scrollAtEdge(now.at, seconds);
      look(now, false);
      return true;
    });
  };

  const onPress = useCallback((event: ReactPointerEvent<HTMLElement>, rows: RowChoice) => {
    cancel();
    // A finger scrolls.
    if (event.button !== 0 || event.pointerType === "touch") {
      return;
    }
    const start = { x: event.clientX, y: event.clientY };
    const now: Press = {
      pointerId: event.pointerId,
      source: event.currentTarget,
      start,
      at: start,
      rows,
      card: null,
      over: null,
      shiftedAt: -Infinity,
      resting: null,
      end: new AbortController(),
    };
    press.current = now;
    const { signal } = now.end;
    const on = (type: "pointermove" | "pointerup" | "pointercancel" | "lostpointercapture", listener: (event: PointerEvent) => void) =>
      window.addEventListener(
        type,
        (event) => {
          if (event.pointerId === now.pointerId) {
            listener(event);
          }
        },
        { signal, capture: true },
      );
    on("pointermove", (event) => {
      if (event.buttons !== 1) {
        // Another button was pressed, or this one was let go where nobody could tell.
        giveUp(event.buttons === 0);
        return;
      }
      now.at = { x: event.clientX, y: event.clientY };
      if (!now.card) {
        if (Math.hypot(now.at.x - start.x, now.at.y - start.y) < DRAG_DISTANCE) {
          return;
        }
        begin(now);
      }
      now.card?.follow(now.at);
      look(now, true);
    });
    on("pointerup", (event) => {
      const hasMoved = event.clientX !== now.at.x || event.clientY !== now.at.y;
      now.at = { x: event.clientX, y: event.clientY };
      if (!now.card) {
        stop(now, true);
        return;
      }
      look(now, hasMoved);
      const { over } = now;
      const drop =
        over && performance.now() - now.shiftedAt >= AIM_MS
          ? latest.current.dropOn(now.rows, over.dataset.drop ?? "")
          : undefined;
      if (!over || !drop) {
        giveUp(true);
        return;
      }
      stop(now, true);
      now.card.goInto(over);
      drop();
    });
    on("pointercancel", cancel);
    on("lostpointercapture", cancel);
    window.addEventListener("blur", cancel, { signal });
    window.addEventListener(
      "contextmenu",
      (event) => {
        if (now.card) {
          event.preventDefault();
          event.stopImmediatePropagation();
        }
        cancel();
      },
      { signal, capture: true },
    );
    window.addEventListener(
      "keydown",
      (event) => {
        if (!now.card) {
          return;
        }
        // The keys are for what is chosen, which can be something else.
        event.stopImmediatePropagation();
        if (event.key === "Escape") {
          event.preventDefault();
          cancel();
        }
      },
      { signal, capture: true },
    );
    for (const type of ["selectstart", "dragstart"]) {
      window.addEventListener(type, (event) => event.preventDefault(), { signal, capture: true });
    }
  }, [cancel, giveUp, look, stop]);

  const lose = useCallback(
    (gone: ReadonlySet<number>) => {
      const now = press.current;
      if (!now) {
        return;
      }
      const keys = new Set([...now.rows.keys].filter((key) => !gone.has(key)));
      if (keys.size === 0) {
        cancel();
        return;
      }
      now.rows = { ...now.rows, keys };
      if (now.card) {
        now.card.write(latest.current.textOf(now.rows, now.over !== null));
        setRows(now.rows);
      }
    },
    [cancel],
  );
  return { rows, ...shown, press: onPress, lose, cancel };
}

function scrollAtEdge({ x, y }: Point, seconds: number): void {
  const pane = document.querySelector<HTMLElement>("[data-folder-pane] nav");
  const box = pane?.getBoundingClientRect();
  if (!pane || !box || x < box.left || x > box.right || y < box.top - EDGE || y > box.bottom + EDGE) {
    return;
  }
  const above = box.top + EDGE - y;
  const below = y - (box.bottom - EDGE);
  const part = above > 0 ? -above / EDGE : below > 0 ? below / EDGE : 0;
  if (part !== 0) {
    pane.scrollTop += Math.min(1, Math.max(-1, part)) * SCROLL_SPEED * seconds;
  }
}

/**
 * The browser makes clicks out of the end of a drag. They are for nothing. They follow right after
 * the last button was let go, which has just happened or is still to come.
 */
function keepClicksAway(isLetGo: boolean): void {
  const listening = new AbortController();
  const options = { signal: listening.signal, capture: true };
  const end = () => listening.abort();
  for (const type of ["click", "auxclick", "dblclick", "contextmenu"]) {
    window.addEventListener(
      type,
      (event) => {
        event.preventDefault();
        event.stopImmediatePropagation();
      },
      options,
    );
  }
  if (isLetGo) {
    setTimeout(end);
    return;
  }
  window.addEventListener("pointerup", () => setTimeout(end), options);
  window.addEventListener("pointercancel", end, options);
  window.addEventListener("pointerdown", end, options);
  window.addEventListener("pointermove", ({ buttons }) => buttons === 0 && end(), options);
}
