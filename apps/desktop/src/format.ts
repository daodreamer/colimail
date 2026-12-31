// Dates and people as the interface shows them.
import type { Person } from "./bindings/Person";

/**
 * A short date for lists: the time for today, the day for this year, the full date otherwise.
 * `receivedAt` is in Unix seconds; `now` is a parameter for tests.
 */
export function shortDate(receivedAt: number, locale: string, now: Date = new Date()): string {
  const date = new Date(receivedAt * 1000);
  const sameYear = date.getFullYear() === now.getFullYear();
  const sameDay = sameYear && date.getMonth() === now.getMonth() && date.getDate() === now.getDate();
  const options: Intl.DateTimeFormatOptions = sameDay
    ? { timeStyle: "short" }
    : sameYear
      ? { month: "short", day: "numeric" }
      : { year: "numeric", month: "short", day: "numeric" };
  return new Intl.DateTimeFormat(locale, options).format(date);
}

export function fullDate(receivedAt: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "full", timeStyle: "short" }).format(
    new Date(receivedAt * 1000),
  );
}

/** The day, for when the time does not matter. */
export function longDate(at: number, locale: string): string {
  return new Intl.DateTimeFormat(locale, { dateStyle: "long" }).format(new Date(at * 1000));
}

/** The name of a person, or the address if the name is missing. */
export function personName(person: Person): string {
  const name = person.name?.trim();
  return name ? name : person.email;
}

export function personFull(person: Person): string {
  const name = person.name?.trim();
  return name ? `${name} <${person.email}>` : person.email;
}

export function fileSize(bytes: number, locale: string): string {
  const units = ["byte", "kilobyte", "megabyte", "gigabyte"] as const;
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return new Intl.NumberFormat(locale, {
    style: "unit",
    unit: units[unit],
    unitDisplay: "short",
    maximumFractionDigits: unit === 0 ? 0 : 1,
  }).format(value);
}
