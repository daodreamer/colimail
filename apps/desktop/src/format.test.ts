import { expect, test } from "vitest";

import { personFull, personName, shortDate } from "./format";

const now = new Date(2026, 11, 20, 15, 0);
const seconds = (date: Date) => date.getTime() / 1000;

test("short dates show the time today, the day this year and the year otherwise", () => {
  const today = shortDate(seconds(new Date(2026, 11, 20, 9, 5)), "en", now);
  expect(today).toMatch(/^9:05\sAM$/);
  expect(shortDate(seconds(new Date(2026, 11, 20, 14, 18)), "en", now)).toMatch(/^2:18\sPM$/);
  expect(shortDate(seconds(new Date(2026, 11, 20, 9, 5)), "zh", now)).toBe("09:05");
  const thisYear = shortDate(seconds(new Date(2026, 2, 3)), "en", now);
  expect(thisYear).toMatch(/Mar/);
  expect(thisYear).not.toMatch(/2026/);
  expect(shortDate(seconds(new Date(2025, 2, 3)), "en", now)).toMatch(/2025/);
  expect(shortDate(seconds(new Date(2026, 2, 3)), "zh", now)).toMatch(/3月/);
});

test("people show their name, or their address without one", () => {
  expect(personName({ name: " Ann ", email: "a@example.com" })).toBe("Ann");
  expect(personName({ name: " ", email: "a@example.com" })).toBe("a@example.com");
  expect(personFull({ name: "Ann", email: "a@example.com" })).toBe("Ann <a@example.com>");
  expect(personFull({ name: null, email: "a@example.com" })).toBe("a@example.com");
});
