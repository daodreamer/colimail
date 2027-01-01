// The components that move something, with animations. Everything else about them is tested without.
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode, useRef, useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { motion } from "@/motion";
import { useShortcuts } from "@/shortcuts";

import { Dialog, useAsked } from "./dialog";
import { Drawer } from "./drawer";
import { Fold, MOST_MOVING_ROWS } from "./fold";
import { Gate } from "./lock";
import { LINK_EVENT, LinkDialog } from "./link-dialog";
import { Menu, type MenuPlace } from "./menu";
import { Notice, Notices } from "./notices";
import { StarIcon } from "./star-icon";
import { Segmented } from "./ui/segmented";
import { UserCorner } from "./user-corner";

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

  // The keys of the menu are not for the pane.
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

const panel = () => screen.getByRole("dialog").querySelector<HTMLElement>(".on-card") as HTMLElement;
const isLeaving = () => screen.getByRole("dialog").hasAttribute("data-leaving");
const button = (name: string) => screen.getByRole("button", { name });

/** Asks something, and again whenever the button is used. */
function Asking({
  onConfirm = () => {},
  onKey = () => {},
  closesOnShade = false,
  isPlain = false,
}) {
  const { asked, key, ask, done } = useAsked<string>();
  const [count, setCount] = useState(1);
  const next = () => {
    setCount(count + 1);
    ask(`Question ${count}`);
  };
  useShortcuts({ archive: onKey, help: next });
  return (
    <>
      <button type="button" onClick={next}>
        Ask
      </button>
      <input aria-label="Search" />
      {asked && (
        <Dialog
          key={key}
          title={asked}
          closesOnShade={closesOnShade}
          isPlain={isPlain}
          onClose={done}
        >
          {(close) => (
            <button
              type="button"
              onClick={() => {
                onConfirm();
                close();
              }}
            >
              OK
            </button>
          )}
        </Dialog>
      )}
    </>
  );
}

test("a dialog grows into place and fades, and what is clicked twice counts once", () => {
  const onConfirm = vi.fn();
  render(<Asking onConfirm={onConfirm} />, { wrapper: StrictMode });
  fireEvent.click(button("Ask"));
  expect(motion.now(panel(), "s")).toBe(0.94);
  finish();
  expect([panel().style.transform, panel().style.opacity]).toEqual(["", ""]);

  const confirm = button("OK");
  fireEvent.click(confirm);
  expect([isLeaving(), panel().inert]).toEqual([true, true]);
  pass();
  fireEvent.click(confirm);
  fireEvent.click(confirm);
  expect(onConfirm).toHaveBeenCalledTimes(1);
  finish();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(frames.size).toBe(0);
});

test("a dialog that a menu has opened returns the focus to where the menu was opened", () => {
  function Both() {
    const [isOpen, setOpen] = useState(false);
    return (
      <>
        <Opener onChoose={() => setOpen(true)} />
        {isOpen && (
          <Dialog title="Question" onClose={() => setOpen(false)}>
            {(close) => (
              <button type="button" onClick={close}>
                OK
              </button>
            )}
          </Dialog>
        )}
      </>
    );
  }
  render(<Both />);
  button("Open").focus();
  // What the browser remembers when a dialog opens, and happy-dom does not.
  const before: (Element | null)[] = [];
  vi.spyOn(HTMLDialogElement.prototype, "showModal").mockImplementation(() => {
    before.push(document.activeElement);
  });
  fireEvent.click(button("Open"));
  fireEvent.click(screen.getByRole("menuitem", { name: "One" }));
  expect(before).toEqual([button("Open")]);
  finish();
});

