// The keys that are pressed while the focus is in the frame of a message (DESIGN.md section 7, D-141).
// `frame-keys.js` finds them there, and Rust sends them here.
import { readFileSync } from "node:fs";

import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { act, cleanup, configure, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { MESSAGE_READY_EVENT } from "./components/message-frame";
import KEYS from "./message-keys.json";
import { reloadSettings } from "./settings";
import { MESSAGE_KEY_EVENT, PRINT_EVENT, shortcutFor, SHORTCUTS } from "./shortcuts";
import { chosen, comes, list, many, read, settle, show, text, world, type World } from "./test-world";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

beforeEach(() => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows");
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  vi.restoreAllMocks();
  localStorage.clear();
});

const BINDING = "tell";
const ORIGIN = "http://mail.localhost";

/** Runs the script as in a frame. Returns what it does with a key, and all that it has told. */
function frame(origin = ORIGIN) {
  const source = readFileSync("webview2/src/frame-keys.js", "utf8").trim().replace(/;$/, "");
  const listeners: ((event: unknown) => void)[] = [];
  const told: string[] = [];
  const world = { [BINDING]: (what: string) => told.push(what) };
  const run = new Function("globalThis", "location", "addEventListener", `return (${source})`)(
    world,
    { origin, pathname: "/message/1" },
    (_: string, listener: (event: unknown) => void) => listeners.push(listener),
  ) as (binding: string, origin: string, keys: unknown) => void;
  const start = () => run(BINDING, ORIGIN, KEYS);
  start();
  return {
    told,
    start,
    listeners,
    /** Whether the message gets the key. */
    press: (init: KeyboardEventInit & { isTrusted?: boolean }) => {
      const event = new KeyboardEvent("keydown", { cancelable: true, ...init });
      Object.defineProperty(event, "isTrusted", { value: init.isTrusted ?? true });
      for (const listener of listeners) {
        listener(event);
      }
      return !event.defaultPrevented;
    },
  };
}

test("a frame tells exactly the shortcuts, whatever else is held", () => {
  const { press: pressIn, told } = frame();
  const names = new Set([
    ...KEYS.flatMap(({ key }) => [key, key.toUpperCase()]),
    ..."abcdefghijklmnopqrstuvwxyz0123456789 .,;/#é",
    ...["Enter", "Tab", " ", "ArrowDown", "ArrowUp", "PageDown", "PageUp", "Home", "End", "Backspace"],
    ...["F1", "F3", "F5", "F7", "F10", "Control", "Shift", "ContextMenu", "Process", "Dead"],
  ]);
  const found = new Set<string>();
  for (const key of names) {
    for (const held of [{}, { ctrlKey: true }, { altKey: true }, { ctrlKey: true, altKey: true }]) {
      for (const shiftKey of [false, true]) {
        const init = { key, shiftKey, ...held };
        const id = shortcutFor(new KeyboardEvent("keydown", init));
        told.length = 0;
        const stays = pressIn(init);
        expect(stays, JSON.stringify(init)).toBe(told.length === 0);
        // Rust takes that one from the browser, which does not hand it on.
        if (id && id !== "print") {
          const [index, shift, repeat] = JSON.parse(told[0] ?? "[]");
          const { key: name, command = false } = (KEYS as { key: string; command?: boolean }[])[index]!;
          const again = new KeyboardEvent("keydown", { key: name, ctrlKey: command, shiftKey: shift });
          expect(shortcutFor(again), JSON.stringify(init)).toBe(id);
          expect(repeat).toBe(false);
          found.add(id);
        } else if (told.length > 0) {
          // Only what does nothing here either, and Escape.
          expect(key === "Escape" || (shiftKey && "ctrlKey" in held), JSON.stringify(init)).toBe(true);
        }
      }
    }
  }
  const all = SHORTCUTS.map(({ id }) => id).filter((id) => id !== "print");
  expect([...found].sort()).toEqual(all.sort());
});

test("a frame keeps the keys for reading, and tells nothing that nobody has pressed", () => {
  const { press: pressIn, told, start, listeners } = frame();
  // It says once that it is there.
  start();
  expect(listeners).toHaveLength(1);
  expect(told.splice(0)).toEqual(['"/message/1"']);
  for (const key of ["ArrowDown", "PageDown", " ", "Tab", "Enter", "Home", "End"]) {
    expect(pressIn({ key }), key).toBe(true);
  }
  for (const key of ["c", "a", "x"]) {
    expect(pressIn({ key, ctrlKey: true }), key).toBe(true);
  }
  expect(pressIn({ key: "Delete", isTrusted: false })).toBe(true);
  expect(pressIn({ key: "j", isComposing: true })).toBe(true);
  expect(told).toEqual([]);
  expect(pressIn({ key: "j", repeat: true })).toBe(false);
  expect(told).toEqual([JSON.stringify([KEYS.findIndex(({ key }) => key === "j"), false, true])]);
  // Anywhere else, there is nothing of it.
  const other = frame("http://tauri.localhost");
  expect([other.listeners, other.told]).toEqual([[], []]);
});

