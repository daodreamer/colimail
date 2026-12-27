// Lists are where they were left when they are shown again.
import { emit } from "@tauri-apps/api/event";
import { clearMocks } from "@tauri-apps/api/mocks";
import { act, cleanup, configure, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { Targets } from "./bindings/Targets";
import { ListMemory, MOST_LISTS, type ListView } from "./list-memory";
import { OPEN_EVENT } from "./mail-target";
import { ROW_HEIGHT } from "./panes/ListRow";
import { MAIL_EVENT } from "./queries";
import { reloadSettings, updateSettings } from "./settings";
import {
  account,
  chosen,
  comes,
  folder,
  isEmpty,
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
  searchFor,
  settle,
  show,
  text,
  world,
  type World,
} from "./test-world";

// A busy computer takes several times as long. Nothing here waits for longer than it has to.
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

/**
 * Every row that was in the page at any time from now on, even if nobody could see it, and every place at
 * which the list had any room for rows.
 */
function watchRows() {
  const seen = new Set<number>();
  const tops = new Set<number>();
  const look = () => {
    const height = (list().firstElementChild as HTMLElement).style.height;
    if (height !== "" && height !== "0px") {
      tops.add(list().scrollTop);
    }
    for (const { dataset } of options()) {
      seen.add(Number(dataset.message));
    }
  };
  const observer = new MutationObserver(look);
  observer.observe(document.body, { childList: true, subtree: true, attributes: true });
  return () => {
    look();
    observer.disconnect();
    return { rows: [...seen], tops: [...tops] };
  };
}

/** Folder 11 is scrolled to its row 249, of which 20 pixels are hidden, and message 1252 is read. */
async function leftInTheMiddle(count = 1000) {
  const mail = world({ 10: many(1, 3), 11: many(1000, count) });
  show();
  await comes(1);
  open("Work");
  await comes(1000);
  scroll(249 * ROW_HEIGHT + 20);
  await read(1252);
  expect(placeOf(1249)).toBe(-20);
  open("Inbox");
  await comes(1);
  expect(isEmpty()).toBe(true);
  mail.calls.length = 0;
  return mail;
}

test("a folder is where it was, with the message that was read, and nothing else is shown or read", async () => {
  const mail = await leftInTheMiddle();
  // What was read a moment ago does not count any more.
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
  // The row at the top is gone, and so are many before it. The next one is where it was.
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
    // Where the row is was asked already, and now its page is read.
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
  // Now that is at position 249.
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
  // The key goes back to it, as if the list had been open all the time.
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

test("conversations and single messages are different lists, also if their numbers are the same", async () => {
  // Message 1001 belongs to conversation 1002, and the other way round.
  const rows = [
    message(1000),
    message(1001, { threadId: 1002 }),
    message(1002, { threadId: 1001 }),
    message(1003),
  ];
  const mail = world({ 10: many(1, 3), 11: rows });
  show();
  await comes(1);
  open("Work");
  await read(1001);
  act(() => updateSettings({ conversations: false }));
  await comes(1000);
  await settle(mail);
  expect(isEmpty()).toBe(true);
  await read(1002);
  act(() => updateSettings({ conversations: true }));
  await text(1001);
  expect(options().map((row) => row.getAttribute("aria-selected"))).toEqual([
    "false",
    "true",
    "false",
    "false",
  ]);
  act(() => updateSettings({ conversations: false }));
  await text(1002);
});

test("the end of a search shows the folder as it was, and the same search is as it was", async () => {
  const mail = await leftInTheMiddle();
  mail.state.found = (query) => (query === "cat" ? many(1000, 400) : many(1000, 300));
  open("Work");
  await text(1252);
  searchFor("cat");
  await screen.findByText("Found: 400");
  await comes(1000);
  expect(list().scrollTop).toBe(0);
  expect(isEmpty()).toBe(true);
  scroll(150 * ROW_HEIGHT + 10);
  await read(1151);

  fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
  await text(1252);
  expect(placeOf(1249)).toBe(-20);

  open("Other");
  await waitFor(() => expect(options()).toEqual([]));
  const watched = watchRows();
  mail.calls.length = 0;
  searchFor("cat");
  await text(1151);
  expect(placeOf(1150)).toBe(-10);
  expect(chosen()).toEqual([1151]);
  const { rows, tops } = watched();
  expect(rows).not.toContain(1000);
  expect(tops).toEqual([150 * ROW_HEIGHT + 10]);
  // Only the page that is shown, and the message.
  expect(new Set(mail.of("query_rows").map(({ args }) => (args.ids as number[])[0]))).toEqual(
    new Set([1100, 1151, 1150]),
  );

  // Another word is another search.
  searchFor("cats");
  await screen.findByText("Found: 300");
  await comes(1000);
  expect(list().scrollTop).toBe(0);
  expect(isEmpty()).toBe(true);
});

test("coming and going quickly keeps the place, whatever is still being looked for", async () => {
  const mail = await leftInTheMiddle();
  for (const command of ["query_position", "query_messages", "query_conversation"]) {
    const release = mail.hold(command);
    for (let count = 0; count < 5; count++) {
      open("Work");
      // What is not here cannot be used. In particular, no row of another place is.
      press("j");
      press("e");
      press("Delete");
      expect(options()).toEqual([]);
      open("Other");
      open("Inbox");
    }
    open("Work");
    await release();
    await text(1252);
    expect(placeOf(1249)).toBe(-20);
    expect(chosen()).toEqual([1252]);
    open("Inbox");
    await comes(1);
  }
  await settle(mail);
  expect(mail.of("action_archive")).toEqual([]);
  expect(mail.of("action_delete")).toEqual([]);
  expect(new Set(mail.of("query_message").map(({ args }) => args.messageId))).toEqual(new Set([1252]));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("the user goes on from where the list begins, and is not taken back", async () => {
  const mail = await leftInTheMiddle();
  open("Work");
  await text(1252);
  scroll(400 * ROW_HEIGHT);
  await read(1402);
  await mail.change([11]);
  await settle(mail);
  expect(placeOf(1400)).toBe(0);
  expect(chosen()).toEqual([1402]);
  open("Inbox");
  await comes(1);
  open("Work");
  await text(1402);
  expect(placeOf(1400)).toBe(0);
});

test("a notification shows its message, or the top, instead of what was read before", async () => {
  const mail = world({ 10: many(1, 300), 11: many(1000, 3) });
  show();
  await comes(1);
  const leaveInbox = async () => {
    scroll(100 * ROW_HEIGHT);
    await read(102);
    open("Work");
    await comes(1000);
    mail.calls.length = 0;
  };
  await leaveInbox();
  const click = async (messageId: number) => {
    mail.state.target = { accountId: 1, messageId };
    await act(() => emit(OPEN_EVENT));
  };
  await click(2);
  await text(2);
  await settle(mail);
  expect(chosen()).toEqual([2]);
  expect(mail.of("query_message").map(({ args }) => args.messageId)).toEqual([2]);

  await leaveInbox();
  await click(999);
  await comes(1);
  await settle(mail);
  expect(list().scrollTop).toBe(0);
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message")).toEqual([]);
});

test("a message that is brought back while the place is looked for is the one that opens", async () => {
  const mail = await leftInTheMiddle();
  // Whichever of both is found first.
  for (const slow of ["query_messages", "query_message_ids"]) {
    mail.calls.length = 0;
    const release = mail.hold(slow);
    open("Work");
    mail.state.undone = [1700];
    press("z");
    await settle(mail);
    expect(mail.of("query_message")).toEqual([]);
    await release();
    await text(1700);
    await settle(mail);
    expect(chosen()).toEqual([1700]);
    expect(mail.of("query_message").map(({ args }) => args.messageId)).toEqual([1700]);
    await read(1701);
    open("Inbox");
    await comes(1);
  }
});

const archived = (mail: World) =>
  mail.of("action_archive").map(({ args }) => (args.targets as Targets & { ids: number[] }).ids);

test("a row that is being removed is not chosen again, and keys that waited are for nothing", async () => {
  const mail = await leftInTheMiddle();
  open("Work");
  await text(1252);
  const release = mail.hold("action_archive");
  press("e");
  press("e");
  open("Inbox");
  await comes(1);
  open("Work");
  await comes(1252);
  await settle(mail);
  expect(placeOf(1249)).toBe(-20);
  expect(chosen()).toEqual([]);
  expect(isEmpty()).toBe(true);
  // It is still there, but its turn has come already.
  fireEvent.click((await comes(1252)).closest("[role=option]")?.querySelector("[data-delete]") as Element);
  mail.state.lists[11] = many(1000, 1000).filter(({ id }) => id !== 1252);
  await release();
  await mail.change([11]);
  await waitFor(() => expect(within(list()).queryByText("Mail 1252")).toBeNull());
  await settle(mail);
  expect(archived(mail)).toEqual([[1252]]);
  expect(mail.of("action_delete")).toEqual([]);
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message").map(({ args }) => args.messageId)).toEqual([1252]);
});

test("keys that waited when the list was left are not for what the user opens afterwards", async () => {
  const mail = await leftInTheMiddle();
  open("Work");
  await text(1252);
  const release = mail.hold("action_archive");
  press("e");
  press("e");
  open("Inbox");
  await comes(1);
  open("Work");
  await read(1254);
  await release();
  await settle(mail);
  expect(archived(mail)).toEqual([[1252]]);
  expect(chosen()).toEqual([1254]);
});

test("a row that was removed while another list is shown is not chosen again", async () => {
  // A search still finds it.
  const mail = world({ 10: many(1, 3), 11: many(1000, 3) });
  mail.state.found = () => many(1000, 3);
  show();
  await comes(1);
  searchFor("cat");
  await read(1001);
  const release = mail.hold("action_delete");
  press("Delete");
  open("Inbox");
  await comes(1);
  await release();
  mail.calls.length = 0;
  searchFor("cat");
  await comes(1001);
  await settle(mail);
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message")).toEqual([]);
});

test("several chosen rows are not chosen again, and none of them opens", async () => {
  const mail = world({ 10: many(1, 3), 11: many(1000, 300) });
  show();
  await comes(1);
  open("Work");
  await comes(1000);
  scroll(100 * ROW_HEIGHT);
  await read(1101);
  fireEvent.click(await comes(1103), { ctrlKey: true });
  expect(chosen()).toEqual([1101, 1103]);
  open("Inbox");
  await comes(1);
  mail.calls.length = 0;
  open("Work");
  await comes(1101);
  await settle(mail);
  expect(placeOf(1100)).toBe(0);
  expect(chosen()).toEqual([]);
  expect(isEmpty()).toBe(true);
  expect(mail.of("query_message")).toEqual([]);
});

test("a row that was chosen but not shown yet does not open later", async () => {
  const mail = world({ 10: many(1, 3), 11: many(1000, 300) });
  show();
  await comes(1);
  open("Work");
  await read(1001);
  // Both at once, before anything is rendered.
  act(() => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "j", bubbles: true }));
    within(screen.getByRole("complementary", { name: "Accounts and folders" })).getByText("Inbox").click();
  });
  await comes(1);
  mail.calls.length = 0;
  open("Work");
  await comes(1001);
  await settle(mail);
  expect(mail.of("query_message").map(({ args }) => args.messageId)).not.toContain(1002);
});

test("a folder or an account that goes away takes its place along, also while that is looked for", async () => {
  const mail = await leftInTheMiddle();
  const release = mail.hold("query_position");
  open("Work");
  mail.state.folders = mail.state.folders.filter(({ id }) => id !== 11);
  delete mail.state.lists[11];
  await mail.change([11]);
  await release();
  await comes(1);
  await settle(mail);
  expect(isEmpty()).toBe(true);
  expect(screen.queryByRole("alert")).toBeNull();
  // The new one with the same name is another folder.
  mail.state.folders.push(folder(14, "Work"));
  mail.state.lists[14] = many(1000, 300);
  await mail.change([14]);
  await screen.findByText("Work");
  open("Work");
  await comes(1000);
  await settle(mail);
  expect(list().scrollTop).toBe(0);
  expect(isEmpty()).toBe(true);
});

test("the last account can go while a place is looked for", async () => {
  const mail = await leftInTheMiddle();
  const release = mail.hold("query_position");
  open("Work");
  mail.state.accounts = [];
  mail.state.folders = [];
  mail.state.lists = {};
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [1], folders: [10, 11], messages: null }),
  );
  await release();
  await waitFor(() => expect(screen.queryByRole("listbox", { name: "Messages" })).toBeNull());
  await settle(mail);
  expect(screen.queryByRole("alert")).toBeNull();
});