test("a dialog that is still growing can be closed, and Escape twice closes it at once", () => {
  render(<Asking />);
  fireEvent.click(button("Ask"));
  pass();
  pass();
  const before = motion.now(panel(), "s");
  const dialog = screen.getByRole<HTMLDialogElement>("dialog");
  expect(fireEvent(dialog, new Event("cancel", { cancelable: true }))).toBe(false);
  expect(isLeaving()).toBe(true);
  expect(motion.now(panel(), "s")).toBe(before);
  pass();
  // The browser does not ask the second time.
  act(() => dialog.close());
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("only a dialog that allows it closes with a click next to it", () => {
  const shade = () => document.querySelector("[data-shade]") as Element;
  const { rerender } = render(<Asking />);
  fireEvent.click(button("Ask"));
  fireEvent.click(shade());
  expect(isLeaving()).toBe(false);
  rerender(<Asking closesOnShade />);
  fireEvent.click(shade());
  expect(isLeaving()).toBe(true);
  finish();
});

test("a question that comes up while the last one fades stays", async () => {
  mockIPC(() => null, { shouldMockEvents: true });
  const { unmount } = render(<LinkDialog onMail={() => {}} />);
  const link = (target: string) =>
    act(() => emit(LINK_EVENT, { target, address: `https://${target}/` }));
  await link("one.example");
  fireEvent.click(button("Cancel"));
  pass();
  expect(isLeaving()).toBe(true);
  await link("two.example");
  finish();
  expect(isLeaving()).toBe(false);
  expect(screen.getByRole("dialog").textContent).toContain("two.example");
  fireEvent.click(button("Cancel"));
  finish();
  expect(screen.queryByRole("dialog")).toBeNull();
  unmount();
  await act(async () => {});
  clearMocks();
});

test("a key ends a dialog that fades, and then does what it always does", () => {
  const onKey = vi.fn();
  render(<Asking onKey={onKey} />);
  const leave = () => {
    fireEvent.click(button("Ask"));
    pass();
    fireEvent.click(button("OK"));
    pass();
    expect(isLeaving()).toBe(true);
  };
  const press = (key: string, more = {}) =>
    fireEvent.keyDown(document.activeElement ?? document.body, { key, ...more });

  leave();
  // It was already held when the dialog was closed.
  press("e", { repeat: true });
  expect([onKey.mock.calls.length, isLeaving()]).toEqual([0, true]);
  press("e");
  expect(onKey).toHaveBeenCalledTimes(1);
  expect(screen.queryByRole("dialog")).toBeNull();

  // The same one can come back at once.
  leave();
  press("?");
  expect(isLeaving()).toBe(false);
  finish();
  expect(screen.getByRole("dialog")).toBeTruthy();
  fireEvent.click(button("OK"));
  finish();

  // The key goes to the field that gets the focus back. happy-dom does not return it itself.
  const field = screen.getByRole("textbox", { name: "Search" });
  const typed = vi.fn();
  field.addEventListener("keydown", typed);
  leave();
  const { close } = HTMLDialogElement.prototype;
  vi.spyOn(HTMLDialogElement.prototype, "close").mockImplementation(function (
    this: HTMLDialogElement,
  ) {
    close.call(this);
    field.focus();
  });
  press("e");
  expect(typed).toHaveBeenCalledTimes(1);
  expect(onKey).toHaveBeenCalledTimes(1);
});

test("a dialog opens and closes whatever goes wrong with the animations", () => {
  const reported = vi.fn();
  vi.stubGlobal("reportError", reported);
  vi.spyOn(motion, "to").mockImplementation(() => {
    throw new Error("broken");
  });
  render(<Asking />);
  fireEvent.click(button("Ask"));
  expect(panel().style.opacity).toBe("");
  fireEvent.click(button("OK"));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(reported).toHaveBeenCalledTimes(2);
});

test("a dialog also closes if there are no frames", () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  render(<Asking />);
  fireEvent.click(button("Ask"));
  finish();
  fireEvent.click(button("OK"));
  act(() => void vi.advanceTimersByTime(900));
  expect(isLeaving()).toBe(true);
  act(() => void vi.advanceTimersByTime(200));
  expect(screen.queryByRole("dialog")).toBeNull();
  vi.useRealTimers();
});

test("a plain dialog does without animations", () => {
  const spies = [vi.spyOn(motion, "to"), vi.spyOn(motion, "set")];
  render(<Asking isPlain />);
  fireEvent.click(button("Ask"));
  expect(screen.getByRole("dialog")).toBeTruthy();
  fireEvent.click(button("OK"));
  expect(screen.queryByRole("dialog")).toBeNull();
  for (const spy of spies) {
    expect(spy).not.toHaveBeenCalled();
  }
});

const HEIGHT = 600;
/** A window with a sheet that is `HEIGHT` tall. */
function Sheet({ onKey = () => {} }) {
  const [isOpen, setOpen] = useState(false);
  const behind = useRef<HTMLDivElement>(null);
  useShortcuts({ archive: onKey });
  return (
    <>
      <div ref={behind} data-testid="window">
        <button type="button" onClick={() => setOpen(true)}>
          Settings
        </button>
      </div>
      {isOpen && (
        <Dialog kind="sheet" behind={behind} title="Settings" onClose={() => setOpen(false)}>
          {() => <button type="button">Inside</button>}
        </Dialog>
      )}
    </>
  );
}
function openSheet(props = {}) {
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(HEIGHT);
  const { unmount } = render(<Sheet {...props} />, { wrapper: StrictMode });
  fireEvent.click(button("Settings"));
  return unmount;
}
const behind = () => screen.getByTestId("window");
const bar = () => document.querySelector("[data-bar]") as HTMLElement;
const sheetShade = () => document.querySelector("[data-shade]") as HTMLElement;
/** The positions of the sheet, the shade and the window. */
const poses = () => [
  motion.now(panel(), "y"),
  motion.now(sheetShade(), "o"),
  motion.now(behind(), "s"),
  motion.now(behind(), "y"),
];
const UP = [0, 1, 0.95, 14];
const isUp = () => expect(poses()).toEqual(UP);
const isGone = () => {
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(behind().style.transform).toBe("");
  expect(behind().dataset.receded).toBeUndefined();
  expect(frames.size).toBe(0);
};
const pointer = { pointerId: 1, isPrimary: true, button: 0, buttons: 1 };
const grab = (clientY: number) => fireEvent.pointerDown(bar(), { ...pointer, clientY });
/** Moves the pointer in steps of 16 ms, outside of the sheet. */
function pull(...places: number[]) {
  for (const clientY of places) {
    pass();
    fireEvent.pointerMove(document.body, { ...pointer, clientY });
  }
}
const letGo = (clientY: number, type: "pointerUp" | "pointerCancel" = "pointerUp") =>
  fireEvent[type](document.body, { ...pointer, buttons: 0, clientY });
/** Holds the pointer still until it has no speed. */
const hold = (clientY: number) => {
  clock += 100;
  pull(clientY);
};

test("a sheet comes up while the window steps back, and leaves nothing behind", () => {
  openSheet();
  expect(poses()).toEqual([HEIGHT + 20, 0, 1, 0]);
  expect(behind().dataset.receded).toBe("");
  expect(document.activeElement).toBe(button("Inside"));
  pass();
  pass();
  const [y = 0, , s] = poses();
  expect(y).toBeLessThan(HEIGHT + 20);
  expect(s).toBeLessThan(1);
  // It can be closed on the way, and starts from there.
  fireEvent.click(button("Close"));
  expect(poses()[0]).toBe(y);
  let last: (number | undefined)[] = [];
  for (let count = 0; screen.queryByRole("dialog"); count++) {
    expect(count).toBeLessThan(60);
    last = poses();
    pass();
  }
  // It does not block the window while it is invisible.
  expect(last[0]).toBeGreaterThan(HEIGHT);
  expect(last[2]).toBeCloseTo(1, 3);
  finish();
  isGone();

  fireEvent.click(button("Settings"));
  finish();
  isUp();
  expect(panel().style.transform).toBe("");
  fireEvent.click(sheetShade());
  expect(isLeaving()).toBe(true);
  finish();
  isGone();
});

test("a sheet follows the pointer exactly, and goes back up if it was not pulled far enough", () => {
  openSheet();
  finish();
  grab(100);
  pull(130, 250);
  [150, 0.75, 0.9625, 10.5].forEach((place, index) =>
    expect(poses()[index]).toBeCloseTo(place),
  );
  // Upwards it hardly gives way.
  pull(0);
  expect(poses()).toEqual([-20, 1, 0.95, 14]);
  pull(200, 380);
  hold(380);
  letGo(380);
  expect(isLeaving()).toBe(false);
  expect(poses()[0]).toBe(280);
  finish();
  isUp();
  // It is over.
  pull(500);
  isUp();
});

test("a sheet that is let go quickly closes, although it was not pulled far", () => {
  openSheet();
  finish();
  grab(100);
  pull(110, 130, 160, 200);
  letGo(200);
  expect(isLeaving()).toBe(true);
  // It keeps its speed.
  pass();
  expect(poses()[0]).toBeGreaterThan(120);
  finish();
  isGone();
});

test("a sheet that is thrown upwards stays, although it was pulled far", () => {
  openSheet();
  finish();
  grab(100);
  pull(300, 500);
  hold(500);
  pull(470, 440, 410);
  letGo(410);
  expect(isLeaving()).toBe(false);
  finish();
  isUp();
});

test("a sheet that was pulled over the half closes, also if the pointer is outside of the window", () => {
  openSheet();
  finish();
  grab(100);
  pull(300, 5000);
  hold(5000);
  expect(poses()).toEqual([4900, 0, 1, 0]);
  pull(405);
  hold(405);
  fireEvent.pointerUp(document.documentElement, { ...pointer, buttons: 0, clientX: -300, clientY: 405 });
  expect(isLeaving()).toBe(true);
  finish();
  isGone();
});

test("Escape while a sheet is pulled closes it from where it is, and the pointer has no say anymore", () => {
  openSheet();
  finish();
  grab(100);
  pull(150);
  fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }));
  expect(isLeaving()).toBe(true);
  expect(poses()[0]).toBe(50);
  pass();
  const [y] = poses();
  fireEvent.pointerMove(document.body, { ...pointer, clientY: 90 });
  letGo(90);
  expect(poses()[0]).toBe(y);
  finish();
  isGone();
});

