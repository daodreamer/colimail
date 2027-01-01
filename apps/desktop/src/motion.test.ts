import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { isStill, motion, springs } from "./motion";

/** The frames that were asked for, and the clock, in milliseconds. */
let frames = new Map<number, FrameRequestCallback>();
let nextId = 1;
let clock = 1000;
let prefersLess = false;
let hidden = false;

beforeEach(() => {
  frames = new Map();
  prefersLess = false;
  hidden = false;
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.set(nextId, callback);
    return nextId++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query === "(prefers-reduced-motion: reduce)" && prefersLess,
  }));
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
});

afterEach(() => {
  document.body.replaceChildren();
  // Ends what is left in the loop, so that no test moves the elements of another.
  run(1);
  expect(frames.size).toBe(0);
  vi.unstubAllGlobals();
});

function box(): HTMLElement {
  const element = document.createElement("div");
  document.body.append(element);
  return element;
}

const at = (element: HTMLElement) => motion.now(element, "y");

/** One frame after some milliseconds. */
function pass(ms = 16): void {
  clock += ms;
  const callbacks = [...frames.values()];
  frames.clear();
  for (const callback of callbacks) {
    callback(clock);
  }
}
function run(count: number): void {
  for (let index = 0; index < count; index++) {
    pass();
  }
}
/** Until nothing moves, or fails. Returns how many frames that took. */
function finish(onFrame = () => {}): number {
  let count = 0;
  while (frames.size > 0) {
    pass();
    onFrame();
    count++;
    expect(count).toBeLessThan(1000);
  }
  return count;
}
function hide(isHidden: boolean): void {
  hidden = isHidden;
  document.dispatchEvent(new Event("visibilitychange"));
}
/** How fast it is, per second, measured from outside. */
function speed(element: HTMLElement, key: "x" | "y"): number {
  const before = motion.now(element, key);
  pass(4);
  return (motion.now(element, key) - before) / 0.004;
}

// 1. Every property of every element has a place and a speed of its own.

test("what was never moved is where the page puts it", () => {
  const element = box();
  vi.spyOn(element, "offsetHeight", "get").mockReturnValue(42);
  vi.spyOn(element, "offsetWidth", "get").mockReturnValue(24);
  expect((["x", "y", "s", "o", "h", "w"] as const).map((key) => motion.now(element, key))).toEqual([
    0, 0, 1, 1, 42, 24,
  ]);
});

test("a second target only replaces the properties that it mentions", () => {
  const element = box();
  motion.to(element, { x: 100, y: 100 }, springs.slide);
  run(4);
  motion.to(element, { y: 0 }, springs.slide);
  finish();
  expect([motion.now(element, "x"), motion.now(element, "y")]).toEqual([100, 0]);
});

test("elements do not influence each other", () => {
  const [first, second] = [box(), box()];
  motion.to(first, { x: 100 });
  run(3);
  motion.to(second, { x: -50 });
  finish();
  expect([motion.now(first, "x"), motion.now(second, "x")]).toEqual([100, -50]);
});

test("the speed does not change when the target changes twice on the way", () => {
  const element = box();
  motion.to(element, { x: 300 }, springs.slide);
  run(5);
  for (const [target, spring] of [
    [-200, springs.fan],
    [120, springs.pop],
  ] as const) {
    const [at, before] = [motion.now(element, "x"), speed(element, "x")];
    expect(Math.abs(before)).toBeGreaterThan(100);
    const from = motion.now(element, "x");
    motion.to(element, { x: target }, spring);
    // Nothing jumps, and in the next moment it is hardly slower or faster than before.
    expect(motion.now(element, "x")).toBe(from);
    expect(from).not.toBe(at);
    const after = speed(element, "x");
    const pull = ((2 * Math.PI) / spring.r) ** 2 * Math.abs(target - from) * 0.004;
    const drag = 2 * spring.d * ((2 * Math.PI) / spring.r) * Math.abs(before) * 0.004;
    expect(Math.abs(after - before)).toBeLessThan((pull + drag) * 1.5);
    expect(Math.sign(after)).toBe(Math.sign(before));
    run(3);
  }
  finish();
  expect(motion.now(element, "x")).toBe(120);
});

