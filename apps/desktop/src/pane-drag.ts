// Drags something to a place of the folder pane with the mouse or a pen: rows of the list, or a
// folder. `Shell` decides what happens where it is dropped. This does not use the drag and drop of the browser, which could take the content
// out of the window.
import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";

import { DragCard, type CardText } from "./drag-card";
import { whileFrames } from "./motion";
import { AIM_MS } from "./panes/MessageList";

/** Until the pointer has moved this far, it is still a click. */
export const DRAG_DISTANCE = 6;
/** How long the pointer rests on a folded account until it opens. */
export const OPEN_AFTER_MS = 600;
/** The folder pane scrolls while the pointer is this close to its edge. */
const EDGE = 36;
/** Pixels per second, at the edge itself. */
const SCROLL_SPEED = 700;

export type PaneDrag<Item> = {
  /** What is being dragged, if anything is. */
  dragged: Item | null;
  /** The `data-drop` of the place under the pointer, if it can be dropped there. */
  over: string | null;
  /** Whether the pointer is on a place that does not take it. */
  isRefused: boolean;
  /** Accounts that are open until the end, although they are folded. */
  opened: ReadonlySet<number>;
  /**
   * The mouse was pressed on it. If it moves, this goes along, however the page changes. The
   * element that listens has to stay there meanwhile.
   */
  press: (event: ReactPointerEvent<HTMLElement>, item: Item) => void;
  /** It has become something else, or nothing, which ends it. */
  change: (update: (item: Item) => Item | null) => void;
  cancel: () => void;
};

/** What depends on what it is and where it comes from. */
export type DragRules<Item> = {
  /**
   * Does what dropping it on the place with this `data-drop` does. Nothing if it cannot be
   * dropped there.
   */
  dropOn: (item: Item, place: string) => (() => void) | undefined;
  /** Its account, if there is only one. The folders of that are opened for it. */
  accountOf: (item: Item) => number | undefined;
  /** `over` is the `data-drop` of what is under the pointer, if it can be dropped there. */
  textOf: (item: Item, over: string | null) => CardText;
  /**
   * Whether it comes from the folder pane itself. There, the next place is so close that a click
   * can slip onto it, so nothing is dropped within `AIM_MS`.
   */
  isFromPane: (item: Item) => boolean;
};

type Point = { x: number; y: number };
type Press<Item> = {
  pointerId: number;
  source: HTMLElement;
  start: Point;
  at: Point;
  item: Item;
  /** Once it has moved far enough. */
  card: DragCard | null;
  /** When that was. */
  begunAt: number;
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

const nameOf = (place: HTMLElement | null) => place?.dataset.drop ?? null;

export function usePaneDrag<Item>(rules: DragRules<Item>): PaneDrag<Item> {
  const latest = useRef(rules);
  latest.current = rules;
  const [dragged, setDragged] = useState<{ item: Item } | null>(null);
  const [shown, setShown] =
    useState<Pick<PaneDrag<Item>, "over" | "isRefused" | "opened">>(NOTHING);
  const press = useRef<Press<Item> | null>(null);

  /** Looks at what is under the pointer, which has moved or not. */
  const look = useCallback((now: Press<Item>, hasMoved: boolean) => {
    const place = closest(now.at, "[data-drop]");
    const name = place?.dataset.drop;
    const takes = name !== undefined && latest.current.dropOn(now.item, name) !== undefined;
    const over = takes ? place : null;
    if (over !== now.over) {
      now.shiftedAt = hasMoved ? -Infinity : performance.now();
      now.over = over;
      now.card?.write(latest.current.textOf(now.item, nameOf(over)));
    }
    const isRefused = place !== null && !takes;
    setShown((before) =>
      before.over === nameOf(over) && before.isRefused === isRefused
        ? before
        : { ...before, over: nameOf(over), isRefused },
    );

    const heading = closest(now.at, "[data-account-id][aria-expanded=false]");
    const id = heading ? Number(heading.dataset.accountId) : undefined;
    // Those of other accounts have no folder for it.
    const accountId = id === latest.current.accountOf(now.item) ? id : undefined;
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

  /** Ends everything that belongs to it, whatever has happened to the item. */
  const stop = useCallback((now: Press<Item>, isLetGo: boolean) => {
    press.current = null;
    now.end.abort();
    clearTimeout(now.resting?.timer);
    if (now.card) {
      setDragged(null);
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

  const begin = (now: Press<Item>) => {
    now.card = new DragCard(now.start, latest.current.textOf(now.item, null));
    now.begunAt = performance.now();
    // From here on, nothing else reacts to the pointer, and it can leave the window.
    now.source.setPointerCapture(now.pointerId);
    setDragged({ item: now.item });
    whileFrames((seconds) => {
      if (press.current !== now) {
        return false;
      }
      scrollAtEdge(now.at, seconds, latest.current.isFromPane(now.item) ? now.start.y : undefined);
      look(now, false);
      return true;
    });
  };

  const onPress = useCallback((event: ReactPointerEvent<HTMLElement>, item: Item) => {
    cancel();
    // A finger scrolls.
    if (event.button !== 0 || event.pointerType === "touch") {
      return;
    }
    const start = { x: event.clientX, y: event.clientY };
    const now: Press<Item> = {
      pointerId: event.pointerId,
      source: event.currentTarget,
      start,
      at: start,
      item,
      card: null,
      begunAt: 0,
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
      const isMeant = (since: number) => performance.now() - since >= AIM_MS;
      const hasSlipped = latest.current.isFromPane(now.item) && !isMeant(now.begunAt);
      const drop =
        over && !hasSlipped && isMeant(now.shiftedAt)
          ? latest.current.dropOn(now.item, over.dataset.drop ?? "")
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

  const change = useCallback(
    (update: (item: Item) => Item | null) => {
      const now = press.current;
      if (!now) {
        return;
      }
      const item = update(now.item);
      if (item === null) {
        cancel();
        return;
      }
      now.item = item;
      if (now.card) {
        now.card.write(latest.current.textOf(item, nameOf(now.over)));
        setDragged({ item });
      }
    },
    [cancel],
  );
  return { dragged: dragged?.item ?? null, ...shown, press: onPress, change, cancel };
}

/** What was taken at `start`, which can be at the edge itself, does not scroll away from there. */
function scrollAtEdge({ x, y }: Point, seconds: number, start?: number): void {
  const pane = document.querySelector<HTMLElement>("[data-folder-pane] nav");
  const box = pane?.getBoundingClientRect();
  if (!pane || !box || x < box.left || x > box.right || y < box.top - EDGE || y > box.bottom + EDGE) {
    return;
  }
  const above = box.top + EDGE - y;
  const below = y - (box.bottom - EDGE);
  const part = above > 0 ? -above / EDGE : below > 0 ? below / EDGE : 0;
  const isToEdge = start === undefined || (part < 0 ? y < start : y > start);
  if (part !== 0 && isToEdge) {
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