test("a sheet is also let go if nobody could tell when, and can be caught on its way", () => {
  openSheet();
  pass();
  pass();
  const y = poses()[0] as number;
  // It stops under the pointer, without a jump.
  grab(100);
  expect(poses()[0]).toBe(y);
  pass();
  expect(poses()[0]).toBe(y);
  hold(100 - y);
  expect(poses()[0]).toBeCloseTo(0);
  hold(150 - y);
  fireEvent.pointerMove(document.body, { ...pointer, buttons: 0, clientY: 900 });
  expect(isLeaving()).toBe(false);
  finish();
  isUp();

  grab(100);
  hold(200);
  letGo(0, "pointerCancel");
  expect(isLeaving()).toBe(false);
  finish();
  isUp();

  // Not with another button or another finger, and not by the button that closes it.
  fireEvent.pointerDown(bar(), { ...pointer, button: 2, clientY: 100 });
  pull(300);
  fireEvent.pointerDown(button("Close"), { ...pointer, clientY: 100 });
  pull(300);
  grab(100);
  fireEvent.pointerMove(document.body, { ...pointer, pointerId: 2, clientY: 300 });
  isUp();
  letGo(100);
  finish();
});

test("a key while a sheet leaves puts the window back at once, and so does taking it away", () => {
  const onKey = vi.fn(() => expect(behind().style.transform).toBe(""));
  const unmount = openSheet({ onKey });
  finish();
  fireEvent.click(button("Close"));
  pass();
  expect(behind().style.transform).not.toBe("");
  fireEvent.keyDown(document.body, { key: "e" });
  expect(onKey).toHaveBeenCalledTimes(1);
  finish();
  isGone();

  fireEvent.click(button("Settings"));
  finish();
  grab(100);
  pull(200);
  const window = behind();
  unmount();
  expect(window.style.transform).toBe("");
  pull(300);
});