test("only the last `onRest` is called, once", () => {
  const element = box();
  const [first, second] = [vi.fn(), vi.fn()];
  motion.to(element, { x: 100 }, { onRest: first });
  run(3);
  motion.to(element, { x: 0 }, { onRest: second });
  finish();
  expect(first).not.toHaveBeenCalled();
  expect(second).toHaveBeenCalledTimes(1);
  // Nor does one that has none keep the old one.
  motion.to(element, { x: 50 }, { onRest: first });
  motion.to(element, { x: 60 });
  finish();
  expect(first).not.toHaveBeenCalled();
});

test("`set` stops what it mentions, and nothing is called for that", () => {
  const element = box();
  const onRest = vi.fn();
  motion.to(element, { x: 100, y: 100 }, { onRest });
  run(3);
  motion.set(element, { x: 7 });
  expect(motion.now(element, "x")).toBe(7);
  expect(speed(element, "x")).toBe(0);
  expect(speed(element, "y")).toBeGreaterThan(0);
  finish();
  expect(onRest).toHaveBeenCalledTimes(1);

  motion.to(element, { x: 100 }, { onRest });
  run(3);
  motion.set(element, { x: 3 });
  expect(frames.size).toBe(0);
  expect(onRest).toHaveBeenCalledTimes(1);
});

test("a speed can be given, as when a finger lets go", () => {
  const element = box();
  motion.to(element, { x: 0 }, { r: 0.25, d: 0.35, v: { x: 900 } });
  expect(speed(element, "x")).toBeGreaterThan(700);
  finish();
  expect(motion.now(element, "x")).toBe(0);
});

test("waiting: nothing moves before, and the rest of the frame counts after", () => {
  const [late, early] = [box(), box()];
  motion.to(late, { x: 100 }, { ...springs.slide, wait: 0.04 });
  run(2);
  expect(motion.now(late, "x")).toBe(0);
  motion.to(early, { x: 100 }, springs.slide);
  // 40 of 48 milliseconds were for waiting.
  pass();
  expect(motion.now(late, "x")).toBeGreaterThan(0);
  expect(motion.now(late, "x")).toBeLessThan(motion.now(early, "x"));
  finish();
  expect(motion.now(late, "x")).toBe(100);
});

test("what already moves goes on while the next target waits", () => {
  const element = box();
  motion.to(element, { x: 200 }, springs.slide);
  run(4);
  const before = motion.now(element, "x");
  motion.to(element, { x: 0 }, { ...springs.slide, wait: 0.05 });
  pass();
  expect(motion.now(element, "x")).toBeGreaterThan(before);
  finish();
  expect(motion.now(element, "x")).toBe(0);
});

test("what the page has moved is seen where it was, and keeps its speed", () => {
  const [moved, other] = [box(), box()];
  for (const element of [moved, other]) {
    motion.to(element, { y: 100 }, springs.settle);
  }
  run(5);
  // The page puts it 60 pixels further up, so everything about it is 60 more.
  motion.shift(moved, { y: 60 });
  expect(at(moved)).toBeCloseTo(at(other) + 60);
  run(3);
  expect(at(moved)).toBeCloseTo(at(other) + 60);
  motion.to(moved, { y: 160 }, { ...springs.settle, wait: 0.05 });
  motion.shift(moved, { y: -10 });
  finish();
  expect([at(moved), at(other)]).toEqual([150, 100]);
  // One that never moved, or has arrived, is only put there.
  const still = box();
  motion.shift(still, { y: 7 });
  expect(at(still)).toBe(7);
  expect(frames.size).toBe(0);
  motion.set(still, { y: 0 });
});

