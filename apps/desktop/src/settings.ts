// Interface settings of this computer, kept in localStorage. Nothing here is secret or mail
// content.
import { useSyncExternalStore } from "react";

export type Theme = "system" | "light" | "dark";
export type Language = "system" | "en" | "zh";

export type Settings = {
  theme: Theme;
  language: Language;
  /** Widths of the folder pane and the message list, in CSS pixels. */
  sidebarWidth: number;
  listWidth: number;
  /** Whether messages that answer each other are one row. */
  conversations: boolean;
  /** The IDs of the accounts whose folders are not shown in the folder pane. */
  collapsedAccounts: readonly number[];
  /** The fonts that were chosen last for text in messages, the latest first. */
  recentFonts: readonly string[];
  /** Whether the user has been told that promotions are kept apart. */
  knowsPromotions: boolean;
};

const STORAGE_KEY = "colimail.settings";

export const defaults: Settings = {
  theme: "system",
  language: "system",
  sidebarWidth: 224,
  // In a window of 1200 pixels, a mail that is 600 wide fits next to it.
  listWidth: 332,
  conversations: true,
  collapsedAccounts: [],
  recentFonts: [],
  knowsPromotions: false,
};

/** Once, all of these were stored whether they were changed or not. */
const FORMER_KEYS = Object.keys(defaults).filter((key) => key !== "knowsPromotions");
/** A stored value that equals this old default was not chosen by the user. */
const FORMER_LIST_WIDTH = 372;

const themes: readonly Theme[] = ["system", "light", "dark"];
const languages: readonly Language[] = ["system", "en", "zh"];

/** Keeps the known, valid values of something read from storage. */
export function parseSettings(text: string | null): Settings {
  let raw: unknown;
  try {
    raw = text === null ? null : JSON.parse(text);
  } catch {
    raw = null;
  }
  const value = (typeof raw === "object" && raw !== null ? raw : {}) as Record<string, unknown>;
  const hasAll = FORMER_KEYS.every((key) => key in value);
  if (hasAll && value.listWidth === FORMER_LIST_WIDTH) {
    // Nobody has chosen it.
    delete value.listWidth;
  }
  const pick = <T>(key: keyof Settings, valid: (item: unknown) => item is T, fallback: T): T =>
    valid(value[key]) ? value[key] : fallback;
  const isWidth = (item: unknown): item is number =>
    typeof item === "number" && Number.isFinite(item) && item > 0;
  return {
    theme: pick("theme", (item): item is Theme => themes.includes(item as Theme), defaults.theme),
    language: pick(
      "language",
      (item): item is Language => languages.includes(item as Language),
      defaults.language,
    ),
    sidebarWidth: pick("sidebarWidth", isWidth, defaults.sidebarWidth),
    listWidth: pick("listWidth", isWidth, defaults.listWidth),
    conversations: pick(
      "conversations",
      (item): item is boolean => typeof item === "boolean",
      defaults.conversations,
    ),
    collapsedAccounts: pick(
      "collapsedAccounts",
      (item): item is number[] => Array.isArray(item) && item.every(Number.isSafeInteger),
      defaults.collapsedAccounts,
    ),
    recentFonts: pick(
      "recentFonts",
      (item): item is string[] =>
        Array.isArray(item) && item.every((name) => typeof name === "string"),
      defaults.recentFonts,
    ),
    knowsPromotions: pick(
      "knowsPromotions",
      (item): item is boolean => typeof item === "boolean",
      defaults.knowsPromotions,
    ),
  };
}

function load(): Settings {
  try {
    return parseSettings(localStorage.getItem(STORAGE_KEY));
  } catch {
    return defaults;
  }
}

let current: Settings = load();
const listeners = new Set<() => void>();

// Every window has its own copy of this module, and learns of changes by this event.
if (typeof window !== "undefined") {
  window.addEventListener("storage", (event) => {
    if (event.key === STORAGE_KEY || event.key === null) {
      reloadSettings();
    }
  });
}

export function getSettings(): Settings {
  return current;
}

/** Only what differs from the defaults, so that a better default reaches everybody else. */
function toStore(settings: Settings): Partial<Settings> {
  const isChanged = ([key, value]: [string, unknown]) =>
    JSON.stringify(value) !== JSON.stringify(defaults[key as keyof Settings]);
  return Object.fromEntries(Object.entries(settings).filter(isChanged));
}

export function updateSettings(change: Partial<Settings>): void {
  current = { ...current, ...change };
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(toStore(current)));
  } catch {
    // The setting still applies until the application closes.
  }
  for (const listener of listeners) {
    listener();
  }
}

/** Reads the settings again from storage. */
export function reloadSettings(): void {
  current = load();
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function useSettings(): Settings {
  return useSyncExternalStore(subscribe, getSettings);
}
