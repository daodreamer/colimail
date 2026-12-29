// Where the sheet and the original are, and how often the sheet changes its height.
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { motion } from "@/motion";

import { usePile, type Below } from "./pile";

let frames = new Map<number, FrameRequestCallback>();
let nextId = 1;
let clock = 1000;
/** The room for both, and the height of what is above the text. */
let room = 600;
let above = 200;
let observers: (() => void)[] = [];
/** Every height that the sheet was given. */
let heights: string[] = [];
let watcher: MutationObserver;

beforeEach(() => {
  frames = new Map();
  room = 600;
  above = 200;
  observers = [];
  heights = [];
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.set(nextId, callback);
    return nextId++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: () => void) {
        observers.push(callback);
      }
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    return this.dataset.testid === "pile" ? room : Number.parseFloat(this.style.height) || 0;
  });
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (
    this: HTMLElement,
  ) {
    const { testid } = this.dataset;
    const top = testid === "area" ? above - (this.parentElement?.scrollTop ?? 0) : 0;
    return { top, bottom: top + this.clientHeight } as DOMRect;
  });
});

afterEach(() => {
  watcher?.disconnect();
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function pass(): void {
  clock += 16;
  const callbacks = [...frames.values()];
  frames.clear();
  act(() => {
    for (const callback of callbacks) {
      callback(clock);
    }
  });
}
function finish(): void {
  for (let count = 0; frames.size > 0; count++) {
    expect(count).toBeLessThan(200);
    pass();
  }
}

function Page({ below, prefersOpen = false }: { below: Below; prefersOpen?: boolean }) {
  const pile = usePile(below, prefersOpen, () => null);
  return (
    <div ref={pile.pile} data-testid="pile">
      <div ref={pile.sheet} data-testid="sheet">
        <div ref={pile.area} data-testid="area">
          <div ref={pile.text} data-testid="text" />
        </div>
      </div>
      {below === "quote" && <section ref={pile.card} data-testid="card" />}
      <button type="button" aria-expanded={pile.isOpen} onClick={pile.toggle}>
        Original
      </button>
    </div>
  );
}

const sheet = () => screen.getByTestId("sheet");
const card = () => screen.getByTestId("card");
const button = () => screen.getByRole("button");
const toggle = () => act(() => button().click());
const isOpen = () => button().getAttribute("aria-expanded") === "true";
const at = () => [motion.now(card(), "y"), motion.now(card(), "s")];
/** 46 % of 600 are 276, and 48 of them are visible while it is folded. */
const FOLDED = [276 - 48, 0.965];
const watch = () => {
  watcher = new MutationObserver(() => {});
  watcher.observe(sheet(), { attributes: true, attributeFilter: ["style"] });
};
const changes = () => {
  heights.push(...watcher.takeRecords().map(() => sheet().style.height));
  return heights;
};

test("the text is laid out once when the original comes up, and once when it goes down", () => {
  render(<Page below="quote" />);
  expect(at()).toEqual(FOLDED);
  expect(sheet().style.height).toBe("544px");
  expect(frames.size).toBe(0);
  watch();

  toggle();
  expect(isOpen()).toBe(true);
  for (let count = 0; count < 8; count++) {
    pass();
  }
  // It is still on its way, over the sheet.
  expect(at()[0]).toBeGreaterThan(0);
  expect(changes()).toEqual([]);
  finish();
  expect(at()).toEqual([0, 1]);
  expect(changes()).toEqual(["316px"]);

  toggle();
  expect(changes()).toEqual(["316px", "544px"]);
  expect(at()).toEqual([0, 1]);
  finish();
  expect(at()).toEqual(FOLDED);
  expect(changes()).toHaveLength(2);
});

test("it can turn round on its way, and ends where it was asked to", () => {
  render(<Page below="quote" />);
  for (let count = 0; count < 10; count++) {
    toggle();
    pass();
  }
  finish();
  expect(at()).toEqual(FOLDED);
  expect(sheet().style.height).toBe("544px");
  toggle();
  pass();
  // Another size of the window: everything is there at once.
  room = 500;
  act(() => observers.forEach((callback) => callback()));
  expect(at()).toEqual([0, 1]);
  expect(card().style.height).toBe("230px");
  expect(sheet().style.height).toBe("262px");
  finish();
  expect(sheet().style.height).toBe("262px");
});

test("only a forwarded message starts open, and only with enough room", () => {
  const first = render(<Page below="quote" prefersOpen />);
  expect(isOpen()).toBe(true);
  expect(at()).toEqual([0, 1]);
  expect(sheet().style.height).toBe("316px");
  expect(frames.size).toBe(0);
  first.unmount();
  room = 559;
  render(<Page below="quote" prefersOpen />);
  expect(isOpen()).toBe(false);
});

test("without the original, the sheet has the room", () => {
  const { rerender } = render(<Page below="quote" />);
  toggle();
  finish();
  rerender(<Page below="bar" />);
  expect(sheet().style.height).toBe("556px");
  // It comes back as it was, without an animation.
  rerender(<Page below="quote" />);
  expect(frames.size).toBe(0);
  expect(at()).toEqual([0, 1]);
  expect(sheet().style.height).toBe("316px");
  rerender(<Page below="nothing" />);
  expect(sheet().style.height).toBe("590px");
});

test("with too little room for the text, the whole sheet scrolls, and the text stays in place", () => {
  render(<Page below="quote" />);
  const isTogether = () => sheet().dataset.together !== undefined;
  expect(isTogether()).toBe(false);
  screen.getByTestId("text").scrollTop = 30;
  // 316 for the sheet leave 116 for the text.
  toggle();
  finish();
  expect(isTogether()).toBe(true);
  expect(sheet().scrollTop).toBe(30);
  toggle();
  expect(isTogether()).toBe(false);
  expect(screen.getByTestId("text").scrollTop).toBe(30);
  finish();
  // The lines above the text can also take the room.
  above = 430;
  act(() => observers.forEach((callback) => callback()));
  expect(isTogether()).toBe(true);
});