test("all inboxes together are where they were", async () => {
  const mail = world({ 10: many(1, 300), 11: many(1000, 3) });
  mail.state.accounts.push(account(2));
  mail.state.folders.push(folder(20, "Second", { accountId: 2, role: "inbox" }));
  mail.state.lists[20] = many(3000, 50);
  show();
  await comes(1);
  scroll(200 * ROW_HEIGHT);
  await read(203);
  open("Work");
  await comes(1000);
  mail.state.lists[10]?.unshift(message(5000));
  await mail.change([10]);
  open("All inboxes");
  await text(203);
  expect(placeOf(201)).toBe(0);
});

test("if the place cannot be found out, the list begins at the top", async () => {
  const mail = await leftInTheMiddle();
  const { lists } = mail.state;
  // Reading any row fails, but not a page.
  Object.defineProperty(mail.state, "conversations", {
    get: () => {
      throw { code: "store_failed" };
    },
  });
  open("Work");
  await comes(1000);
  expect(list().scrollTop).toBe(0);
  expect(isEmpty()).toBe(true);
  expect(lists[11]).toHaveLength(1000);
});

test("in the middle of a huge folder, only what is there is read", async () => {
  const mail = world({ 10: many(1, 3), 11: many(1000, 200_000) });
  show();
  await comes(1);
  open("Work");
  await comes(1000);
  // The scroll bar has another scale there.
  scroll(4_000_000);
  await waitFor(() => expect(options().some(({ dataset }) => Number(dataset.message) > 100_000)).toBe(true));
  const row = options()[8] as HTMLElement;
  const id = Number(row.dataset.message);
  fireEvent.click(row);
  await text(id);
  const before = placeOf(id) as number;
  open("Inbox");
  await comes(1);
  mail.state.lists[11]?.unshift(...many(500_000, 250));
  await mail.change([11]);
  mail.calls.length = 0;
  open("Work");
  await text(id);
  await settle(mail);
  expect(Math.abs((placeOf(id) as number) - before)).toBeLessThanOrEqual(2);
  expect(mail.pages(11).every((offset) => Math.abs((offset as number) - 100_250) < 300)).toBe(true);
  expect(new Set(mail.pages(11)).size).toBeLessThanOrEqual(2);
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