test("another target replaces one that still waits", () => {
  const element = box();
  const [first, second] = [vi.fn(), vi.fn()];
  motion.to(element, { x: 100 }, { wait: 0.1, onRest: first });
  run(2);
  motion.to(element, { x: -30 }, { onRest: second });
  let highest = 0;
  finish(() => {
    highest = Math.max(highest, motion.now(element, "x"));
  });
  expect(highest).toBe(0);
  expect(motion.now(element, "x")).toBe(-30);
  expect(first).not.toHaveBeenCalled();
  expect(second).toHaveBeenCalledTimes(1);
});

// 2. There is one loop for all, and none when nothing moves.

test("all elements share one frame, and it stops when they have arrived", () => {
  expect(frames.size).toBe(0);
  const all = [box(), box(), box()];
  for (const element of all) {
    motion.to(element, { x: 100 });
    expect(frames.size).toBe(1);
  }
  run(5);
  expect(frames.size).toBe(1);
  finish();
  expect(frames.size).toBe(0);
  run(5);
  expect(frames.size).toBe(0);
  // It starts again without counting the time in between.
  clock += 60_000;
  motion.to(all[0] as HTMLElement, { x: 0 });
  expect(frames.size).toBe(1);
  pass();
  expect(motion.now(all[0] as HTMLElement, "x")).toBeGreaterThan(80);
  finish();
});

test("a late frame counts as 34 milliseconds at most", () => {
  const [late, usual] = [box(), box()];
  motion.to(late, { x: 100 });
  pass(5000);
  const after = motion.now(late, "x");
  motion.set(late, { x: 0 });
  motion.to(usual, { x: 100 });
  pass(34);
  expect(after).toBeCloseTo(motion.now(usual, "x"), 6);
  expect(after).toBeLessThan(30);
  finish();
});

// 3. The spring.

test("it follows the equation of a damped spring", () => {
  const element = box();
  const { r, d } = springs.settle;
  expect(d).toBe(1);
  motion.to(element, { x: 100 }, springs.settle);
  const w = (2 * Math.PI) / r;
  for (let index = 1; index <= 15; index++) {
    pass(16);
    const time = index * 0.016;
    const exact = 100 * (1 - (1 + w * time) * Math.exp(-w * time));
    expect(Math.abs(motion.now(element, "x") - exact)).toBeLessThan(2.5);
  }
  finish();
});

test("the course hardly depends on how often there are frames", () => {
  const [slow, fast] = [box(), box()];
  motion.to(slow, { x: 100 }, springs.pop);
  for (let index = 0; index < 4; index++) {
    pass(32);
  }
  const after = motion.now(slow, "x");
  motion.set(slow, { x: 0 });
  motion.to(fast, { x: 100 }, springs.pop);
  for (let index = 0; index < 32; index++) {
    pass(4);
  }
  expect(after).toBeCloseTo(motion.now(fast, "x"), 6);
  finish();
});

test("only a damping below 1 goes too far", () => {
  const highest = (spring: { r: number; d: number }) => {
    const element = box();
    motion.to(element, { x: 1000 }, spring);
    let most = 0;
    finish(() => {
      most = Math.max(most, motion.now(element, "x"));
    });
    return most;
  };
  expect(highest(springs.slide)).toBe(1000);
  expect(highest(springs.pop)).toBeGreaterThan(1001);
  // As far as the equation says, but for what happens between two frames.
  const exact = 1000 * (1 + Math.exp((-Math.PI * 0.35) / Math.sqrt(1 - 0.35 ** 2)));
  expect(Math.abs(highest({ r: 0.5, d: 0.35 }) - exact)).toBeLessThan(20);
});

// 4. and 5. Where it ends, and what stays behind.

test.each(Object.entries(springs))("%s ends exactly at the target, soon", (_, spring) => {
  const element = box();
  motion.set(element, { x: 0, y: 0, s: 1, o: 1, h: 0, w: 0 });
  motion.to(element, { x: 300, y: -200, s: 0.5, o: 0.25, h: 123, w: 45 }, spring);
  // One that swings more needs longer until it is at rest.
  expect(finish() * 0.016).toBeLessThan(spring.r * 3 * Math.max(1, 0.85 / spring.d));
  expect((["x", "y", "s", "o", "h", "w"] as const).map((key) => motion.now(element, key))).toEqual([
    300, -200, 0.5, 0.25, 123, 45,
  ]);
  expect(element.style.transform).toBe("translate3d(300px, -200px, 0) scale(0.5)");
  expect(element.style.opacity).toBe("0.25");
  expect(element.style.height).toBe("123px");
  expect(element.style.width).toBe("45px");
  expect(element.style.willChange).toBe("");
});