const tell = (key: string, more: KeyboardEventInit = {}) =>
  act(() => emit(MESSAGE_KEY_EVENT, { key, ctrlKey: false, shiftKey: false, repeat: false, ...more }));
const of = (mail: World, command: string) => mail.of(command).length;

test("the keys of a message do the same as those of the page, once", async () => {
  const mail = world({ 10: many(1, 5) });
  show();
  await read(1);
  await tell("j");
  await text(2);
  await settle(mail);
  expect(chosen()).toEqual([2]);
  await tell("s");
  await settle(mail);
  expect(mail.marks().filter(({ mark }) => mark === "flagged")).toHaveLength(1);
  await tell("r", { repeat: true });
  await settle(mail);
  expect(of(mail, "action_answer")).toBe(0);
  await tell("r");
  await settle(mail);
  expect(of(mail, "action_answer")).toBe(1);
  await act(() => emit(PRINT_EVENT));
  await settle(mail);
  expect(of(mail, "action_print")).toBe(1);
  await tell("f", { ctrlKey: true });
  expect(document.activeElement).toBe(screen.getByRole("searchbox"));
  // What is typed too early must not do anything to the message.
  await tell("e");
  await tell("Delete");
  await settle(mail);
  expect(of(mail, "action_archive") + of(mail, "action_delete")).toBe(0);
});

test("a dialog keeps the keys of a message away", async () => {
  const mail = world({ 10: many(1, 5) });
  show();
  await read(1);
  await tell("m");
  await screen.findByRole("dialog");
  for (const key of ["j", "e", "Delete", "r"]) {
    await tell(key);
  }
  await settle(mail);
  expect(chosen()).toEqual([1]);
  expect(of(mail, "action_archive") + of(mail, "action_delete") + of(mail, "action_answer")).toBe(0);
});

test("the keys of a message that another program has removed are for nothing", async () => {
  const mail = world({ 10: many(1, 5) });
  show();
  await read(3);
  mail.state.lists[10] = many(1, 5).filter(({ id }) => id !== 3);
  await mail.change([10], [3]);
  await settle(mail);
  await screen.findByText("No longer in this list");
  const before = mail.marks().length;
  for (const key of ["Delete", "e", "!", "u", "s", "m"]) {
    await tell(key);
  }
  await settle(mail);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(of(mail, "action_archive") + of(mail, "action_delete") + of(mail, "action_junk")).toBe(0);
  expect(mail.marks()).toHaveLength(before);
  // They go on from where it was.
  await tell("j");
  await text(4);
  expect(chosen()).toEqual([4]);
});

/** The frame of a message, once it is shown. */
const frameOf = (id: number) =>
  waitFor(() => {
    const found = document.querySelector("iframe");
    expect(found?.src).toContain(`/message/${id}`);
    return found as HTMLIFrameElement;
  });
const isReady = (id: number) => act(() => emit(MESSAGE_READY_EVENT, `/message/${id}`));

test("the focus goes on to the next message, once that tells its keys", async () => {
  const mail = world({ 10: many(1, 5) });
  mail.state.hasHtml = true;
  show();
  fireEvent.click(await comes(1));
  const first = await frameOf(1);
  await isReady(1);
  // Nobody has clicked into it.
  expect(document.activeElement).not.toBe(first);
  // All that a click in it does here.
  Object.defineProperty(document, "activeElement", { configurable: true, get: () => first });
  fireEvent.blur(window);
  Reflect.deleteProperty(document, "activeElement");
  await tell("j");
  const second = await frameOf(2);
  await settle(mail);
  // A key would be lost in there now.
  expect(document.activeElement).toBe(screen.getByRole("article"));
  await isReady(1);
  expect(document.activeElement).toBe(screen.getByRole("article"));
  await isReady(2);
  expect(document.activeElement).toBe(second);
  // Who has gone somewhere else stays there.
  await tell("j");
  await frameOf(3);
  list().focus();
  await isReady(3);
  expect(document.activeElement).toBe(list());
});

test("a dialog gives the focus back to the message", async () => {
  const mail = world({ 10: many(1, 5) });
  mail.state.hasHtml = true;
  show();
  fireEvent.click(await comes(1));
  const frame = await frameOf(1);
  frame.focus();
  expect(document.activeElement).toBe(frame);
  await tell("?");
  const dialog = await screen.findByRole("dialog");
  expect(dialog.contains(document.activeElement)).toBe(true);
  // As a browser does it.
  const close = HTMLDialogElement.prototype.close;
  vi.spyOn(HTMLDialogElement.prototype, "close").mockImplementation(function (this: HTMLDialogElement) {
    close.call(this);
    (document.activeElement as HTMLElement).blur();
  });
  fireEvent(dialog, new Event("cancel", { cancelable: true }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(document.activeElement).toBe(frame);
});
