import { describe, expect, test } from "vitest";

import { deckOf, DEEPEST, MIN_CARD, STRIP, TUCK } from "./deck";

const HEIGHT = 690;
const shown = (count: number, isOpen: boolean, height = HEIGHT) =>
  deckOf(count, isOpen, height).strips.filter((strip) => strip.isShown);

describe("folded up", () => {
  type Seen = { y: number; s: number; z: number; isShown: boolean }[];
  test.each<[number, number, Seen]>([
    [1, 0, []],
    [2, 9, [{ y: 0, s: 0.965, z: 1, isShown: true }]],
    ...[3, 5, 30, 500].map((count): [number, number, Seen] => [
      count,
      18,
      [
        { y: 0, s: 0.93, z: count - 2, isShown: true },
        { y: 9, s: 0.965, z: count - 1, isShown: true },
      ],
    ]),
  ])("%i messages: the front is at %i", (count, back, strips) => {
    const deck = deckOf(count, false, HEIGHT);
    expect(deck.card).toEqual({ y: back, height: HEIGHT - back });
    expect(deck.list).toEqual({ height: back + TUCK, end: 0 });
    expect(deck.strips).toHaveLength(count - 1);
    expect(
      shown(count, false).map(({ s, ...rest }) => ({ ...rest, s: Number(s.toFixed(4)) })),
    ).toEqual(strips);
    // The others are in the same place as the last one that is seen.
    for (const strip of deck.strips.slice(0, -DEEPEST)) {
      expect(strip).toMatchObject({ y: 0, isShown: false });
    }
  });
});

describe("spread out", () => {
  test.each([
    [1, 0, 0],
    [2, 54, 0],
    [3, 108, 0],
    [5, 216, 0],
    [10, 486, 0],
    [11, 490, 50],
    [30, 490, 29 * 54 - 490],
    [500, 490, 499 * 54 - 490],
  ])("%i messages: the front is at %i, and %i are to scroll", (count, y, end) => {
    const deck = deckOf(count, true, HEIGHT);
    expect(deck.card).toEqual({ y, height: HEIGHT - y });
    expect(deck.list).toEqual({ height: y + TUCK, end });
    expect(deck.strips).toHaveLength(count - 1);
    deck.strips.forEach((strip, index) => {
      expect(strip).toEqual({ y: index * STRIP, s: 1, z: index + 1, isShown: true });
    });
    // Scrolled to the end, the last one is right above the front.
    if (count > 1) {
      expect((deck.strips.at(-1)?.y ?? 0) - end + STRIP).toBe(y);
    }
  });
});

test.each([0, 1, 60, 150, 260, 399, 400, 401.5, 2000])(
  "the message can be seen in a deck of any height: %d",
  (height) => {
    for (const count of [1, 2, 3, 5, 30, 500]) {
      const { card, list } = deckOf(count, true, height);
      expect(card.y).toBeGreaterThanOrEqual(0);
      expect(card.height).toBeGreaterThanOrEqual(Math.min(MIN_CARD, height / 2));
      expect(Number.isInteger(card.y)).toBe(true);
      expect(list.end).toBeGreaterThanOrEqual(0);
    }
  },
);

test("the order on top of each other is the same folded and spread out", () => {
  const order = (isOpen: boolean) => deckOf(30, isOpen, HEIGHT).strips.map(({ z }) => z);
  expect(order(true)).toEqual(order(false));
});