test("nothing stays behind where the page puts it, but the height does", () => {
  const element = box();
  motion.set(element, { x: 10, s: 0.9, o: 0, h: 5 });
  expect(element.style.transform).toBe("translate3d(10px, 0px, 0) scale(0.9)");
  expect(element.style.opacity).toBe("0");
  motion.to(element, { x: 0, s: 1, o: 1, h: 50 });
  run(2);
  expect(element.style.transform).not.toBe("");
  expect(element.style.willChange).toBe("transform, opacity");
  finish();
  expect(element.style.transform).toBe("");
  expect(element.style.opacity).toBe("");
  expect(element.style.willChange).toBe("");
  expect(element.style.height).toBe("50px");
});

test("a height that was cleared is measured again", () => {
  const element = box();
  const height = vi.spyOn(element, "offsetHeight", "get").mockReturnValue(80);
  motion.set(element, { h: 0 });
  motion.to(element, { h: 80 }, { onRest: () => (element.style.height = "") });
  finish();
  expect(element.style.height).toBe("");
  // Another animation of the element does not bring it back.
  motion.to(element, { x: 5 });
  finish();
  expect(element.style.height).toBe("");
  height.mockReturnValue(120);
  expect(motion.now(element, "h")).toBe(120);
  motion.to(element, { h: 0 });
  pass(4);
  expect(motion.now(element, "h")).toBeGreaterThan(110);
  finish();
  expect(element.style.height).toBe("0px");
});

test("the opacity and the height stay within what is possible", () => {
  const element = box();
  motion.set(element, { o: 0, h: 100 });
  motion.to(element, { o: 1, h: 0 }, { r: 0.3, d: 0.3 });
  finish(() => {
    const { opacity, height } = element.style;
    expect(Number(opacity || 1)).toBeLessThanOrEqual(1);
    expect(Number.parseFloat(height)).toBeGreaterThanOrEqual(0);
  });
});

test("an element that replaces another one goes on with its position, speed and target", () => {
  const [old, next, twin] = [box(), box(), box()];
  const onRest = vi.fn();
  for (const element of [old, twin]) {
    motion.to(element, { y: 200, s: 0.9 }, { ...springs.fan, onRest });
  }
  run(6);
  old.remove();
  motion.adopt(next, old);
  expect(next.style.transform).toBe(twin.style.transform);
  run(3);
  expect(motion.now(next, "y")).toBeGreaterThan(100);
  expect(next.style.transform).toBe(twin.style.transform);
  // In another place and on another way, it does not start from a standstill.
  for (const element of [next, twin]) {
    motion.shift(element, { y: -50 });
    motion.to(element, { y: 0, s: 1 }, springs.front);
  }
  expect(speed(next, "y")).toBeGreaterThan(100);
  expect(next.style.transform).toBe(twin.style.transform);
  finish();
  expect(next.style.transform).toBe("");
  expect(onRest).not.toHaveBeenCalled();
});

// 6. Elements that are gone.

test("an element that has left the page is dropped without a call", () => {
  const [gone, stays] = [box(), box()];
  const onRest = vi.fn();
  motion.to(gone, { x: 100 }, { onRest });
  motion.to(stays, { x: 100 });
  run(3);
  gone.remove();
  const at = motion.now(gone, "x");
  run(3);
  expect(motion.now(gone, "x")).toBe(at);
  finish();
  expect(onRest).not.toHaveBeenCalled();
  expect(motion.now(stays, "x")).toBe(100);

  motion.to(stays, { x: 0 }, { onRest });
  run(2);
  stays.remove();
  pass();
  expect(frames.size).toBe(0);
  expect(onRest).not.toHaveBeenCalled();
});

// 7. What `onRest` may do.

