// Where the cards of a conversation are, when they are folded up and when they are spread out (DESIGN.md
// section 15.11). This is only arithmetic: `deck-motion.ts` is what puts them there.

/** How far a card looks out behind the one in front of it when they are folded up. */
export const PEEK = 9;
/** How much smaller each card is than the one in front of it then. */
export const SHRINK = 0.035;
/** More cards than this behind the front are not seen when they are folded up. */
export const DEEPEST = 2;
/** What is seen of a message when they are spread out. */
export const STRIP = 54;
/** What the next card covers of a strip, so that nothing shows through at its round corners. */
export const TUCK = 22;
export const STRIP_HEIGHT = STRIP + TUCK;
/** The message at the front keeps this much room, or half of it if there is not even twice as much. */
export const MIN_CARD = 200;

/** From the top of the whole deck. */
export type Place = { y: number; s: number };
export type Strip = Place & { z: number; isShown: boolean };
export type Deck = {
  /** All messages but the one in front, in their order. Spread out, `y` is before scrolling. */
  strips: Strip[];
  card: { y: number; height: number };
  /** What the strips are in. It can be scrolled by up to `end`, which is 0 if everything fits. */
  list: { height: number; end: number };
};

/** Where a card is that has `deep` others in front of it, if the front is at `back`. */
export function foldedAt(back: number, deep: number): Place {
  const steps = Math.min(deep, DEEPEST);
  return { y: back - steps * PEEK, s: 1 - steps * SHRINK };
}

/** Where the front is when `count` messages are folded up. */
export const foldedBack = (count: number) => Math.min(Math.max(count - 1, 0), DEEPEST) * PEEK;

/** `height` is that of the whole deck. */
export function deckOf(count: number, isOpen: boolean, height: number): Deck {
  const others = Math.max(count - 1, 0);
  const total = others * STRIP;
  const room = Math.max(0, Math.floor(Math.max(height - MIN_CARD, height / 2)));
  const y = isOpen ? Math.min(total, room) : foldedBack(count);
  return {
    strips: Array.from({ length: others }, (_, index) => {
      const deep = others - index;
      return {
        ...(isOpen ? { y: index * STRIP, s: 1 } : foldedAt(y, deep)),
        z: index + 1,
        isShown: isOpen || deep <= DEEPEST,
      };
    }),
    card: { y, height: Math.max(0, height - y) },
    list: { height: y + TUCK, end: isOpen ? total - y : 0 },
  };
}
