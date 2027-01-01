// Times for sending messages later. They are kept as moments, in Unix seconds, and only shown and
// chosen as what the clock of this computer says.
import { useQuery } from "@tanstack/react-query";

import { queryClock } from "./api";
import { useI18n } from "./i18n";
import { keys } from "./queries";

const MORNING = 8;
const EVENING = 18;
const MONDAY = 1;
/** Clocks are never changed twice within this time. */
const HOURS_12 = 12 * 60 * 60 * 1000;

export type Preset = { name: "evening" | "tomorrow" | "monday"; at: number };

/** The usual choices that are still to come. */
export function presets(now: Date): Preset[] {
  const on = (days: number, hour: number) =>
    new Date(now.getFullYear(), now.getMonth(), now.getDate() + days, hour).getTime() / 1000;
  const untilMonday = (MONDAY - now.getDay() + 7) % 7;
  const all: Preset[] = [
    { name: "evening", at: on(0, EVENING) },
    { name: "tomorrow", at: on(1, MORNING) },
  ];
  // On Sundays, that is tomorrow. On Mondays, nobody could tell which one is meant before the
  // morning is over.
  if (untilMonday > 1) {
    all.push({ name: "monday", at: on(untilMonday, MORNING) });
  } else if (untilMonday === 0 && now.getHours() >= MORNING) {
    all.push({ name: "monday", at: on(7, MORNING) });
  }
  return all.filter(({ at }) => at > now.getTime() / 1000);
}

/** What a field for date and time shows, such as `2027-01-04T08:00`. */
export function fieldValue(at: number): string {
  const date = new Date(at * 1000);
  const two = (part: number) => String(part).padStart(2, "0");
  const day = [
    String(date.getFullYear()).padStart(4, "0"),
    two(date.getMonth() + 1),
    two(date.getDate()),
  ];
  return `${day.join("-")}T${two(date.getHours())}:${two(date.getMinutes())}`;
}

/**
 * When the clock says what the field has: once, or twice if it is turned back then, or never if it
 * skips that time.
 */
export function momentsOf(value: string): number[] {
  const first = new Date(value).getTime();
  if (Number.isNaN(first)) {
    return [];
  }
  const offset = (time: number) => new Date(time).getTimezoneOffset();
  const change = (offset(first + HOURS_12) - offset(first - HOURS_12)) * 60_000;
  const candidates = change === 0 ? [first] : [first - Math.abs(change), first, first + Math.abs(change)];
  return candidates.map((time) => time / 1000).filter((at) => fieldValue(at) === value);
}

const clockOptions = (has24Hours: boolean): Intl.DateTimeFormatOptions => ({
  hour: has24Hours ? "2-digit" : "numeric",
  minute: "2-digit",
  hourCycle: has24Hours ? "h23" : "h12",
});

/** The time of the day with its distance to UTC, to tell two equal ones apart. */
export function offsetTime(at: number, locale: string, has24Hours: boolean): string {
  return new Intl.DateTimeFormat(locale, {
    ...clockOptions(has24Hours),
    timeZoneName: "shortOffset",
  }).format(new Date(at * 1000));
}

/** `now` is a parameter for tests. */
export function sendTime(
  at: number,
  locale: string,
  has24Hours: boolean,
  now: Date = new Date(),
): string {
  const date = new Date(at * 1000);
  return new Intl.DateTimeFormat(locale, {
    ...(date.getFullYear() !== now.getFullYear() && { year: "numeric" }),
    month: "short",
    day: "numeric",
    weekday: "short",
    ...clockOptions(has24Hours),
    ...(momentsOf(fieldValue(at)).length > 1 && { timeZoneName: "shortOffset" }),
  }).format(date);
}

/** Whether times have 24 hours on this computer, whatever the language of the interface is. */
export function useClock(): boolean {
  const { data } = useQuery({ queryKey: keys.clock, queryFn: queryClock });
  return data ?? !new Intl.DateTimeFormat(undefined, { hour: "numeric" }).resolvedOptions().hour12;
}

export function useSendTime(): (at: number) => string {
  const { locale } = useI18n();
  const has24Hours = useClock();
  return (at) => sendTime(at, locale, has24Hours);
}
