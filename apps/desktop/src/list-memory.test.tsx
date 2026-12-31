// Lists are where they were left when they are shown again.
import { clearMocks } from "@tauri-apps/api/mocks";
import { cleanup, configure, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { ListMemory, type ListView, MOST_LISTS } from "./list-memory";
import { ROW_HEIGHT } from "./panes/ListRow";
import { reloadSettings } from "./settings";
import {
  chosen,
  comes,
  isEmpty,
  leftInTheMiddle,
  list,
  many,
  message,
  open,
  options,
  placeOf,
  press,
  read,
  readForLong,
  scroll,
  settle,
  show,
  text,
  watchRows,
  world,
} from "./test-world";

// A busy computer takes several times as long.
vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

test("a folder is where it was, with the message that was read, and nothing else is shown or read", async () => {
  const mail = await leftInTheMiddle();
  // The time that was read before does not count.
  await mail.change([11]);
  open("Other");
  await waitFor(() => expect(options()).toEqual([]));
  const watched = watchRows();
  open("Work");
  await text(1252);
  expect(placeOf(1249)).toBe(-20);
  expect(chosen()).toEqual([1252]);
  await settle(mail);
  const { rows, tops } = watched();
  expect(rows.filter((id) => id < 1240)).toEqual([]);
  expect(tops).toEqual([249 * ROW_HEIGHT + 20]);
  expect(new Set(mail.pages(11))).toEqual(new Set([200]));
  expect(mail.of("query_message").map(({ args }) => args.messageId)).toEqual([1252]);
  // The keys go on from there.
  press("j");
  await text(1253);
  expect(chosen()).toEqual([1253]);
});

test("mail that came or went meanwhile does not move what the user had seen", async () => {
  const mail = await leftInTheMiddle();
  // More than a page of them.
  mail.state.lists[11]?.unshift(...many(5000, 130));
  await mail.change([11]);
  open("Work");
  await text(1252);
  expect(placeOf(1249)).toBe(-20);
  expect(placeOf(1252)).toBe(3 * ROW_HEIGHT - 20);
  open("Inbox");
  await comes(1);
  // The row at the top is gone, and so are many before it. The next one takes its place.
  mail.state.lists[11] = many(1000, 1000).filter(({ id }) => id > 1100 && id !== 1249);
  await mail.change([11]);
  open("Work");
  await text(1252);
  expect(placeOf(1250)).toBe(ROW_HEIGHT - 20);
  expect(placeOf(1252)).toBe(3 * ROW_HEIGHT - 20);
});

test("mail that comes while the place is looked for does not move it either", async () => {
  const mail = await leftInTheMiddle();
  await mail.change([11]);
  mail.state.before = ({ command, args }) => {
    // The position of the row is known, and its page is being read.
    if (command === "query_messages" && args.limit !== 1) {
      mail.state.before = () => {};
      mail.state.lists[11]?.unshift(...many(5000, 250));
    }
  };
  open("Work");
  await text(1252);
  expect(placeOf(1249)).toBe(-20);
  expect(chosen()).toEqual([1252]);
});

test("if all that was seen is gone, the list is near where it was, and nothing opens", async () => {
  const mail = await leftInTheMiddle();
  mail.state.lists[11] = many(1000, 1000).filter(({ id }) => id < 1240 || id > 1270);
  await mail.change([11]);
  mail.calls.length = 0;
  open("Work");
  // That is at position 249.
  await comes(1280);
  await settle(mail);
  expect(placeOf(1280)).toBe(-20);
  expect(chosen()).toEqual([]);
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message")).toEqual([]);

  // Hardly anything is left. That is its end, not the space behind it.
  scroll(700 * ROW_HEIGHT);
  await comes(1731);
  open("Inbox");
  await comes(1);
  mail.state.lists[11] = many(7000, 20);
  await mail.change([11]);
  open("Work");
  await comes(7019);
  expect(isEmpty()).toBe(true);
  open("Inbox");
  await comes(1);
  mail.state.lists[11] = [];
  await mail.change([11]);
  open("Work");
  expect(await screen.findByText("No messages")).toBeTruthy();
});

test("a list that was at the very top stays there for new mail, and only the message that was read opens", async () => {
  const mail = world({ 10: many(1, 3), 11: many(1000, 300) });
  show();
  await comes(1);
  open("Work");
  await read(1002);
  open("Inbox");
  await comes(1);
  mail.state.lists[11]?.unshift(message(5000, { seen: false }));
  await mail.change([11]);
  mail.calls.length = 0;
  open("Work");
  await text(1002);
  expect(list().scrollTop).toBe(0);
  expect(placeOf(5000)).toBe(0);
  expect(chosen()).toEqual([1002]);
  expect(mail.of("query_message").map(({ args }) => args.messageId)).toEqual([1002]);
});

test("the message that was read is chosen even if it is far from what was seen", async () => {
  const mail = world({ 10: many(1, 3), 11: many(1000, 1000) });
  show();
  await comes(1);
  open("Work");
  await read(1002);
  scroll(600 * ROW_HEIGHT);
  await comes(1600);
  open("Inbox");
  await comes(1);
  await mail.change([11]);
  mail.calls.length = 0;
  open("Work");
  await text(1002);
  expect(placeOf(1600)).toBe(0);
  expect(new Set(mail.pages(11))).toEqual(new Set([500, 600]));
  // The key goes back to it, as if the list had stayed open.
  press("j");
  await text(1003);
  expect(placeOf(1003)).toBe(0);
});

test("a message that is not here any more does not open another one", async () => {
  const mail = await leftInTheMiddle();
  mail.state.lists[11] = many(1000, 1000)
    .map((row) => ({ ...row, seen: false }))
    .filter(({ id }) => id !== 1252);
  await mail.change([11]);
  mail.calls.length = 0;
  open("Work");
  await comes(1253);
  await settle(mail);
  expect(placeOf(1249)).toBe(-20);
  expect(chosen()).toEqual([]);
  await readForLong();
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message")).toEqual([]);
  expect(mail.marks()).toEqual([]);
});

test("what became unread meanwhile stays so, and what was still unread becomes read", async () => {
  const mail = world({ 10: many(1, 3), 11: many(1000, 3), 12: many(2000, 3) });
  show();
  await comes(1);
  open("Work");
  await read(1001);
  open("Other");
  await comes(2000);
  // Somebody has marked it as unread with another program.
  mail.state.lists[11] = many(1000, 3).map((row) => ({ ...row, seen: row.id !== 1001 }));
  mail.state.lists[12] = many(2000, 3).map((row) => ({ ...row, seen: false }));
  await mail.change([11, 12]);
  // This one is left before it counts as read.
  await read(2001);
  open("Work");
  await text(1001);
  await readForLong();
  expect(mail.marks().filter(({ targets }) => (targets as { ids: number[] }).ids[0] === 1001)).toEqual([]);
  mail.calls.length = 0;
  open("Other");
  await text(2001);
  await waitFor(() =>
    expect(mail.marks()).toEqual([
      { targets: { kind: "messages", ids: [2001], mailbox: null }, mark: "seen", value: true },
    ]),
  );
});

test("what the user has marked as unread stays so, until it is opened again", async () => {
  const mail = world({ 10: many(1, 3) });
  const become = (seen: boolean) => {
    mail.state.lists[11] = [message(1000), message(1001, { seen }), message(1002)];
    return mail.change([11], [1001]);
  };
  await become(false);
  show();
  await comes(1);
  open("Work");
  await read(1001);
  press("u");
  await become(true);
  await screen.findByRole("button", { name: "Mark as unread" });
  press("u");
  await become(false);
  await screen.findByRole("button", { name: "Mark as read" });
  open("Inbox");
  await comes(1);
  mail.calls.length = 0;
  open("Work");
  await text(1001);
  await readForLong();
  expect(mail.marks()).toEqual([]);
  press("j");
  await text(1002);
  press("k");
  await text(1001);
  await waitFor(() => expect(mail.marks()).toHaveLength(1));
});

test("a conversation opens with the message that was read, not with one that is new", async () => {
  const older = message(501, { threadId: 77, threadSize: 2, subject: "Trip" });
  const newer = message(502, { threadId: 77, threadSize: 2, subject: "Trip" });
  const rows = many(1000, 400);
  const mail = world(
    { 10: many(1, 3), 11: [...rows.slice(0, 200), newer, ...rows.slice(200)] },
    { 77: [newer, older] },
  );
  show();
  await comes(1);
  open("Work");
  await comes(1000);
  scroll(200 * ROW_HEIGHT);
  fireEvent.click(await within(list()).findByText("Trip"));
  await text(502);
  press("n");
  await text(501);
  open("Inbox");
  await comes(1);
  // The conversation goes to the top with it. The user was not there.
  const newest = message(503, { threadId: 77, threadSize: 3, subject: "Trip", seen: false });
  mail.state.lists[11] = [newest, ...rows];
  mail.state.conversations[77] = [newest, newer, older];
  await mail.change([11], [503]);
  mail.calls.length = 0;
  open("Work");
  await text(501);
  expect(placeOf(1200)).toBe(ROW_HEIGHT);
  await readForLong();
  expect(mail.marks()).toEqual([]);
  expect(mail.of("query_message").map(({ args }) => args.messageId)).toEqual([501]);

  // Without that message, any other would be one that was not read.
  open("Inbox");
  await comes(1);
  mail.state.conversations[77] = [newest, newer];
  mail.state.lists[13] = [older];
  await mail.change([11]);
  mail.calls.length = 0;
  open("Work");
  await comes(1200);
  await settle(mail);
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message")).toEqual([]);
});

test("only so many lists are remembered, and nothing of a list that was not used", () => {
  const memory = new ListMemory();
  const view: ListView = { rowsTop: 100, viewport: 600, rows: [{ id: 1, offset: -24 }], active: 5 };
  for (let index = 0; index <= MOST_LISTS; index++) {
    memory.keep(`${index}`, view);
  }
  expect(memory.get("0")).toBeUndefined();
  // Nobody has read it.
  expect(memory.get("1")).toEqual({ ...view, active: null });
  memory.keep("1", view);
  memory.keep("another", view);
  expect(memory.get("1")).toBeTruthy();
  expect(memory.get("2")).toBeUndefined();
  memory.keep("1", { ...view, rowsTop: 0 });
  expect(memory.get("1")).toBeUndefined();

  memory.reading.current = { key: 5, id: 8, seen: false, decided: { current: null } };
  memory.keep("1", view);
  expect(memory.get("1")?.active).toEqual({ key: 5, read: { id: 8, mayMark: true } });
  memory.keep("1", { ...view, active: 6 });
  expect(memory.get("1")?.active).toBeNull();
  memory.keep("1", view);
  memory.forget("1", [4]);
  expect(memory.get("1")?.active).toBeTruthy();
  memory.forget("1", [5]);
  expect(memory.get("1")).toEqual({ ...view, active: null });
});
