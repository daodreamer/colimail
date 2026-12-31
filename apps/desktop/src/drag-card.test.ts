import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { DragCard } from "./drag-card";
import { motion } from "./motion";

let frames = new Map<number, FrameRequestCallback>();
let nextId = 1;
let clock = 1000;
let prefersLess = false;

beforeEach(() => {
  frames = new Map();
  prefersLess = false;
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.set(nextId, callback);
    return nextId++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("matchMedia", () => ({ matches: prefersLess }));
});
afterEach(() => {
  document.body.innerHTML = "";
  pass();
  expect(frames.size).toBe(0);
  vi.unstubAllGlobals();
});

function pass(): void {
  clock += 16;
  const callbacks = [...frames.values()];
  frames.clear();
  callbacks.forEach((callback) => callback(clock));
}
function finish(): void {
  for (let count = 0; frames.size > 0; count++) {
    expect(count).toBeLessThan(200);
    pass();
  }
}

const text = { title: "Marta", detail: "Timber" };
const find = () => document.querySelector<HTMLElement>("[data-drag-card]");
const at = () => ["x", "y"].map((key) => motion.now(find() as HTMLElement, key as "x" | "y"));

test("the card is exactly where the pointer is, also while it appears", () => {
  const card = new DragCard({ x: 400, y: 300 }, text);
  const [x = 0, y = 0] = at();
  for (const step of [0, 10, 200]) {
    card.follow({ x: 400 - step, y: 300 + step });
    expect(at()).toEqual([x - step, y + step]);
    pass();
    expect(at()).toEqual([x - step, y + step]);
  }
  finish();
  expect(find()?.textContent).toBe("MartaTimber");
  expect(find()?.getAttribute("aria-hidden")).toBe("true");
});

test("it returns to where it was taken, and is gone", () => {
  const card = new DragCard({ x: 400, y: 300 }, text);
  const [start = 0] = at();
  card.follow({ x: 100, y: 300 });
  const [before = 0] = at();
  card.goBack();
  pass();
  pass();
  const [now = 0] = at();
  expect(now).toBeGreaterThan(before);
  expect(now).toBeLessThan(start);
  finish();
  expect(find()).toBeNull();
});

test("it shrinks into the folder, whose button gives way for a moment and is as before", () => {
  document.body.innerHTML = '<div id="place"><button></button></div>';
  const place = document.getElementById("place") as HTMLElement;
  const button = place.firstElementChild as HTMLElement;
  vi.spyOn(place, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 100, 200, 32));
  const card = new DragCard({ x: 400, y: 300 }, text);
  card.goInto(place);
  let largest = 1;
  for (let count = 0; frames.size > 0 && count < 200; count++) {
    pass();
    largest = Math.max(largest, motion.now(button, "s"));
  }
  expect(find()).toBeNull();
  expect(largest).toBeGreaterThan(1.02);
  expect(button.style.transform).toBe("");
  expect(place.style.transform).toBe("");
});

test("without animations it is gone at once", () => {
  prefersLess = true;
  new DragCard({ x: 400, y: 300 }, text).goBack();
  expect(find()).toBeNull();
  document.body.innerHTML = "<div></div>";
  new DragCard({ x: 400, y: 300 }, text).goInto(document.body.firstElementChild as HTMLElement);
  expect(find()).toBeNull();
  expect(frames.size).toBe(0);
});
