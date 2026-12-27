// What other programs delete or move does not stay chosen, and nothing else is opened, marked or removed
// because of that.
import { clearMocks } from "@tauri-apps/api/mocks";
import { cleanup, configure, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { MessageRow } from "./bindings/MessageRow";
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
  press,
  read,
  readForLong,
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

const unread = (from: number, count: number) =>
  many(from, count).map((row) => ({ ...row, seen: false }));
const add = (id: number) => fireEvent.click(within(list()).getByText(`Mail ${id}`), { ctrlKey: true });
const chooseAll = () => fireEvent.keyDown(list(), { key: "a", ctrlKey: true });
const says = (what: string) => screen.findByText(what);
const NOTE = "No longer in this list";

/** Another program takes these messages out of a folder. */
async function lose(mail: World, id: number, ...messages: number[]): Promise<void> {
  mail.state.lists[id] = (mail.state.lists[id] ?? []).filter((row) => !messages.includes(row.id));
  await mail.change([id], messages);
  await settle(mail);
}
/** What was changed, without what only the windows are told. */
const actions = ({ calls }: World) =>
  calls
    .filter(({ command }) => /^action_(archive|delete|junk|mark|move)$/.test(command))
    .map(({ command, args }) => [command, (args.targets as { ids: number[] }).ids]);

/** Every key that changes what is chosen. */
function pressAll(): void {
  for (const key of ["Delete", "e", "!", "u", "s", "m"]) {
    press(key);
  }
  expect(screen.queryByRole("dialog")).toBeNull();
}

test.each([true, false])(
  "what is read stays, but no key is for it or for another one (conversations: %s)",
  async (conversations) => {
    updateSettings({ conversations });
    const mail = world({ 10: unread(1, 5) });
    show();
    await read(3);
    await lose(mail, 10, 3);
    expect(await says(NOTE)).toBeTruthy();
    expect(screen.getByText("Text of 3")).toBeTruthy();
    expect(chosen()).toEqual([]);
    expect(options()).toHaveLength(4);
    expect(list().hasAttribute("aria-activedescendant")).toBe(false);
    expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Mark as read" })).toBeNull();
    expect(screen.getByRole("button", { name: "Reply" })).toBeTruthy();

    pressAll();
    for (const key of ["Escape", "Enter", "ContextMenu"]) {
      fireEvent.keyDown(list(), { key });
    }
    fireEvent.contextMenu(list());
    expect(screen.queryByRole("menu")).toBeNull();
    await readForLong();
    await settle(mail);
    expect(chosen()).toEqual([]);
    // It was really read for as long as that takes, and the others were not.
    expect(actions(mail).filter(([, ids]) => (ids as number[]).some((id) => id !== 3))).toEqual([]);
    expect(actions(mail).filter(([command]) => command !== "action_mark")).toEqual([]);

    // The keys go on from where it was.
    press("j");
    await text(4);
    expect(chosen()).toEqual([4]);
    expect(screen.queryByText(NOTE)).toBeNull();
    await lose(mail, 10, 4);
    await says(NOTE);
    press("k");
    await text(2);
    expect(chosen()).toEqual([2]);
  },
);

test("the draft that has taken the place of what was read is not opened", async () => {
  const mail = world({ 10: [message(1), message(2, { draft: true })] });
  show();
  await read(1);
  await lose(mail, 10, 1);
  await says(NOTE);
  fireEvent.keyDown(list(), { key: "Enter" });
  await settle(mail);
  expect(mail.of("action_edit_draft")).toEqual([]);
});

test("of several, those that are left stay chosen, and only they are deleted", async () => {
  const mail = world({ 10: unread(1, 6), 12: [] });
  show();
  await read(1);
  add(2);
  add(4);
  add(5);
  await says("4 conversations selected");
  // One is deleted, and the one that was chosen last is moved.
  mail.state.lists[12] = [message(5)];
  await lose(mail, 10, 2, 5);
  await says("2 conversations selected");
  expect(chosen()).toEqual([1, 4]);
  press("Delete");
  await waitFor(() => expect(actions(mail).at(-1)).toEqual(["action_delete", [1, 4]]));
});

test("the last one of several is not opened, and neither is one that was not chosen", async () => {
  const mail = world({ 10: unread(1, 6) });
  show();
  await read(1);
  mail.calls.length = 0;
  add(2);
  add(3);
  await says("3 conversations selected");
  await lose(mail, 10, 1, 2);
  expect(chosen()).toEqual([3]);
  expect(isEmpty()).toBe(true);
  await readForLong();
  await lose(mail, 10, 3);
  expect(chosen()).toEqual([]);
  expect(isEmpty()).toBe(true);
  pressAll();
  await settle(mail);
  expect(mail.of("query_message")).toEqual([]);
  expect(actions(mail)).toEqual([]);
});

test("rows that were never read are only gone if the database says so", async () => {
  const mail = world({ 10: many(1, 1000) });
  show();
  await comes(1);
  chooseAll();
  await says("1,000 conversations selected");
  await lose(mail, 10, 1000, 700);
  await says("998 conversations selected");
  // Mail that comes is not chosen, and what is chosen stays so.
  mail.state.lists[10]?.unshift(message(2000));
  await mail.change([10], [2000]);
  await comes(2000);
  await settle(mail);
  expect(screen.getByText("998 conversations selected")).toBeTruthy();
});

test("a folder that is fetched again, and a database that does not answer, are no reason", async () => {
  const mail = world({ 10: many(1, 4) });
  show();
  await read(1);
  add(2);
  add(3);
  const all = mail.state.lists[10] as MessageRow[];
  // Its UIDs are not valid any more, so for a while it has no messages.
  mail.state.unsure = new Set([1, 2, 3]);
  await lose(mail, 10, 1, 2, 3, 4);
  expect(options()).toEqual([]);
  expect(screen.getByText("3 conversations selected")).toBeTruthy();
  mail.state.lists[10] = all.slice(0, 2);
  await mail.change([10], [1, 2]);
  await settle(mail);
  expect(chosen()).toEqual([1, 2]);
  expect(screen.getByText("3 conversations selected")).toBeTruthy();
  // When it is complete, it is known what is gone. The first question gets no answer.
  mail.state.unsure.clear();
  let failures = 1;
  mail.state.before = ({ command }) => {
    if (command === "query_missing" && failures-- > 0) {
      throw { code: "internal" };
    }
  };
  await mail.change([10]);
  await settle(mail);
  expect(screen.getByText("3 conversations selected")).toBeTruthy();
  await mail.change([10]);
  await says("2 conversations selected");
  expect(chosen()).toEqual([1, 2]);
});

const thread = (id: number) => message(id, { threadId: 7, threadSize: 3, seen: false });

test("a conversation with one message less stays chosen, and none takes the place of what is read", async () => {
  const all = [1, 2, 3].map(thread);
  const mail = world({ 10: [thread(1), message(9)] }, { 7: all });
  show();
  await read(1);
  await readForLong();
  mail.calls.length = 0;
  // The newest one is what stands for it in the list, and what is read.
  mail.state.conversations[7] = all.slice(1);
  mail.state.lists[10] = [thread(2), message(9)];
  await mail.change([10], [1]);
  await comes(2);
  await says(NOTE);
  expect(chosen()).toEqual([2]);
  expect(screen.getByText("Text of 1")).toBeTruthy();
  // The conversation is still chosen, so it can be removed, but there is nothing to mark.
  expect(screen.getByRole("button", { name: "Whole conversation: Delete" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Star" })).toBeNull();
  press("u");
  press("s");
  await readForLong();
  await settle(mail);
  expect(mail.of("query_message").filter(({ args }) => args.messageId !== 1)).toEqual([]);
  expect(actions(mail)).toEqual([]);
  // Somebody who goes on finds the others.
  press("n");
  await text(2);
  expect(screen.queryByText(NOTE)).toBeNull();
  press("Delete");
  await waitFor(() => expect(actions(mail).at(-1)).toEqual(["action_delete", [7]]));
});

test("a conversation that has left the list is not chosen, even if it can still be read", async () => {
  const all = [1, 2, 3].map(thread);
  const mail = world({ 10: [thread(1), message(9)] }, { 7: all });
  show();
  await read(1);
  // It was archived on the phone.
  await lose(mail, 10, 1);
  await says(NOTE);
  expect(chosen()).toEqual([]);
  expect(screen.queryByRole("button", { name: /Delete/ })).toBeNull();
  press("n");
  await text(2);
  mail.calls.length = 0;
  press("Delete");
  await settle(mail);
  expect(actions(mail)).toEqual([]);
});

test("in all inboxes together, only what is gone there is not chosen", async () => {
  const other = (id: number) => message(id, { accountId: 2 });
  const mail = world({ 10: [message(1), message(3)], 20: [other(2), other(4)] });
  mail.state.accounts.push(account(2));
  mail.state.folders.push(folder(20, "INBOX", { accountId: 2, role: "inbox" }));
  show();
  await comes(4);
  chooseAll();
  await says("4 conversations selected");
  await lose(mail, 20, 2);
  await says("3 conversations selected");
  press("e");
  await waitFor(() => expect(actions(mail)).toEqual([["action_archive", [1, 3, 4]]]));
});

test("what was found stays chosen when it is moved, but not when it is deleted", async () => {
  const mail = world({ 10: many(1, 4), 12: [] });
  mail.state.found = () => Object.values(mail.state.lists).flat();
  show();
  await comes(1);
  searchFor("mail");
  await screen.findByText("Found: 4");
  await read(1);
  add(2);
  add(3);
  await says("3 messages selected");
  mail.state.lists[12] = [message(2)];
  await lose(mail, 10, 2);
  expect(screen.getByText("3 messages selected")).toBeTruthy();
  await lose(mail, 10, 3);
  await says("2 messages selected");
  press("Delete");
  await waitFor(() => expect(actions(mail)).toEqual([["action_delete", [1, 2]]]));
});

test("a found message that is deleted while it is read stays there without being chosen", async () => {
  const mail = world({ 10: many(1, 3) });
  mail.state.found = () => mail.state.lists[10] ?? [];
  show();
  await comes(1);
  searchFor("mail");
  await screen.findByText("Found: 3");
  await read(2);
  await lose(mail, 10, 2);
  await says(NOTE);
  await waitFor(() => expect(options()).toHaveLength(2));
  pressAll();
  await settle(mail);
  expect(actions(mail)).toEqual([]);
  expect(screen.getByText("Text of 2")).toBeTruthy();
});

test("a command decides itself what follows, also if the list knows first", async () => {
  const mail = world({ 10: many(1, 5) });
  show();
  await read(2);
  const release = mail.hold("action_archive");
  press("e");
  await lose(mail, 10, 2);
  // Nothing else is said about it meanwhile.
  expect(screen.queryByText(NOTE)).toBeNull();
  await release();
  await text(3);
  expect(chosen()).toEqual([3]);
});

test("if the command fails, what is gone is not chosen any more", async () => {
  const mail = world({ 10: many(1, 5) });
  show();
  await read(2);
  const release = mail.hold("action_archive");
  mail.state.before = ({ command }) => {
    if (command === "action_archive") {
      throw { code: "folder_unavailable" };
    }
  };
  press("e");
  await lose(mail, 10, 2);
  await release();
  await says(NOTE);
  expect(chosen()).toEqual([]);
});

test("what was gone when its list was left is not opened again", async () => {
  const mail = world({ 10: many(1, 5), 11: [message(20)] });
  show();
  await read(2);
  await lose(mail, 10, 2);
  await says(NOTE);
  open("Work");
  await comes(20);
  // Somebody has brought it back.
  mail.state.lists[10] = many(1, 5);
  await mail.change([10], [2]);
  open("Inbox");
  await comes(2);
  await settle(mail);
  expect(chosen()).toEqual([]);
  expect(isEmpty()).toBe(true);
});