test("opening and closing a sheet ten times ends as the last one says", () => {
  openSheet();
  for (let count = 0; count < 10; count++) {
    pass();
    pass();
    fireEvent.click(button("Close"));
    pass();
    // The browser keeps the button from being used until then, but not a key.
    fireEvent.keyDown(document.body, { key: "x" });
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(button("Settings"));
  }
  finish();
  isUp();
  fireEvent.click(button("Close"));
  finish();
  isGone();
});

/** Rows with a height of 33, because there is no layout here. */
function layOutRows(count: () => number) {
  vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
    return Number(this.dataset.foldRow ?? 0) * 33 + 1;
  });
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (
    this: HTMLElement,
  ) {
    return this.style.height === "" ? count() * 33 : Number.parseFloat(this.style.height);
  });
}

function Folders({ count, isFolded }: { count: number; isFolded: boolean }) {
  return (
    <Fold id="folders" isFolded={isFolded}>
      {Array.from({ length: count }, (_, index) => (
        <div key={index} data-fold-row={index} />
      ))}
    </Fold>
  );
}
const box = () => document.getElementById("folders") as HTMLElement;
const foldRows = () => [...box().querySelectorAll<HTMLElement>("[data-fold-row]")];
const isInPlace = () =>
  box().style.height === "" && foldRows().every((row) => row.style.transform === "");

