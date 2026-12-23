import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { SAVE_AGAIN_MS, SAVE_AT_LEAST_MS, SAVE_DELAY_MS, Saver, type SaveStatus } from "./saver";

let saved: string[];
let statuses: string[];
let save: (content: string) => Promise<void>;
let saver: Saver<string>;

beforeEach(() => {
  vi.useFakeTimers();
  saved = [];
  statuses = [];
  save = async (content) => void saved.push(content);
  saver = new Saver(
    "",
    (content) => save(content),
    (status: SaveStatus) => statuses.push(status.kind),
  );
});
afterEach(() => vi.useRealTimers());

test("saves after a pause, and regularly without one", async () => {
  saver.changed(() => "a");
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS - 1);
  expect(saved).toEqual([]);
  await vi.advanceTimersByTimeAsync(1);
  expect(saved).toEqual(["a"]);
  expect(statuses.at(-1)).toBe("saved");

  const step = 100;
  for (let time = 0; time < 3 * SAVE_AT_LEAST_MS; time += step) {
    saver.changed(() => `b${time}`);
    await vi.advanceTimersByTimeAsync(step);
  }
  expect(saved.length).toBeGreaterThanOrEqual(3);
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
  expect(saved.at(-1)).toBe(`b${3 * SAVE_AT_LEAST_MS - step}`);
});

test("changes that come back to the start are not saved", async () => {
  saver.changed(() => "");
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
  expect(saved).toEqual([]);
  expect(statuses.at(-1)).toBe("unchanged");
});

test("a change during a save is saved after it", async () => {
  let finish = () => {};
  save = (content) => {
    saved.push(content);
    return new Promise((resolve) => (finish = resolve));
  };
  saver.changed(() => "a");
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
  saver.changed(() => "b");
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
  expect(saved).toEqual(["a"]);
  const flushed = saver.flush();
  finish();
  await vi.advanceTimersByTimeAsync(0);
  expect(saved).toEqual(["a", "b"]);
  expect(statuses).not.toContain("saved");
  saver.changed(() => "c");
  finish();
  await vi.advanceTimersByTimeAsync(0);
  expect(saved).toEqual(["a", "b", "c"]);
  finish();
  expect(await flushed).toBe(true);
  expect(statuses.at(-1)).toBe("saved");
});

test("a change during a slow save does not need another one to be saved", async () => {
  save = async (content) => {
    await new Promise((resolve) => setTimeout(resolve, 5 * SAVE_DELAY_MS));
    saved.push(content);
  };
  saver.changed(() => "a");
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
  saver.changed(() => "b");
  await vi.advanceTimersByTimeAsync(20 * SAVE_DELAY_MS);
  expect(saved).toEqual(["a", "b"]);
  expect(statuses.at(-1)).toBe("saved");
});

test("a failure is shown and tried again", async () => {
  const working = save;
  save = () => Promise.reject(new Error("full"));
  saver.changed(() => "a");
  await vi.advanceTimersByTimeAsync(SAVE_DELAY_MS);
  expect(statuses.at(-1)).toBe("failed");
  expect(await saver.flush()).toBe(false);
  save = working;
  await vi.advanceTimersByTimeAsync(SAVE_AGAIN_MS);
  expect(saved).toEqual(["a"]);
  expect(statuses.at(-1)).toBe("saved");
  expect(await saver.flush()).toBe(true);
});

test("nothing is saved after the end", async () => {
  saver.changed(() => "a");
  await saver.stop();
  saver.changed(() => "b");
  await vi.advanceTimersByTimeAsync(10_000);
  expect(saved).toEqual([]);
});
