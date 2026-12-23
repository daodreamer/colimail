// The components that move something, with animations. Everything else about them is tested without.
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode, useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { motion } from "@/motion";

import { Menu, type MenuPlace } from "./menu";
import { StarIcon } from "./star-icon";
import { Segmented } from "./ui/segmented";

let frames = new Map<number, FrameRequestCallback>();
let nextId = 1;
let clock = 1000;

beforeEach(() => {
  frames = new Map();
  vi.spyOn(performance, "now").mockImplementation(() => clock);
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    frames.set(nextId, callback);
    return nextId++;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => void frames.delete(id));
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
});

afterEach(() => {
  cleanup();
  pass();
  expect(frames.size).toBe(0);
  vi.unstubAllGlobals();
});

function pass(): void {
  clock += 16;
  const callbacks = [...frames.values()];
  frames.clear();
  for (const callback of callbacks) {
    callback(clock);
  }
}
function finish(): void {
  for (let count = 0; frames.size > 0; count++) {
    expect(count).toBeLessThan(200);
    pass();
  }
}

const surface = () => screen.getByRole("menu").firstElementChild as HTMLElement;

function Opener({ onChoose = () => {}, onKey = () => {} }) {
  const [place, setPlace] = useState<MenuPlace | null>(null);
  return (
    <div data-testid="pane" onKeyDown={onKey} onContextMenu={() => setPlace({ x: 30, y: 40 })}>
      <button type="button" onClick={() => setPlace({ x: 5, y: 6 })}>
        Open
      </button>
      {place && (
        <Menu
          label="Actions"
          items={[
            { label: "One", onChoose },
            { label: "Two", onChoose },
          ]}
          place={place}
          onClose={() => setPlace(null)}
        />
      )}
    </div>
  );
}

test("a menu grows into place, also if React mounts it twice, and can be used at once", () => {
  render(
    <StrictMode>
      <Opener />
    </StrictMode>,
  );
  expect(frames.size).toBe(0);
  screen.getByRole("button", { name: "Open" }).focus();
  fireEvent.click(screen.getByRole("button", { name: "Open" }));
  expect(screen.getAllByRole("menu")).toHaveLength(1);
  expect(motion.now(surface(), "s")).toBe(0.92);
  expect(motion.now(surface(), "o")).toBe(0);
  expect(document.activeElement).toBe(screen.getByRole("menuitem", { name: "One" }));
  pass();
  pass();
  expect(motion.now(surface(), "o")).toBeGreaterThan(0);
  expect(frames.size).toBe(1);
  finish();
  expect(surface().style.transform).toBe("");
  expect(surface().style.opacity).toBe("");
});

test("a menu is outside of the pane but still belongs to it", () => {
  const onChoose = vi.fn();
  const onKey = vi.fn();
  render(<Opener onChoose={onChoose} onKey={onKey} />);
  const opener = screen.getByRole("button", { name: "Open" });
  opener.focus();
  fireEvent.click(opener);
  const menu = screen.getByRole("menu");
  expect(screen.getByTestId("pane").contains(menu)).toBe(false);
  expect(menu.parentElement).toBe(document.body);

  // The keys of the menu are not for the pane. A click with the other button opens nothing else.
  fireEvent.keyDown(document.activeElement as Element, { key: "ArrowDown" });
  expect(document.activeElement?.textContent).toBe("Two");
  expect(onKey).not.toHaveBeenCalled();
  expect(fireEvent.contextMenu(menu)).toBe(false);
  expect(menu.style.left).toBe("5px");
  // Its edge does not take the focus away.
  expect(fireEvent.mouseDown(surface())).toBe(false);

  // Pressing inside keeps it open, and outside closes it, also on the way.
  fireEvent.pointerDown(screen.getByRole("menuitem", { name: "Two" }));
  expect(screen.queryByRole("menu")).not.toBeNull();
  fireEvent.pointerDown(document.body);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(opener);

  fireEvent.click(opener);
  pass();
  fireEvent.click(screen.getByRole("menuitem", { name: "One" }));
  expect(onChoose).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("menu")).toBeNull();
});

test("a menu stays inside of the window", () => {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, 150, 90),
  );
  render(
    <Menu
      label="Actions"
      items={[{ label: "One", onChoose: () => {} }]}
      place={{ x: window.innerWidth - 10, y: window.innerHeight - 20 }}
      onClose={() => {}}
    />,
  );
  const { left, top } = screen.getByRole("menu").style;
  expect([left, top]).toEqual([
    `${window.innerWidth - 150}px`,
    `${window.innerHeight - 90}px`,
  ]);
  // It still grows out of the place where it was opened.
  expect(surface().style.transformOrigin).toBe("140px 70px");
});

test("a star only bounces when it changes", () => {
  const view = (flagged: boolean) => (
    <StrictMode>
      <StarIcon flagged={flagged} />
    </StrictMode>
  );
  const { container, rerender } = render(view(true));
  const moved = container.firstElementChild as HTMLElement;
  rerender(view(true));
  expect(frames.size).toBe(0);
  rerender(view(false));
  expect(motion.now(moved, "s")).toBe(0.6);
  // Quickly there and back ends where it was.
  for (let count = 0; count < 10; count++) {
    pass();
    rerender(view(count % 2 === 0));
  }
  finish();
  expect(moved.style.transform).toBe("");
});

/** happy-dom has no layout: every letter of a label is 10 pixels wide. */
function layOut(): void {
  const width = (element: Element | null) => (element?.textContent?.length ?? 0) * 10;
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    return width(this);
  });
  vi.spyOn(HTMLElement.prototype, "offsetLeft", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    let left = 0;
    for (let at = this.previousElementSibling; at; at = at.previousElementSibling) {
      left += width(at);
    }
    return left;
  });
}

function Choice({ labels }: { labels: readonly [string, string, string] }) {
  const [value, setValue] = useState<"a" | "b" | "c">("a");
  return (
    <>
      <span id="name">Theme</span>
      <Segmented
        labelledBy="name"
        value={value}
        segments={[
          { value: "a", label: labels[0] },
          { value: "b", label: labels[1] },
          { value: "c", label: labels[2] },
        ]}
        onChange={setValue}
      />
    </>
  );
}

test("the pill slides to what is chosen, which counts at once", () => {
  layOut();
  const { rerender } = render(<Choice labels={["System", "Light", "Dark"]} />, {
    wrapper: StrictMode,
  });
  const middle = screen.getByRole("radiogroup").firstElementChild as HTMLElement;
  const pill = middle.firstElementChild as HTMLElement;
  const at = () => motion.now(middle, "x");
  const choose = (name: string) => fireEvent.click(screen.getByRole("radio", { name }));
  // It is there from the start.
  expect([at(), pill.style.width, frames.size]).toEqual([30, "60px", 0]);

  choose("Dark");
  expect(screen.getByRole<HTMLInputElement>("radio", { name: "Dark" }).checked).toBe(true);
  expect([at(), pill.style.width]).toEqual([30, "40px"]);
  pass();
  pass();
  expect(at()).toBeGreaterThan(30);
  // Back on the way: it starts where it is.
  const between = at();
  choose("Light");
  expect(at()).toBe(between);
  finish();
  expect([at(), pill.style.width]).toEqual([85, "50px"]);

  // Other labels move it without an animation.
  act(() => rerender(<Choice labels={["跟随系统", "浅色", "深色"]} />));
  expect([at(), pill.style.width, frames.size]).toEqual([50, "20px", 0]);
});