test("folders fold up one under the other, and open again from where they are", () => {
  layOutRows(() => 5);
  const { rerender } = render(<Folders count={5} isFolded={false} />);
  expect(frames.size).toBe(0);
  expect(isInPlace()).toBe(true);

  rerender(<Folders count={5} isFolded />);
  expect(box().inert).toBe(true);
  // The last one starts, and is under those above it.
  pass();
  const [first, last] = [foldRows()[0] as HTMLElement, foldRows()[4] as HTMLElement];
  expect(motion.now(last, "y")).toBeLessThan(0);
  expect(motion.now(first, "y")).toBe(0);
  expect(Number(first.style.zIndex)).toBeGreaterThan(Number(last.style.zIndex));
  for (let count = 0; count < 8; count++) {
    pass();
  }
  const [y, h] = [motion.now(last, "y"), motion.now(box(), "h")];
  expect(h).toBeGreaterThan(0);
  expect(h).toBeLessThan(165);

  rerender(<Folders count={5} isFolded={false} />);
  expect(motion.now(last, "y")).toBe(y);
  expect(motion.now(box(), "h")).toBe(h);
  finish();
  expect(isInPlace()).toBe(true);

  rerender(<Folders count={5} isFolded />);
  finish();
  expect(box().style.height).toBe("0px");
  // All of them are above the edge that cuts them off.
  foldRows().forEach((row, index) => {
    expect(index * 33 + 1 + motion.now(row, "y") + 32).toBeLessThanOrEqual(9);
  });
});

test("folding ten times in a row ends as the last click says", () => {
  layOutRows(() => 6);
  const { rerender } = render(<Folders count={6} isFolded={false} />);
  for (let count = 1; count <= 10; count++) {
    rerender(<Folders count={6} isFolded={count % 2 === 1} />);
    pass();
    pass();
  }
  finish();
  expect(isInPlace()).toBe(true);
  expect(box().inert).toBe(false);
});

test("folders that are folded from the start do not move until they open", () => {
  let count = 0;
  layOutRows(() => count);
  const { rerender } = render(
    <StrictMode>
      <Folders count={0} isFolded />
    </StrictMode>,
  );
  expect(box().style.height).toBe("0px");
  // They are read later.
  count = 3;
  rerender(
    <StrictMode>
      <Folders count={3} isFolded />
    </StrictMode>,
  );
  expect(frames.size).toBe(0);
  expect(box().style.height).toBe("0px");
  rerender(
    <StrictMode>
      <Folders count={3} isFolded={false} />
    </StrictMode>,
  );
  expect(motion.now(foldRows()[2] as HTMLElement, "y")).toBeLessThan(-66);
  finish();
  expect(isInPlace()).toBe(true);
});

