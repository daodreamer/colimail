// Keyboard shortcuts of the main window. The help dialog lists them from the same table.
import { useEffect, useRef } from "react";

import type { MessageKey } from "./i18n";

export type ShortcutId =
  | "help"
  | "settings"
  | "nextPane"
  | "previousPane"
  | "nextMessage"
  | "previousMessage"
  | "nextInConversation"
  | "previousInConversation"
  | "toggleRead"
  | "toggleStar"
  | "archive"
  | "move"
  | "delete"
  | "syncNow"
  | "search"
  | "compose"
  | "reply"
  | "replyAll"
  | "forward";

export type Shortcut = {
  id: ShortcutId;
  /** As shown in the help, one entry per alternative. */
  keys: readonly string[];
  label: MessageKey;
  matches: (event: KeyboardEvent) => boolean;
  /** Also while typing in a text field. */
  inFields?: boolean;
  /** Opens a window, so holding the key must not do it again and again. */
  once?: boolean;
};

const plain = (key: string) => (event: KeyboardEvent) =>
  event.key === key && !event.ctrlKey && !event.metaKey && !event.altKey;

export const isMac = typeof navigator !== "undefined" && /Mac/.test(navigator.userAgent);

/** As shown to the user. */
export const SEARCH_KEY = isMac ? "⌘F" : "Ctrl+F";
export const COMPOSE_KEY = isMac ? "⌘N" : "Ctrl+N";
export const SETTINGS_KEY = isMac ? "⌘," : "Ctrl+,";
export const DELETE_KEY = isMac ? "⌫" : "Del";

export const SHORTCUTS: readonly Shortcut[] = [
  { id: "help", keys: ["?"], label: "shortcuts.help", matches: plain("?") },
  {
    id: "settings",
    keys: [SETTINGS_KEY],
    label: "shortcuts.settings",
    matches: (event) =>
      event.key === "," && (isMac ? event.metaKey : event.ctrlKey) && !event.altKey,
    inFields: true,
  },
  {
    id: "nextPane",
    keys: ["F6"],
    label: "shortcuts.nextPane",
    matches: (event) => plain("F6")(event) && !event.shiftKey,
    inFields: true,
  },
  {
    id: "previousPane",
    keys: ["Shift+F6"],
    label: "shortcuts.previousPane",
    matches: (event) => plain("F6")(event) && event.shiftKey,
    inFields: true,
  },
  { id: "nextMessage", keys: ["J"], label: "shortcuts.nextMessage", matches: plain("j") },
  { id: "previousMessage", keys: ["K"], label: "shortcuts.previousMessage", matches: plain("k") },
  {
    id: "nextInConversation",
    keys: ["N"],
    label: "shortcuts.nextInConversation",
    matches: plain("n"),
  },
  {
    id: "previousInConversation",
    keys: ["P"],
    label: "shortcuts.previousInConversation",
    matches: plain("p"),
  },
  { id: "toggleRead", keys: ["U"], label: "shortcuts.toggleRead", matches: plain("u") },
  { id: "toggleStar", keys: ["S"], label: "shortcuts.toggleStar", matches: plain("s") },
  { id: "archive", keys: ["E"], label: "shortcuts.archive", matches: plain("e") },
  { id: "move", keys: ["M"], label: "shortcuts.move", matches: plain("m") },
  {
    id: "delete",
    keys: [DELETE_KEY],
    label: "shortcuts.delete",
    // Keyboards of Macs only have the other one, under the same name.
    matches: (event) => plain(isMac && event.key === "Backspace" ? "Backspace" : "Delete")(event),
  },
  {
    id: "search",
    keys: [SEARCH_KEY],
    label: "shortcuts.search",
    // Handling it also keeps the browser from opening its own search.
    matches: (event) =>
      event.key.toLowerCase() === "f" &&
      (isMac ? event.metaKey : event.ctrlKey) &&
      !event.altKey &&
      !event.shiftKey,
    inFields: true,
  },
  {
    id: "compose",
    keys: ["C", COMPOSE_KEY],
    label: "shortcuts.compose",
    once: true,
    matches: (event) =>
      plain("c")(event) ||
      (event.key.toLowerCase() === "n" &&
        (isMac ? event.metaKey : event.ctrlKey) &&
        !event.altKey &&
        !event.shiftKey),
  },
  { id: "reply", keys: ["R"], label: "shortcuts.reply", matches: plain("r"), once: true },
  { id: "replyAll", keys: ["A"], label: "shortcuts.replyAll", matches: plain("a"), once: true },
  { id: "forward", keys: ["F"], label: "shortcuts.forward", matches: plain("f"), once: true },
  { id: "syncNow", keys: ["F9"], label: "shortcuts.syncNow", matches: plain("F9") },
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
  // A modal dialog handles its own keys.
  if (document.querySelector("dialog[open]")) {
    return undefined;
  }
  const typing = isTyping(event.target);
  const found = SHORTCUTS.find(
    (shortcut) => (shortcut.inFields || !typing) && shortcut.matches(event),
  );
  return found?.once && event.repeat ? undefined : found?.id;
}

/** Runs `handlers` for the shortcuts pressed while the component is shown. */
export function useShortcuts(handlers: Partial<Record<ShortcutId, () => void>>): void {
  // The latest handlers, without listening again on every render.
  const current = useRef(handlers);
  current.current = handlers;
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      const id = shortcutFor(event);
      const handler = id && current.current[id];
      if (handler) {
        event.preventDefault();
        handler();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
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
  const pane = panes[index] as HTMLElement;
  const target = pane.querySelector<HTMLElement>("[data-pane-focus]") ?? pane;
  target.focus();
}
