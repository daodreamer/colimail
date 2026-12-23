import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { flyAway, targetOf } from "./fly";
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
function finish(onFrame = () => {}): void {
  for (let count = 0; frames.size > 0; count++) {
    expect(count).toBeLessThan(200);
    pass();
    onFrame();
  }
}

const place = (element: Element, x: number, y: number, width: number, height: number) =>
  vi.spyOn(element, "getBoundingClientRect").mockReturnValue(new DOMRect(x, y, width, height));
const get = (id: string) => document.getElementById(id) as HTMLElement;

/** Two accounts, 32 pixels for each line, in a pane that is `height` high. */
function pane(height = 1000): void {
  document.body.innerHTML = `
    <div data-folder-pane><nav id="nav">
      <button id="one" data-account-id="1"></button>
      <div id="fold">
        <button id="archive" data-account-id="1" data-folder-id="11" data-folder-role="archive"></button>
        <button id="trash" data-account-id="1" data-folder-id="12" data-folder-role="trash"></button>
        <button id="plain" data-account-id="1" data-folder-id="13"></button>
      </div>
      <button id="two" data-account-id="2"></button>
      <button id="all" data-account-id="2" data-folder-id="21" data-folder-role="all"></button>
    </nav></div>`;
  place(get("nav"), 0, 0, 200, height);
  document.querySelectorAll("button").forEach((button, at) => place(button, 0, at * 32, 200, 32));
}

test("the target is the folder, or its account if the folder cannot be seen", () => {
  pane();
  expect(targetOf({ accountId: 1, role: "archive" })?.id).toBe("archive");
  expect(targetOf({ accountId: 1, role: "trash" })?.id).toBe("trash");
  expect(targetOf({ accountId: 1, folderId: 13 })?.id).toBe("plain");
  expect(targetOf({ accountId: 2, role: "all" })?.id).toBe("all");
  // It has none, and that of another account does not count.
  expect(targetOf({ accountId: 2, role: "trash" })?.id).toBe("two");
  // Folded up.
  get("fold").setAttribute("inert", "");
  expect(targetOf({ accountId: 1, role: "archive" })?.id).toBe("one");
  // Scrolled away, first the folder and then the account as well.
  pane(40);
  expect(targetOf({ accountId: 1, role: "trash" })?.id).toBe("one");
  expect(targetOf({ accountId: 2, role: "all" })).toBeNull();
  expect(targetOf({ accountId: 3, role: "all" })).toBeNull();
});

const card = () => document.querySelector<HTMLElement>("[data-flying]");
const from = () => new DOMRect(600, 100, 400, 600);
const text = { sender: "Ann", subject: "<b>Hi</b>" };

test("a card shrinks into the middle of the target, which grows for a moment", () => {
  pane();
  const target = get("trash");
  flyAway(from(), text, target);
  const element = card() as HTMLElement;
  expect(element.parentElement).toBe(document.body);
  expect(element.getAttribute("aria-hidden")).toBe("true");
  expect([...element.children].map((line) => line.textContent)).toEqual(["Ann", "<b>Hi</b>"]);
  expect(element.style.width).toBe("400px");
  let largest = 1;
  let end = {};
  finish(() => {
    largest = Math.max(largest, motion.now(target, "s"));
    if (element.isConnected) {
      end = { x: Math.round(motion.now(element, "x")), y: Math.round(motion.now(element, "y")) };
    }
  });
  // From (800, 400) to (100, 80).
  expect(end).toEqual({ x: -700, y: -320 });
  expect(card()).toBeNull();
  expect(largest).toBeGreaterThan(1.05);
  expect(target.style.transform).toBe("");
});

test("without a target the card fades where it is, and with less motion there is none", () => {
  flyAway(from(), text, null);
  const element = card() as HTMLElement;
  finish(() => expect(element.style.transform).toBe(""));
  expect(motion.now(element, "o")).toBe(0);
  expect(card()).toBeNull();
  prefersLess = true;
  flyAway(from(), text, null);
  expect(card()).toBeNull();
});

test("nothing is left of many cards, also if the target or the page goes away", () => {
  pane();
  for (let count = 0; count < 10; count++) {
    flyAway(from(), text, get("archive"));
    pass();
    pass();
  }
  get("archive").remove();
  finish();
  expect(card()).toBeNull();

  flyAway(from(), text, get("trash"));
  pass();
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  expect(card()).toBeNull();
  expect(get("trash").style.transform).toBe("");
  vi.restoreAllMocks();
});
