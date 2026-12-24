// Keyboard shortcuts of the main window. The help dialog lists them from the same table.
import { listen } from "@tauri-apps/api/event";
import { useCallback, useEffect, useRef } from "react";

import type { MessageKey } from "./i18n";
import { platform } from "./platform";

export type ShortcutId =
  | "help"
  | "settings"
  | "nextPane"
  | "previousPane"
  | "nextMessage"
  | "previousMessage"
  | "nextInConversation"
  | "previousInConversation"
  | "toggleConversation"
  | "toggleRead"
  | "toggleStar"
  | "archive"
  | "move"
  | "junk"
  | "delete"
  | "undo"
  | "print"
  | "syncNow"
  | "search"
  | "compose"
  | "reply"
  | "replyAll"
  | "forward";

export type Shortcut = {
  id: ShortcutId;
  /** As shown in the help, one entry per alternative. */
  keys: () => readonly string[];
  label: MessageKey;
  matches: (event: KeyboardEvent) => boolean;
  /** Also while typing in a text field. */
  inFields?: boolean;
  /** Opens a window or turns something over, so holding the key must not do it again and again. */
  once?: boolean;
};

const plain = (key: string) => (event: KeyboardEvent) =>
  event.key === key && !event.ctrlKey && !event.metaKey && !event.altKey;

const isMac = () => platform() === "macos";

/** Whether the key for commands is held, which is another one on Macs. */
export const hasCommandKey = (event: Pick<KeyboardEvent, "metaKey" | "ctrlKey">) =>
  isMac() ? event.metaKey : event.ctrlKey;

/** As shown to the user. */
export const commandKey = (key: string) => (isMac() ? `⌘${key}` : `Ctrl+${key}`);
export const shiftCommandKey = (key: string) => (isMac() ? `⇧⌘${key}` : `Ctrl+Shift+${key}`);
export const searchKey = () => commandKey("F");
export const composeKey = () => commandKey("N");
export const settingsKey = () => commandKey(",");
export const sendKey = () => (isMac() ? "⌘↩" : "Ctrl+Enter");
export const attachKey = () => shiftCommandKey("A");
export const redoKey = () => (isMac() ? "⇧⌘Z" : "Ctrl+Y");
export const undoKey = () => "Z";
export const printKey = () => commandKey("P");
/** Rust sends it instead of the key for printing, also when the focus is in the frame of a message. */
export const PRINT_EVENT = "print";
/** The names that `aria-keyshortcuts` wants for a key as shown to the user. */
export const ariaKey = (shown: string) =>
  shown.replace("⇧", "Shift+").replace("⌘", "Meta+").replace("Ctrl", "Control");
export const deleteKey = () => (isMac() ? "⌫" : "Del");

export const SHORTCUTS: readonly Shortcut[] = [
  { id: "help", keys: () => ["?"], label: "shortcuts.help", matches: plain("?") },
  {
    id: "settings",
    keys: () => [settingsKey()],
    label: "shortcuts.settings",
    matches: (event) => event.key === "," && hasCommandKey(event) && !event.altKey,
    inFields: true,
  },
  {
    id: "nextPane",
    keys: () => ["F6"],
    label: "shortcuts.nextPane",
    matches: (event) => plain("F6")(event) && !event.shiftKey,
    inFields: true,
  },
  {
    id: "previousPane",
    keys: () => ["Shift+F6"],
    label: "shortcuts.previousPane",
    matches: (event) => plain("F6")(event) && event.shiftKey,
    inFields: true,
  },
  { id: "nextMessage", keys: () => ["J"], label: "shortcuts.nextMessage", matches: plain("j") },
  { id: "previousMessage", keys: () => ["K"], label: "shortcuts.previousMessage", matches: plain("k") },
  {
    id: "nextInConversation",
    keys: () => ["N"],
    label: "shortcuts.nextInConversation",
    matches: plain("n"),
  },
  {
    id: "previousInConversation",
    keys: () => ["P"],
    label: "shortcuts.previousInConversation",
    matches: plain("p"),
  },
  {
    id: "toggleConversation",
    keys: () => ["O"],
    label: "shortcuts.toggleConversation",
    matches: plain("o"),
    once: true,
  },
  { id: "toggleRead", keys: () => ["U"], label: "shortcuts.toggleRead", matches: plain("u") },
  { id: "toggleStar", keys: () => ["S"], label: "shortcuts.toggleStar", matches: plain("s") },
  { id: "archive", keys: () => ["E"], label: "shortcuts.archive", matches: plain("e") },
  { id: "move", keys: () => ["M"], label: "shortcuts.move", matches: plain("m") },
  {
    id: "junk",
    keys: () => ["!"],
    label: "shortcuts.junk",
    // A Chinese input method makes the full-width one of it.
    matches: (event) => plain("!")(event) || plain("！")(event),
    once: true,
  },
  {
    id: "delete",
    keys: () => [deleteKey()],
    label: "shortcuts.delete",
    // Keyboards of Macs only have the other one, under the same name.
    matches: (event) => plain(isMac() && event.key === "Backspace" ? "Backspace" : "Delete")(event),
  },
  {
    id: "undo",
    keys: () => [undoKey(), commandKey("Z")],
    label: "shortcuts.undo",
    // In a text field, both belong to the text.
    matches: (event) =>
      plain("z")(event) ||
      (event.key.toLowerCase() === "z" &&
        hasCommandKey(event) &&
        !event.altKey &&
        !event.shiftKey),
    once: true,
  },
  {
    id: "print",
    keys: () => [printKey()],
    label: "shortcuts.print",
    // On Windows, Rust takes the key before the browser does ({@link PRINT_EVENT}).
    matches: (event) =>
      event.key.toLowerCase() === "p" && hasCommandKey(event) && !event.altKey && !event.shiftKey,
    inFields: true,
    once: true,
  },
  {
    id: "search",
    keys: () => [searchKey()],
    label: "shortcuts.search",
    // Handling it also keeps the browser from opening its own search.
    matches: (event) =>
      event.key.toLowerCase() === "f" &&
      hasCommandKey(event) &&
      !event.altKey &&
      !event.shiftKey,
    inFields: true,
  },
  {
    id: "compose",
    keys: () => ["C", composeKey()],
    label: "shortcuts.compose",
    once: true,
    matches: (event) =>
      plain("c")(event) ||
      (event.key.toLowerCase() === "n" &&
        hasCommandKey(event) &&
        !event.altKey &&
        !event.shiftKey),
  },
  { id: "reply", keys: () => ["R"], label: "shortcuts.reply", matches: plain("r"), once: true },
  { id: "replyAll", keys: () => ["A"], label: "shortcuts.replyAll", matches: plain("a"), once: true },
  { id: "forward", keys: () => ["F"], label: "shortcuts.forward", matches: plain("f"), once: true },
  { id: "syncNow", keys: () => ["F9"], label: "shortcuts.syncNow", matches: plain("F9") },
];

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return (
    target.isContentEditable ||
    target instanceof HTMLTextAreaElement ||
    target instanceof HTMLSelectElement ||
    (target instanceof HTMLInputElement && !["checkbox", "radio", "button"].includes(target.type))
  );
}