test("`onRest` can start the same element again", () => {
  const element = box();
  const onRest = vi.fn();
  motion.to(
    element,
    { x: 100 },
    { onRest: () => motion.to(element, { x: 0 }, { onRest }) },
  );
  for (let count = 0; count < 200 && motion.now(element, "x") !== 100; count++) {
    pass();
  }
  expect(frames.size).toBe(1);
  expect(onRest).not.toHaveBeenCalled();
  finish();
  expect(motion.now(element, "x")).toBe(0);
  expect(onRest).toHaveBeenCalledTimes(1);
});

test("an `onRest` that fails does not stop the others", () => {
  const report = vi.fn();
  vi.stubGlobal("reportError", report);
  const [bad, good] = [box(), box()];
  const onRest = vi.fn();
  const error = new Error("no");
  motion.to(bad, { x: 10 }, {
    onRest: () => {
      throw error;
    },
  });
  motion.to(good, { x: 10 }, { onRest });
  finish();
  expect(report).toHaveBeenCalledExactlyOnceWith(error);
  expect(onRest).toHaveBeenCalledTimes(1);
});

// 8. When nothing should move.

test("nothing moves if the user wants that, if the page is hidden or if nobody knows", () => {
  expect(isStill()).toBe(false);
  prefersLess = true;
  expect(isStill()).toBe(true);
  prefersLess = false;
  hidden = true;
  expect(isStill()).toBe(true);
  hidden = false;
  vi.stubGlobal("matchMedia", undefined);
  expect(isStill()).toBe(true);
});

test.each(["reduced", "hidden", "unknown"])("%s: `to` arrives at once", (reason) => {
  prefersLess = reason === "reduced";
  hidden = reason === "hidden";
  if (reason === "unknown") {
    vi.stubGlobal("matchMedia", undefined);
  }
  const element = box();
  const onRest = vi.fn();
  motion.to(element, { x: 100, h: 20 }, { ...springs.fly, wait: 1, v: { x: 500 }, onRest });
  expect(onRest).toHaveBeenCalledTimes(1);
  expect(element.style.transform).toBe("translate3d(100px, 0px, 0) scale(1)");
  expect(element.style.height).toBe("20px");
  expect(element.style.willChange).toBe("");
  expect(frames.size).toBe(0);
  // There is no speed left for later.
  prefersLess = hidden = false;
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  motion.to(element, { x: 100 });
  expect(speed(element, "x")).toBe(0);
  finish();
});

test("with reduced motion, what appears still fades in", () => {
  prefersLess = true;
  const element = box();
  const animate = vi.fn();
  element.animate = animate;
  motion.set(element, { s: 0.92, o: 0 });
  motion.to(element, { s: 1, o: 1 }, springs.pop);
  expect(animate).toHaveBeenCalledExactlyOnceWith([{ opacity: 0 }, { opacity: 1 }], 120);
  expect(element.style.opacity).toBe("");
  // Not what disappears or only moves.
  motion.to(element, { o: 0 });
  motion.to(element, { x: 9 });
  expect(animate).toHaveBeenCalledTimes(1);
});

test("everything arrives when the page is hidden on the way, also what still waits", () => {
  const [moving, waiting] = [box(), box()];
  const [first, second] = [vi.fn(), vi.fn()];
  motion.to(moving, { x: 100, o: 0.5 }, { onRest: first });
  run(3);
  motion.to(waiting, { y: 50 }, { wait: 2, onRest: second });
  run(1);
  hide(true);
  expect(frames.size).toBe(0);
  expect([motion.now(moving, "x"), motion.now(moving, "o"), motion.now(waiting, "y")]).toEqual([
    100, 0.5, 50,
  ]);
  expect(moving.style.transform).toBe("translate3d(100px, 0px, 0) scale(1)");
  expect(moving.style.willChange).toBe("");
  expect([first.mock.calls.length, second.mock.calls.length]).toEqual([1, 1]);
  hide(false);
  run(3);
  expect(frames.size).toBe(0);
  expect(first).toHaveBeenCalledTimes(1);
});
