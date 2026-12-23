// How the cards of a conversation move (DESIGN.md section 15.11). This is the only owner of where the
// front card, the blank sheet and the strips are (rule U-3), also when another message comes in.
//
// The page has the strips below each other as if they were spread out, and the front card where it
// belongs. `motion` only adds how far each is from there, so that at rest nothing but the strips that
// look out behind the front has a transform. The height of the front, and with it the frame of the
// message, changes once when it goes up, or once when it has arrived at the bottom.
import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";

import { motion, springs } from "@/motion";

import { deckOf, DEEPEST, foldedAt, foldedBack, STRIP, STRIP_HEIGHT, type Deck } from "./deck";

/** Messages that follow each other faster than this are not animated, as when J is held. */
export const FAST_MS = 150;
/** From where the message of another row comes in, and how large it is there. */
const ENTER = { y: 44, s: 0.985 };
/** The message after one that was removed comes from behind, once that has begun to leave. */
const NEXT = { s: 0.94, wait: 0.08 };
/** Each strip starts this much later than the one before, up to the twelfth. */
const DELAY = 0.014;
const LATEST = 11;
/** With more strips than this in view, all are where they belong at once. */
const MOST_MOVING = 40;

/** A strip that is in the page. Not all are (`ConversationDeck`). */
type Strip = { element: HTMLElement; id: number | undefined; /** Its position in the list. */ place: number };
/** What is shown, as of the last change. */
type Shown = {
  group: string | null;
  shownId: number | undefined;
  /** The other messages, unless they have not been read yet. */
  others: readonly number[] | null;
  count: number;
  isOpen: boolean;
  /** Where the row is in the list of conversations. */
  index: number | undefined;
  /** When another message was chosen. */
  at: number;
  card: HTMLElement | null;
  /** Where the page has the card. */
  top: number;
  /** The height of the whole deck. Only known if it is spread out. */
  height: number;
  deck: Deck;
};

const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(value, max));
const isSameList = (a: readonly number[] | null, b: readonly number[] | null) =>
  a === b || (a?.length === b?.length && a?.every((id, index) => id === b?.[index]) === true);
const isHidden = (element: HTMLElement) => element.style.visibility === "hidden";
const show = (element: HTMLElement, isShown: boolean) => {
  const visibility = isShown ? "" : "hidden";
  if (element.style.visibility !== visibility) {
    element.style.visibility = visibility;
  }
};
/** Whether a strip at `y` can be seen in a list of this height, or could after a small step. */
const isNear = (y: number, height: number) => y > -2 * STRIP_HEIGHT && y < height;

function stripsOf(list: HTMLElement | null): Strip[] {
  return [...(list?.children ?? [])].map((item) => {
    const element = item.firstElementChild as HTMLElement;
    const { strip } = element.dataset;
    return {
      element,
      id: strip === undefined ? undefined : Number(strip),
      place: Number((item as HTMLElement).dataset.place),
    };
  });
}

/** Lets the page have the card there. Below, there is room for it down to the end of the deck. */
function lay(card: HTMLElement, top: number): void {
  card.style.top = `${top}px`;
  card.style.height = `calc(100% - ${top}px)`;
}

/** Puts a strip where it belongs. Most have never moved, and get no transform. */
function put(element: HTMLElement, y: number, s: number): void {
  if (y !== 0 || s !== 1 || element.style.transform !== "" || element.style.willChange !== "") {
    motion.set(element, { y, s });
  }
}

