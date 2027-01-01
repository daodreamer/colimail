import { afterEach, beforeEach, expect, test } from "vitest";

import { fieldValue, momentsOf, offsetTime, presets, sendTime } from "./send-time";

const zone = process.env.TZ;
beforeEach(() => {
  process.env.TZ = "Europe/Berlin";
});
afterEach(() => {
  if (zone === undefined) {
    delete process.env.TZ;
  } else {
    process.env.TZ = zone;
  }
});

const utc = (text: string) => Date.parse(text) / 1000;
const shown = (now: string) =>
  presets(new Date(now)).map(({ name, at }) => `${name} ${fieldValue(at)}`);

test("the usual times are those to come, and none is there twice", () => {
  // A Wednesday.
  expect(shown("2027-01-06T12:00")).toEqual([
    "evening 2027-01-06T18:00",
    "tomorrow 2027-01-07T08:00",
    "monday 2027-01-11T08:00",
  ]);
  expect(shown("2027-01-06T17:59:59")[0]).toBe("evening 2027-01-06T18:00");
  for (const late of ["2027-01-06T18:00", "2027-01-06T23:30"]) {
    expect(shown(late)).toEqual(["tomorrow 2027-01-07T08:00", "monday 2027-01-11T08:00"]);
  }
  // On Sundays, tomorrow is Monday.
  expect(shown("2027-01-10T12:00")).toEqual(["evening 2027-01-10T18:00", "tomorrow 2027-01-11T08:00"]);
  // Monday night: nobody knows which morning would be meant.
  expect(shown("2027-01-11T00:30")).toEqual(["evening 2027-01-11T18:00", "tomorrow 2027-01-12T08:00"]);
  expect(shown("2027-01-11T09:00").at(-1)).toBe("monday 2027-01-18T08:00");
  expect(shown("2027-12-31T20:00")).toEqual(["tomorrow 2028-01-01T08:00", "monday 2028-01-03T08:00"]);
});

test("the usual times are what the clock says after it was changed", () => {
  // It is changed in the night to Sunday.
  const [, tomorrow, monday] = presets(new Date("2027-03-27T12:00"));
  expect([tomorrow?.at, monday?.at]).toEqual([utc("2027-03-28T06:00Z"), utc("2027-03-29T06:00Z")]);
  const autumn = presets(new Date("2027-10-30T12:00"));
  expect(autumn[1]?.at).toBe(utc("2027-10-31T07:00Z"));
});

test("a time that the clock skips does not exist, and one that it repeats exists twice", () => {
  expect(momentsOf("2027-01-04T08:00")).toEqual([utc("2027-01-04T07:00Z")]);
  expect(momentsOf("2027-03-28T01:59")).toEqual([utc("2027-03-28T00:59Z")]);
  expect(momentsOf("2027-03-28T02:30")).toEqual([]);
  expect(momentsOf("2027-03-28T03:00")).toEqual([utc("2027-03-28T01:00Z")]);
  expect(momentsOf("2027-10-31T01:59")).toHaveLength(1);
  expect(momentsOf("2027-10-31T02:30")).toEqual([utc("2027-10-31T00:30Z"), utc("2027-10-31T01:30Z")]);
  expect(momentsOf("2027-10-31T03:00")).toEqual([utc("2027-10-31T02:00Z")]);
  expect(momentsOf("")).toEqual([]);
  // The clock is changed by half an hour there.
  process.env.TZ = "Australia/Lord_Howe";
  expect(momentsOf("2027-04-04T01:45")).toHaveLength(2);
  expect(momentsOf("2027-10-03T02:15")).toEqual([]);
});

const plain = (text: string) => text.replace(/\s/g, " ");

test("the day is always shown, the year if it is another one, and the clock is that of the system", () => {
  const now = new Date("2027-01-01T12:00");
  const at = utc("2027-01-04T17:05Z");
  expect(plain(sendTime(at, "en", false, now))).toBe("Mon, Jan 4, 6:05 PM");
  expect(plain(sendTime(at, "en", true, now))).toBe("Mon, Jan 4, 18:05");
  expect(sendTime(at, "zh", true, now)).toMatch(/1月4日.*周一.*18:05/);
  expect(sendTime(utc("2027-01-04T07:00Z"), "zh", true, now)).toMatch(/08:00/);
  expect(sendTime(at, "zh", false, now)).toMatch(/下午6:05/);
  expect(sendTime(utc("2027-01-03T23:00Z"), "en", true, now)).toMatch(/00:00/);
  expect(sendTime(at, "en", true, new Date("2026-12-31T12:00"))).toMatch(/2027/);
});

test("the two equal times of a night can be told apart", () => {
  const now = new Date("2027-10-30T12:00");
  const [first, second] = momentsOf("2027-10-31T02:30") as [number, number];
  expect(sendTime(first, "en", true, now)).toContain("02:30 GMT+2");
  expect(sendTime(second, "en", true, now)).toContain("02:30 GMT+1");
  expect(offsetTime(second, "zh", true)).toContain("GMT+1");
});

test("another time zone shows the same moment as its own time", () => {
  const at = utc("2027-01-04T07:00Z");
  expect(fieldValue(at)).toBe("2027-01-04T08:00");
  process.env.TZ = "Asia/Shanghai";
  expect(fieldValue(at)).toBe("2027-01-04T15:00");
});