test("with very many folders only the height moves, also if there were fewer just now", () => {
  let count = 3;
  layOutRows(() => count);
  const { rerender } = render(<Folders count={count} isFolded={false} />);
  rerender(<Folders count={count} isFolded />);
  finish();
  count = MOST_MOVING_ROWS + 1;
  rerender(<Folders count={count} isFolded />);
  rerender(<Folders count={count} isFolded={false} />);
  pass();
  pass();
  expect(foldRows().every((row) => row.style.transform === "")).toBe(true);
  expect(motion.now(box(), "h")).toBeGreaterThan(0);
  finish();
  expect(isInPlace()).toBe(true);
});

function Drawn({ onUse = () => {} }) {
  const [isOpen, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(!isOpen)}>
        Folders
      </button>
      <Drawer isOpen={isOpen} label="Folders" onClose={() => setOpen(false)}>
        <button type="button" data-pane-focus="" onClick={onUse}>
          Inbox
        </button>
      </Drawer>
    </>
  );
}
const drawn = () => screen.getByRole("dialog");
const cover = () => drawn().parentElement as HTMLElement;
const toggleDrawer = () => fireEvent.click(button("Folders"));

test("a drawer slides in and out, turns back on the way, and is gone afterwards", () => {
  render(<Drawn />, { wrapper: StrictMode });
  expect([screen.queryByRole("dialog"), frames.size]).toEqual([null, 0]);
  toggleDrawer();
  expect(motion.now(drawn(), "x")).toBeLessThan(-264);
  // It can be used before it has arrived.
  expect(document.activeElement).toBe(button("Inbox"));
  expect(cover().inert).toBe(false);
  for (let count = 0; count < 8; count++) {
    pass();
  }
  const x = motion.now(drawn(), "x");
  expect(x).toBeGreaterThan(-264);
  expect(x).toBeLessThan(0);

  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(motion.now(drawn(), "x")).toBe(x);
  // From here on it is only a picture that does not block the window.
  expect(cover().inert).toBe(true);
  expect(cover().querySelector(".drag, .no-drag")).toBeNull();
  pass();
  const back = motion.now(drawn(), "x");
  toggleDrawer();
  expect(motion.now(drawn(), "x")).toBe(back);
  expect(cover().inert).toBe(false);
  finish();
  expect(drawn().style.transform).toBe("");

  toggleDrawer();
  finish();
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a drawer that is toggled ten times ends as the last click says", () => {
  render(<Drawn />);
  for (const [clicks, isOpen] of [
    [10, false],
    [9, true],
  ] as const) {
    for (let count = 0; count < clicks; count++) {
      toggleDrawer();
      pass();
      pass();
    }
    finish();
    expect(screen.queryByRole("dialog") !== null).toBe(isOpen);
  }
  expect([cover().inert, drawn().style.transform]).toEqual([false, ""]);
});

test("a notice comes from below, can be read at once, and does not move again when it changes", () => {
  const show = (texts: string[]) => (
    <Notices onLeave={() => {}}>
      {texts.map((text, index) => (
        <Notice key={index}>
          <p role="alert">{text}</p>
        </Notice>
      ))}
    </Notices>
  );
  const card = (text: string) => screen.getByText(text).parentElement as HTMLElement;
  const { rerender } = render(show(["One"]), { wrapper: StrictMode });
  expect([motion.now(card("One"), "y"), motion.now(card("One"), "o")]).toEqual([24, 0]);
  pass();
  pass();
  const y = motion.now(card("One"), "y");
  expect(y).toBeLessThan(24);
  rerender(show(["Other", "Two"]));
  expect(motion.now(card("Other"), "y")).toBe(y);
  expect(motion.now(card("Two"), "y")).toBe(24);
  finish();
  for (const text of ["Other", "Two"]) {
    expect([card(text).style.transform, card(text).style.opacity]).toEqual(["", ""]);
  }
  rerender(show(["Again", "Two"]));
  expect(frames.size).toBe(0);
});