export function useDeck({
  group,
  shownId,
  others,
  count,
  isOpen,
  index,
  awaited,
  onOther,
}: Pick<Shown, "group" | "shownId" | "others" | "count" | "isOpen" | "index"> & {
  /** The `group` that comes next because the one before was removed. Any other change ends that. */
  awaited: RefObject<string | null>;
  /** Called when another message is shown. */
  onOther: () => void;
}) {
  const box = useRef<HTMLDivElement>(null);
  const list = useRef<HTMLOListElement>(null);
  const sheet = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const last = useRef<Shown>({
    group: null,
    shownId: undefined,
    others: null,
    count: 0,
    isOpen: false,
    index: undefined,
    at: -FAST_MS,
    card: null,
    top: 0,
    height: 0,
    deck: deckOf(0, false, 0),
  });
  // Before the page changes, which can make the list shorter and takes strips away.
  const scrolled = list.current?.scrollTop ?? 0;
  const oldStrips = stripsOf(list.current);

  /** What only changes once the card has arrived. */
  const rest = useCallback(() => {
    const { card: front, deck, isOpen: isSpread } = last.current;
    if (!front) {
      return;
    }
    last.current.top = deck.card.y;
    lay(front, deck.card.y);
    motion.set(front, { y: 0 });
    if (!isSpread) {
      if (list.current) {
        list.current.style.overflow = "";
        list.current.style.height = `${deck.list.height}px`;
      }
      if (sheet.current) {
        show(sheet.current, true);
      }
    }
  }, []);

  const spreadList = useCallback((deck: Deck, scroll: number) => {
    if (list.current) {
      list.current.style.height = `${deck.list.height}px`;
      list.current.style.overflow = deck.list.end > 0 ? "hidden auto" : "";
      list.current.scrollTop = scroll;
    }
  }, []);

  /** Puts everything in its place at once, except for the card if it is on its way in. */
  const settle = useCallback(
    (scroll: number, withCard: boolean) => {
      const { card: front, deck, isOpen: isSpread, count: total } = last.current;
      if (!front) {
        return;
      }
      if (isSpread) {
        spreadList(deck, scroll);
      }
      const strips = stripsOf(list.current);
      // Before the messages have been read, there are only as many as can be seen.
      const missing = strips.some(({ id }) => id === undefined) ? total - 1 - strips.length : 0;
      for (const { element, place } of strips) {
        const at = deck.strips[missing + place];
        if (at) {
          show(element, at.isShown);
          element.toggleAttribute("data-flat", !at.isShown);
          if (at.isShown || element.style.willChange !== "") {
            put(element, isSpread ? 0 : at.y - place * STRIP, at.s);
          }
        }
      }
      if (sheet.current) {
        sheet.current.style.top = `${foldedBack(total)}px`;
        show(sheet.current, !isSpread);
      }
      if (withCard) {
        motion.set(front, { y: 0, s: 1, o: 1 });
        rest();
        return;
      }
      last.current.top = deck.card.y;
      lay(front, deck.card.y);
      if (!isSpread && list.current) {
        list.current.style.overflow = "";
        list.current.style.height = `${deck.list.height}px`;
      }
    },
    [rest, spreadList],
  );

  // Every time, because the same message can be somewhere else in the list, which is no reason to move.
  useLayoutEffect(() => {
    const before = last.current;
    const front = card.current;
    const isOther = before.shownId !== shownId;
    const now = performance.now();
    const at = isOther ? now : before.at;
    if (isOther) {
      onOther();
    }
    const isNext = group !== null && awaited.current === group;
    if (before.group !== group) {
      awaited.current = null;
    }
    const isSame = before.card !== null && front !== null && before.group === group;
    if (
      isSame &&
      !isOther &&
      before.isOpen === isOpen &&
      before.count === count &&
      isSameList(before.others, others)
    ) {
      before.index = index;
      return;
    }
    const height = isOpen ? (box.current?.clientHeight ?? 0) : 0;
    const deck = deckOf(count, isOpen, height);
    last.current = {
      ...{ group, shownId, others, count, isOpen, index, at, height, deck },
      card: front,
      top: before.top,
    };
    if (!front) {
      return;
    }
    const isFast = isOther && now - before.at < FAST_MS;

    if (!isSame) {
      // It comes from where its row is in the list, over the blank sheet.
      settle(deck.list.end, false);
      if (!isFast && isNext) {
        motion.set(front, { y: 0, s: NEXT.s, o: 0 });
        motion.to(front, { y: 0, s: 1, o: 1 }, { ...springs.enter, wait: NEXT.wait });
      } else if (!isFast) {
        const isAbove = (index ?? 0) < (before.index ?? index ?? 0);
        motion.set(front, { y: isAbove ? -ENTER.y : ENTER.y, s: ENTER.s, o: 0 });
        motion.to(front, { y: 0, s: 1, o: 1 }, springs.enter);
      }
      return;
    }
    if (!isOpen && (!before.others || !others)) {
      // The messages were read. If there are more or less than expected, nobody should notice.
      settle(0, false);
      return;
    }
    const { end } = deck.list;
    // What is next to the card stays there.
    const scroll = before.isOpen ? clamp(scrolled + end - before.deck.list.end, 0, end) : end;
    if (isFast) {
      settle(scroll, true);
      return;
    }

    const isOpening = isOpen && !before.isOpen;
    const isClosing = !isOpen && before.isOpen;
    const offset = isOpen ? scroll : 0;
    if (isOpen) {
      spreadList(deck, scroll);
    } else if (isClosing && list.current) {
      list.current.scrollTop = 0;
      // What was cut off at the top stays so until it has moved away from there.
      list.current.style.overflow = before.deck.list.end > 0 ? "visible clip" : "";
    }

    const back = foldedBack(count);
    const moving: { element: HTMLElement; y: number; s: number; isShown: boolean }[] = [];
    const oldById = new Map(oldStrips.map((strip) => [strip.id, strip]));
    for (const { element, id, place } of stripsOf(list.current)) {
      const target = deck.strips[place];
      if (id === undefined || !target) {
        continue;
      }
      const { isShown, s } = target;
      const y = isOpen ? 0 : target.y - place * STRIP;
      /** Where the strip would be seen without a transform. */
      const origin = place * STRIP - offset;
      const old = oldById.get(id);
      let isSeen = false;
      if (id === before.shownId && before.card) {
        motion.adopt(element, before.card);
        motion.shift(element, { y: before.top - origin });
        isSeen = true;
      } else if (old && !isHidden(old.element)) {
        const oldOrigin = old.place * STRIP - (before.isOpen ? scrolled : 0);
        isSeen =
          !before.isOpen ||
          isNear(oldOrigin + motion.now(element, "y"), before.deck.list.height);
        if (isSeen && oldOrigin !== origin) {
          motion.shift(element, { y: oldOrigin - origin });
        }
      }
      const willBeSeen = isOpen ? isNear(origin, deck.list.height) : isShown;
      show(element, isShown || isSeen);
      element.toggleAttribute("data-flat", !isShown);
      if (isOpen ? !willBeSeen || (!isSeen && !isOpening) : !willBeSeen && !isSeen) {
        if (isShown || element.style.willChange !== "") {
          put(element, y, s);
        }
        continue;
      }
      if (!isSeen) {
        // Either in the pile, or under the front card, which was over what is further down.
        const from = isClosing ? { y: before.deck.card.y, s: 1 } : foldedAt(back, count - 1 - place);
        motion.set(element, { y: from.y - origin, s: from.s });
      }
      moving.push({ element, y, s, isShown });
    }
    moving.forEach(({ element, y, s, isShown }, place) => {
      const onRest = () => show(element, isShown);
      if (moving.length > MOST_MOVING) {
        motion.set(element, { y, s, o: 1 });
        onRest();
        return;
      }
      const turn = isOpening ? moving.length - 1 - place : isClosing ? place : 0;
      const fades = motion.now(element, "o") !== 1;
      motion.to(
        element,
        { y, s, ...(fades && { o: 1 }) },
        { ...springs.fan, wait: Math.min(turn, LATEST) * DELAY, onRest },
      );
    });

    if (sheet.current) {
      sheet.current.style.top = `${back}px`;
      if (isOpen) {
        show(sheet.current, false);
      }
    }
    /** Where the card is seen now. */
    let start = before.top + motion.now(front, "y");
    if (isOther) {
      const from = oldById.get(shownId);
      const place = from?.place ?? before.others?.indexOf(shownId ?? 0) ?? -1;
      if (from && !isHidden(from.element)) {
        motion.adopt(front, from.element);
      }
      if ((from && !isHidden(from.element)) || (before.isOpen && place !== -1)) {
        // One that is chosen with a key can be far away.
        start = clamp(
          place * STRIP - (before.isOpen ? scrolled : 0) + motion.now(front, "y"),
          -STRIP_HEIGHT,
          before.deck.card.y,
        );
      } else {
        const pile = foldedAt(foldedBack(before.count), DEEPEST);
        motion.set(front, { s: pile.s });
        start = pile.y;
      }
    }
    const goal = deck.card.y;
    // On its way down, it stays as high as before until it is there.
    const top = start >= goal ? goal : isOther ? back : Math.min(before.top, goal);
    last.current.top = top;
    lay(front, top);
    motion.shift(front, { y: start - top - motion.now(front, "y") });
    const fades = motion.now(front, "o") !== 1;
    motion.to(
      front,
      { y: goal - top, s: 1, ...(fades && { o: 1 }) },
      { ...springs.front, onRest: rest },
    );
  });

  // Folded up, the page takes care of it.
  const hasCard = shownId !== undefined;
  useEffect(() => {
    if (!hasCard || !box.current || typeof ResizeObserver === "undefined") {
      return undefined;
    }
    const observer = new ResizeObserver(() => {
      const before = last.current;
      const height = box.current?.clientHeight ?? 0;
      if (before.isOpen && height !== before.height) {
        const deck = deckOf(before.count, true, height);
        const scroll = (list.current?.scrollTop ?? 0) + deck.list.end - before.deck.list.end;
        last.current = { ...before, height, deck };
        settle(clamp(scroll, 0, deck.list.end), true);
      }
    });
    observer.observe(box.current);
    return () => observer.disconnect();
  }, [hasCard, settle]);

  return { box, list, sheet, card };
}
