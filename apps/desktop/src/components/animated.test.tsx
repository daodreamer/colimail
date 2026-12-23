// The components that move something, with animations. Everything else about them is tested without.
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { StrictMode, useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { motion } from "@/motion";
import { useShortcuts } from "@/shortcuts";

import { Dialog, useAsked } from "./dialog";
import { Drawer } from "./drawer";
import { Fold, MOST_MOVING_ROWS } from "./fold";
import { LINK_EVENT, LinkDialog } from "./link-dialog";
import { Menu, type MenuPlace } from "./menu";
import { Notice, Notices } from "./notices";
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
  const { unmount } = render(<LinkDialog />);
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

  // If the focus returns to a field, the key is for that. happy-dom does not return it itself.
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
  // From now on it is only a picture, that does not keep the window from being used or moved.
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