test("the locked window shakes its head at a wrong password, every time, and at nothing else", async () => {
  let code = "store_failed";
  mockIPC(
    (command) => {
      if (command === "action_unlock") {
        throw { code };
      }
      return command === "query_protection"
        ? { locked: true, hasPassword: true, waitSeconds: 0 }
        : null;
    },
    { shouldMockEvents: true },
  );
  render(
    <QueryClientProvider client={new QueryClient()}>
      <Gate>mail</Gate>
    </QueryClientProvider>,
  );
  const field = await screen.findByLabelText<HTMLInputElement>("Master password");
  const card = field.closest(".on-card") as HTMLElement;
  // It comes in from below, and can be used at once.
  expect(motion.now(card, "y")).toBe(24);
  expect(document.activeElement).toBe(field);
  const enter = async (password: string) => {
    fireEvent.change(field, { target: { value: password } });
    await act(async () => fireEvent.submit(field.form as HTMLFormElement));
  };
  const moves = () => {
    const seen: number[] = [];
    for (let count = 0; frames.size > 0; count++) {
      expect(count).toBeLessThan(200);
      pass();
      seen.push(motion.now(card, "x"));
    }
    return seen;
  };
  await enter("something");
  expect(moves().every((x) => x === 0)).toBe(true);
  await enter("");
  expect(moves()).toEqual([]);
  code = "wrong_password";
  for (let round = 0; round < 2; round++) {
    await enter("something");
    const seen = moves();
    expect(Math.max(...seen)).toBeGreaterThan(10);
    expect(Math.min(...seen)).toBeLessThan(-2);
    expect(card.style.transform).toBe("");
    expect(document.activeElement).toBe(field);
  }
  // Again before it has come to rest.
  await enter("something");
  pass();
  await enter("something");
  finish();
  expect(card.style.transform).toBe("");
});

test("the button in the corner grows into its card, and a click turns that around", async () => {
  mockIPC(() => ({ state: "signed_in", email: "me@example.com" }), { shouldMockEvents: true });
  const high = vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockReturnValue(150);
  const nothing = () => {};
  render(
    <QueryClientProvider client={new QueryClient()}>
      <UserCorner isIcon onShowSettings={nothing} onShowShortcuts={nothing} onAskUser={nothing} />
    </QueryClientProvider>,
  );
  const button = await screen.findByRole("button", { name: "me@example.com" });
  const card = () => screen.queryByRole("dialog");
  const size = () => {
    const shown = card() as HTMLElement;
    return [motion.now(shown, "h"), motion.now(shown, "w")];
  };
  expect(frames.size).toBe(0);
  fireEvent.click(button);
  // From exactly where the button is, and it can be used at once.
  expect(size()).toEqual([40, 40]);
  expect(motion.now(card() as HTMLElement, "o")).toBe(0);
  expect(document.activeElement?.textContent).toBe("Account details");
  for (let count = 0; count < 6; count++) {
    pass();
  }
  const [height = 0, width = 0] = size();
  expect(height).toBeGreaterThan(60);
  expect(width).toBeGreaterThan(60);

  // It goes on from there, without a jump, also if it turns around again.
  fireEvent.click(button);
  expect(card()?.hasAttribute("inert")).toBe(true);
  expect(size()).toEqual([height, width]);
  pass();
  const between = size();
  fireEvent.click(button);
  expect(size()).toEqual(between);
  finish();
  expect(size()).toEqual([190, 204]);
  const settled = (card() as HTMLElement).querySelectorAll<HTMLElement>("[data-row]");
  for (const row of [...settled].filter((one) => !one.closest("[inert]"))) {
    expect([row.style.transform, row.style.opacity]).toEqual(["", ""]);
  }

  // The other page comes from the side.
  const page = (name: string) => card()?.querySelector(`[data-page=${name}]`) as HTMLElement;
  expect(motion.now(page("account"), "x")).toBe(28);
  fireEvent.click(screen.getByRole("button", { name: "Account details" }));
  finish();
  expect([motion.now(page("account"), "x"), motion.now(page("account"), "o")]).toEqual([0, 1]);
  expect([motion.now(page("main"), "x"), motion.now(page("main"), "o")]).toEqual([-28, 0]);

  for (let count = 0; count < 11; count++) {
    fireEvent.click(button);
    pass();
  }
  finish();
  expect(card()).toBeNull();
  high.mockRestore();
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
});