/** The shortcut an event stands for, if any. */
export function shortcutFor(event: KeyboardEvent): ShortcutId | undefined {
  if (event.defaultPrevented || event.isComposing) {
    return undefined;
  }
  // A modal dialog handles its own keys, unless it is already on its way out.
  if (document.querySelector("dialog[open]:not([data-leaving])")) {
    return undefined;
  }
  const typing = isTyping(event.target);
  const found = SHORTCUTS.find(
    (shortcut) => (shortcut.inFields || !typing) && shortcut.matches(event),
  );
  return found?.once && event.repeat ? undefined : found?.id;
}

/** Runs `handlers` for the shortcuts pressed while the component is shown. */
export function useShortcuts(handlers: Partial<Record<ShortcutId, (event: KeyboardEvent) => void>>): void {
  // The latest handlers, without listening again on every render.
  const current = useRef(handlers);
  current.current = handlers;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const id = shortcutFor(event);
      const handler = id && current.current[id];
      if (handler) {
        event.preventDefault();
        handler(event);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}

/** Does what the key for printing does when Rust says that it was pressed. */
export function usePrintEvent(): void {
  useEffect(() => {
    const press = () =>
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "p", [isMac() ? "metaKey" : "ctrlKey"]: true }),
      );
    const unlisten = listen(PRINT_EVENT, press);
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, []);
}

/**
 * Moves the focus to the next or previous pane, in document order. A pane is an element with
 * `data-pane`; it receives the focus on the element marked `data-pane-focus` inside it, if any.
 */
export function movePaneFocus(step: 1 | -1): void {
  const panes = [...document.querySelectorAll<HTMLElement>("[data-pane]")];
  if (panes.length === 0) {
    return;
  }
  const current = panes.findIndex((pane) => pane.contains(document.activeElement));
  const index = current === -1 ? 0 : (current + step + panes.length) % panes.length;
  focusPane(panes[index] as HTMLElement);
}

/** Gives the focus to what is chosen in a pane, or to the pane itself. */
export function focusPane(pane: HTMLElement, options?: FocusOptions): void {
  (pane.querySelector<HTMLElement>("[data-pane-focus]") ?? pane).focus(options);
}

/**
 * Calls `restore` when what had the focus inside of `selector` is gone and nothing else has it. That
 * happens when something else is shown instead, also while a menu or a dialog has the focus, which
 * then cannot give it back. It is noticed whenever the component renders, or when the function that this
 * returns is called.
 */
export function useKeptFocus(selector: string, restore: () => void): () => void {
  const last = useRef<Element | null>(null);
  useEffect(() => {
    const onFocus = ({ target }: FocusEvent) => {
      if (target instanceof Element && !target.closest("dialog, [role=menu]")) {
        last.current = target.closest(selector) ? target : null;
      }
    };
    document.addEventListener("focusin", onFocus);
    return () => document.removeEventListener("focusin", onFocus);
  }, [selector]);
  const latest = useRef(restore);
  latest.current = restore;
  const check = useCallback(() => {
    if (
      last.current?.isConnected === false &&
      (document.activeElement ?? document.body) === document.body &&
      !document.querySelector("dialog[open]")
    ) {
      last.current = null;
      latest.current();
    }
  }, []);
  // Every time, because anything can have taken it away.
  useEffect(check);
  return check;
}
