import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, test, vi } from "vitest";

import { App } from "./App";
import type { MessageRow } from "./bindings/MessageRow";
import type { Opened } from "./bindings/Opened";
import type { Undoable } from "./bindings/Undoable";
import { OFFER_MS } from "./components/undo-notice";
import { READ_DELAY_MS } from "./panes/read-delay";
import { MAIL_EVENT } from "./queries";
import {
  areGone,
  type Call,
  chooseInCard,
  client,
  events,
  folder,
  inbox10,
  mail,
  type Mailbox,
  markOf,
  marks,
  message,
  noticeArea,
  pass,
  removals,
  rowWith,
  searchNow,
  serve,
  stopClock,
  twoAccounts,
  untilThen,
} from "./test-app";

test("rows are archived and deleted, and the next one opens", async () => {
  const calls = serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  fireEvent.keyDown(window, { key: "Delete" });
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  // There is no older one, and the one before is on its way out.
  fireEvent.click(screen.getByRole("button", { name: "Archive" }));
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  fireEvent.keyDown(window, { key: "e" });
  const targets = (ids: number[]) => ({ kind: "conversations", ids, mailbox: inbox10 });
  await waitFor(() =>
    expect(removals(calls)).toEqual([
      { command: "action_delete", args: { targets: targets([2]), forGood: false } },
      { command: "action_archive", args: { targets: targets([3]) } },
      { command: "action_archive", args: { targets: targets([7]) } },
    ]),
  );
});

test("what was removed is not opened, read or removed again, however long the list still shows it", async () => {
  const rows = mail.map((row) => ({ ...row, seen: row.id === 1 }));
  const calls = serve({ messages: { 10: rows }, isStuck: true });
  render(<App client={client()} />);
  const two = await screen.findByText("Two");
  stopClock();
  const start = performance.now();
  let passed = 0;
  vi.spyOn(performance, "now").mockImplementation(() => start + passed);
  const wait = () => {
    // Much longer than any row takes to leave.
    passed += 60_000;
    pass(60_000);
  };
  fireEvent.click(two);
  await untilThen(() => expect(screen.getByText("Text of 2")).toBeTruthy());
  fireEvent.keyDown(window, { key: "Delete" });
  await untilThen(() => expect(screen.getByText("Text of 3")).toBeTruthy());
  const from = calls.length;
  wait();
  fireEvent.keyDown(window, { key: "e" });
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  for (const key of ["j", "j", "k"]) {
    fireEvent.keyDown(window, { key });
  }
  fireEvent.click(two);
  fireEvent.click(two.closest("[role=option]")?.querySelector("[data-delete]") as Element);
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "End" });
  wait();
  expect(screen.getByText("Text of 1")).toBeTruthy();
  const later = calls.slice(from);
  expect(opened(later).map(({ args }) => args)).toEqual([{ messageId: 1 }]);
  expect(marks(later)).toEqual([markOf([3], "seen", true)]);
  expect(deletedIds(later)).toEqual([[3]]);
});

test("keys that were pressed before a command failed do nothing, and neither does a key that is held", async () => {
  const waiting: { resolve: (value: unknown) => void; reject: (reason: unknown) => void }[] = [];
  const calls = serve({
    messages: { 10: mail },
    archive: () => new Promise((resolve, reject) => waiting.push({ resolve, reject })),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  for (let press = 0; press < 3; press++) {
    fireEvent.keyDown(window, { key: "e" });
  }
  await waitFor(() => expect(waiting).toHaveLength(1));
  await act(async () => waiting[0]?.reject({ code: "store_failed" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByText("Text of 1")).toBeTruthy();
  expect(removals(calls)).toHaveLength(1);

  fireEvent.keyDown(window, { key: "e" });
  fireEvent.keyDown(window, { key: "e", repeat: true });
  await waitFor(() => expect(waiting).toHaveLength(2));
  await act(async () => waiting[1]?.resolve(null));
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(removals(calls)).toHaveLength(2);
});

const clickBin = async (subject: string) =>
  void fireEvent.click((await rowWith(subject)).querySelector("[data-delete]") as Element);
/** Opens the menu of a row and returns what is in it. */
async function openRowMenu(subject: string): Promise<(string | null)[]> {
  fireEvent.contextMenu(await rowWith(subject), { button: 2, clientX: 5, clientY: 5 });
  return screen.getAllByRole("menuitem").map((item) => item.textContent);
}
const pick = (name: string) => void fireEvent.click(screen.getByRole("menuitem", { name }));
const opened = (calls: Call[]) => calls.filter(({ command }) => command === "query_message");
const conversationsOf = (ids: number[]) => ({ kind: "conversations", ids, mailbox: inbox10 });
const ALL_ITEMS = [
  "Reply",
  "Reply to all",
  "Forward",
  "Mark as read",
  "Add star",
  "Archive",
  "Move to…",
  "Move to Promotions",
  "Mark as junk",
  "Delete",
];

test("a row can be deleted with the mouse without opening it", async () => {
  // The one that is opened below is read already, because it could become read while it is shown.
  const calls = serve({ messages: { 10: mail.map((row) => ({ ...row, seen: row.id === 1 })) } });
  render(<App client={client()} />);
  await clickBin("Two");
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  expect(removals(calls)).toEqual([
    { command: "action_delete", args: { targets: conversationsOf([2]), forGood: false } },
  ]);
  expect(screen.getByText("No message selected")).toBeTruthy();
  await areGone("Two");
  // What is read stays, whatever is deleted around it.
  fireEvent.click(await rowWith("One"));
  await screen.findByText("Text of 1");
  await clickBin("Three");
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  await areGone("Three");
  expect(screen.getByText("Text of 1")).toBeTruthy();
  expect(new Set(opened(calls).map(({ args }) => (args as { messageId: number }).messageId))).toEqual(
    new Set([1]),
  );
  expect(marks(calls)).toEqual([]);
});

test("the bin of the row that is read does what the key does, and the keys wait for it", async () => {
  const waiting: ((value: unknown) => void)[] = [];
  const calls = serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await rowWith("One"));
  await screen.findByText("Text of 1");
  mockSlowDelete(calls, waiting);
  await clickBin("One");
  // The same row twice is one row, and the key is for the next one.
  await clickBin("One");
  fireEvent.keyDown(window, { key: "Delete" });
  // Another row does not have to wait.
  await clickBin("Three");
  await waitFor(() => expect(waiting).toHaveLength(2));
  await act(async () => waiting[1]?.({ kind: "done" }));
  expect(waiting).toHaveLength(2);
  await act(async () => waiting[0]?.({ kind: "done" }));
  await waitFor(() => expect(waiting).toHaveLength(3));
  expect(deletedIds(calls)).toEqual([[7], [3], [2]]);
});

/** From here on, deleting takes until the test answers. */
function mockSlowDelete(calls: Call[], waiting: ((value: unknown) => void)[]) {
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "action_delete") {
      return new Promise((resolve) => waiting.push(resolve));
    }
    if (command === "query_undo") {
      return null;
    }
    return new Promise(() => {});
  }, events);
}
const deletedIds = (calls: Call[]) =>
  removals(calls).map(({ args }) => (args as { targets: { ids: number[] } }).targets.ids);

test("a row that is gone but still shown is not deleted twice", async () => {
  const calls = serve({
    messages: { 10: mail },
    // In the trash by now, where deleting is final.
    final: () => (deletedIds(calls).length > 1 ? 1 : 0),
    isStuck: true,
  });
  render(<App client={client()} />);
  await openRowMenu("Two");
  // The row is deleted while its menu is open.
  const again = screen.getByRole("menuitem", { name: "Delete" });
  const looks = () => calls.filter(({ command }) => command === "query_undo").length;
  const before = looks();
  await clickBin("Two");
  // It is done, because the page asks whether it can be undone.
  await waitFor(() => expect(looks()).toBeGreaterThan(before));
  await clickBin("Two");
  fireEvent.click(again);
  // Another command would have been sent before this one.
  fireEvent.click((await rowWith("Three")).querySelector("[data-star]") as Element);
  await waitFor(() => expect(marks(calls)).toHaveLength(1));
  expect(deletedIds(calls)).toEqual([[2]]);
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a failed deletion is said and changes nothing", async () => {
  const calls = serve({
    messages: { 10: mail },
    final: () => {
      throw { code: "store_failed" };
    },
  });
  render(<App client={client()} />);
  fireEvent.click(await rowWith("One"));
  await screen.findByText("Text of 1");
  await clickBin("Two");
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Action failed: /);
  expect(screen.getByText("Text of 1")).toBeTruthy();
  // It can be tried again.
  await clickBin("Two");
  await waitFor(() => expect(deletedIds(calls)).toEqual([[2], [2]]));
});

test("the bin asks in the trash, and hides what was found", async () => {
  const calls = serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: mail },
    search: () => mail,
    final: ({ kind }) => (kind === "conversations" ? 1 : 0),
  });
  render(<App client={client()} />);
  expect((await rowWith("Two")).querySelector("[data-delete]")?.getAttribute("title")).toBe(
    "Delete forever",
  );
  await clickBin("Two");
  const dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Delete forever" }));
  await waitFor(() => expect(deletedIds(calls)).toEqual([[2], [2]]));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  searchNow("o");
  await screen.findByText("Found: 3");
  await clickBin("Three");
  await screen.findByText("Found: 2");
  expect(removals(calls).at(-1)?.args).toEqual({
    targets: { kind: "messages", ids: [3], mailbox: null },
    forGood: false,
  });
});

test("the menu of a row is for that row, which is not opened, and stays so with new mail", async () => {
  // The one that is opened is read already. Otherwise it would become read after a while.
  const rows = { 10: mail.map((row) => ({ ...row, seen: row.id === 3 })) };
  const calls = serve({ messages: rows });
  render(<App client={client()} />);
  fireEvent.click(await rowWith("Three"));
  await screen.findByText("Text of 3");
  expect(await openRowMenu("Two")).toEqual(ALL_ITEMS);
  rows[10] = [message(9, "New", { receivedAt: 1_800_000_000 }), ...rows[10]];
  await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [] }));
  await rowWith("New");
  pick("Archive");
  await waitFor(() =>
    expect(removals(calls)).toEqual([
      { command: "action_archive", args: { targets: conversationsOf([2]) } },
    ]),
  );
  screen.getByRole("listbox", { name: "Messages" }).focus();
  await openRowMenu("One");
  expect(document.activeElement?.textContent).toBe("Reply");
  pick("Mark as read");
  // The keys go on working in the list.
  expect(document.activeElement).toBe(screen.getByRole("listbox", { name: "Messages" }));
  await openRowMenu("One");
  pick("Add star");
  await openRowMenu("One");
  pick("Reply to all");
  expect(marks(calls)).toEqual([
    { targets: conversationsOf([7]), mark: "seen", value: true },
    { targets: conversationsOf([7]), mark: "flagged", value: true },
  ]);
  expect(calls.find(({ command }) => command === "action_answer")?.args).toEqual({
    messageId: 1,
    kind: "reply_all",
  });
  await openRowMenu("New");
  pick("Move to…");
  await screen.findByRole("dialog", { name: "Move to" });
  // Only the one that was chosen has ever been opened.
  expect(screen.getByText("Text of 3")).toBeTruthy();
  const ids = opened(calls).map(({ args }) => (args as { messageId: number }).messageId);
  expect(new Set(ids)).toEqual(new Set([3]));
});

test("the menu of several rows is for all of them, and has only what can be done", async () => {
  const calls = serve({
    ...twoAccounts,
    messages: {
      10: [message(1, "One", { draft: true }), message(3, "Three")],
      20: [message(2, "Two", { accountId: 2, flagged: true })],
    },
  });
  render(<App client={client()} />);
  expect(await openRowMenu("One")).toEqual([
    "Continue editing",
    "Mark as unread",
    "Add star",
    "Archive",
    "Move to…",
    "Delete",
  ]);
  pick("Continue editing");
  expect(calls.at(-1)).toEqual({ command: "action_edit_draft", args: { messageId: 1 } });
  fireEvent.click(await rowWith("One"));
  fireEvent.click(await rowWith("Two"), { ctrlKey: true });
  await screen.findByText("2 conversations selected");
  // Of two accounts, and the keys act on the second one, which has a star.
  expect(await openRowMenu("One")).toEqual([
    "Mark as unread",
    "Remove star",
    "Archive",
    "Move to Promotions",
    "Mark as junk",
    "Delete",
  ]);
  pick("Delete");
  await waitFor(() => expect(deletedIds(calls)).toEqual([[1, 2]]));
  await areGone("One", "Two");
  await clickBin("Three");
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  expect(removals(calls).at(-1)?.args).toMatchObject({
    targets: { kind: "conversations", ids: [3], mailbox: { kind: "inboxes" } },
  });
});

test("what the menu says about the message that is read counts", async () => {
  let answer = (_: Opened) => {};
  const calls = serve({
    messages: { 10: [message(2, "Two", { seen: false })] },
    opened: () => new Promise((resolve) => (answer = resolve)) as unknown as Opened,
  });
  render(<App client={client()} />);
  const row = await rowWith("Two");
  fireEvent.click(row);
  await waitFor(() => expect(opened(calls)).toHaveLength(1));
  // It is marked by itself a while after this, unless the user has said something.
  const text = { kind: "ready", text: "Here", hasHtml: false } as const;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    answer({ ...text, attachments: [], remotePictures: { kind: "none" }, recipients: { to: [], cc: [], bcc: [] } });
    await untilThen(() => expect(screen.getByText("Here")).toBeTruthy());
    fireEvent.contextMenu(row, { button: 2, clientX: 5, clientY: 5 });
    pick("Mark as read");
    pass(READ_DELAY_MS * 2);
    expect(marks(calls)).toEqual([{ targets: conversationsOf([2]), mark: "seen", value: true }]);
  } finally {
    vi.useRealTimers();
  }
});

test("in a search, the menu goes by the message that it is for", async () => {
  const calls = serve({
    messages: { 10: [] },
    search: () => [message(5, "Five", { isJunk: true }), message(6, "Six")],
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("i");
  await screen.findByText("Found: 2");
  expect(await openRowMenu("Six")).toContain("Mark as junk");
  expect(await openRowMenu("Five")).toContain("Not junk");
  pick("Not junk");
  await screen.findByText("Found: 1");
  expect(removals(calls).map(({ args }) => args)).toEqual([
    { targets: { kind: "messages", ids: [5], mailbox: null }, isJunk: false },
  ]);
});

test("the message that is read can be answered and forwarded", async () => {
  const calls = serve({
    messages: { 10: [message(1, "Report", { draft: true }), message(2, "Letter")] },
  });
  render(<App client={client()} />);
  const answers = () =>
    calls.filter(({ command }) => command === "action_answer").map(({ args }) => args);
  fireEvent.keyDown(document.body, { key: "r" });
  fireEvent.click(await screen.findByRole("option", { name: /Letter/ }));
  for (const name of ["Reply", "Reply to all", "Forward"]) {
    fireEvent.click(await screen.findByRole("button", { name }));
  }
  for (const key of ["r", "a", "f"]) {
    fireEvent.keyDown(document.body, { key });
    // Holding the key does not open more windows.
    fireEvent.keyDown(document.body, { key, repeat: true });
    fireEvent.keyDown(document.body, { key, ctrlKey: true });
  }
  const kinds = ["reply", "reply_all", "forward"];
  expect(answers()).toEqual([...kinds, ...kinds].map((kind) => ({ messageId: 2, kind })));

  fireEvent.click(screen.getByRole("option", { name: /Report/ }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Reply" })).toBeNull());
  fireEvent.keyDown(document.body, { key: "r" });
  expect(answers().length).toBe(6);
});

test("drafts open in a window for writing, but not by just looking at them", async () => {
  const calls = serve({
    messages: { 10: [message(1, "Report", { draft: true }), message(2, "Letter")] },
    strays: [{ messageId: 9, accountId: 1, subject: "Lost" }],
  });
  render(<App client={client()} />);
  const edited = () =>
    calls.filter(({ command }) => command === "action_edit_draft").map(({ args }) => args);
  const row = await screen.findByRole("option", { name: /Report/ });
  expect(row.textContent).toContain("Draft");
  fireEvent.click(row);
  // One is for the draft in the list above.
  const buttons = () => screen.getAllByRole("button", { name: "Continue editing" });
  await waitFor(() => expect(buttons().length).toBe(2));
  expect(edited()).toEqual([]);
  fireEvent.doubleClick(row);
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" });
  expect(edited()).toEqual([{ messageId: 1 }, { messageId: 1 }]);
  // Two clicks on the star are for the star.
  fireEvent.doubleClick(row.querySelector("[data-star]") as Element);
  expect(edited()).toHaveLength(2);
  const strays = screen.getByRole("region", { name: "Drafts without a folder" });
  expect(strays.textContent).toContain("Lost");
  fireEvent.click(within(strays).getByRole("button"));
  expect(edited().at(-1)).toEqual({ messageId: 9 });

  const other = screen.getByRole("option", { name: /Letter/ });
  fireEvent.click(other);
  fireEvent.doubleClick(other);
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" });
  expect(edited().length).toBe(3);
  expect(buttons().length).toBe(1);
});

test("that a draft cannot be opened can be dismissed", async () => {
  serve({
    messages: { 10: [message(1, "Report", { draft: true })] },
    strays: [{ messageId: 9, accountId: 1, subject: "Lost" }],
  });
  render(<App client={client()} />);
  const strays = await screen.findByRole("region", { name: "Drafts without a folder" });
  mockIPC(() => {
    throw { code: "window_failed" };
  }, events);
  fireEvent.click(within(strays).getByRole("button", { name: "Continue editing" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Cannot open message: /);
  const dismiss = screen.getByRole("button", { name: "Dismiss" });
  dismiss.focus();
  fireEvent.click(dismiss);
  expect(screen.queryByRole("alert")).toBeNull();
  // The other notice is still there.
  expect(document.activeElement).toBe(noticeArea());
});

test("nothing is deleted for good without asking", async () => {
  const calls = serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: mail },
    final: () => 1200,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.click(screen.getByRole("button", { name: "Delete forever" }));
  let dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  expect(dialog.textContent).toContain("1,200");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const forGood = () => removals(calls).map(({ args }) => (args as { forGood: boolean }).forGood);
  expect(forGood()).toEqual([false]);
  expect(screen.getByText("Text of 1")).toBeTruthy();

  fireEvent.keyDown(window, { key: "Delete" });
  dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Delete forever" }));
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(forGood()).toEqual([false, false, true]);
});

test("a question about one row stops the keys that wait for another one", async () => {
  let done = (_: unknown) => {};
  const calls = serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: mail },
    final: () => 1,
    archive: () => new Promise((resolve) => (done = resolve)),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "e" });
  fireEvent.keyDown(window, { key: "!" });
  await clickBin("Three");
  await screen.findByRole("dialog", { name: "Delete forever?" });
  await act(async () => done(null));
  await screen.findByText("Text of 2");
  expect(removals(calls).map(({ command }) => command)).toEqual(["action_archive", "action_delete"]);
});

describe.each(["Cancel", "go on"])("keys that were pressed before a question, then %s", (answer) => {
  test("do nothing after deleting for good", async () => {
    const calls = serve({
      folders: [folder(12, "Trash", { role: "trash" })],
      messages: { 12: mail },
      final: () => 1,
    });
    render(<App client={client()} />);
    fireEvent.click(await screen.findByText("One"));
    await screen.findByText("Text of 1");
    fireEvent.keyDown(window, { key: "Delete" });
    fireEvent.keyDown(window, { key: "!" });
    const dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
    const button = answer === "Cancel" ? "Cancel" : "Delete forever";
    fireEvent.click(within(dialog).getByRole("button", { name: button }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await screen.findByText(answer === "Cancel" ? "Text of 1" : "Text of 2");
    expect(removals(calls).map(({ command }) => command)).toEqual(
      answer === "Cancel" ? ["action_delete"] : ["action_delete", "action_delete"],
    );
    // Keys count again from here on.
    fireEvent.keyDown(window, { key: "!" });
    await waitFor(() => expect(removals(calls).at(-1)?.command).toBe("action_junk"));
  });

  test("do nothing after moving", async () => {
    let done = (_: unknown) => {};
    const calls = serve({
      folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
      messages: { 10: mail },
      archive: () => new Promise((resolve) => (done = resolve)),
    });
    render(<App client={client()} />);
    fireEvent.click(await screen.findByText("One"));
    await screen.findByText("Text of 1");
    for (const key of ["e", "m", "!"]) {
      fireEvent.keyDown(window, { key });
    }
    await waitFor(() => expect(removals(calls)).toHaveLength(1));
    await act(async () => done(null));
    const dialog = await screen.findByRole("dialog", { name: "Move to" });
    fireEvent.click(
      answer === "Cancel"
        ? within(dialog).getByRole("button", { name: "Cancel" })
        : await within(dialog).findByRole("option", { name: "Work" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await screen.findByText(answer === "Cancel" ? "Text of 2" : "Text of 3");
    expect(removals(calls).map(({ command }) => command)).toEqual(
      answer === "Cancel" ? ["action_archive"] : ["action_archive", "action_move"],
    );
  });
});

test("the folder to move to can be found by typing", async () => {
  const calls = serve({
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(11, "Work"),
      folder(12, "Work/Travel"),
      folder(13, "Deleted", { role: "trash" }),
      folder(14, "Locked", { selectable: false }),
    ],
    messages: { 10: mail },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "m" });
  const dialog = await screen.findByRole("dialog", { name: "Move to" });
  const options = () =>
    within(dialog)
      .getAllByRole("option")
      .map((option) => option.textContent);
  expect(options()).toEqual(["Trash", "Work", "Work / Travel"]);
  const box = within(dialog).getByRole("combobox");
  fireEvent.change(box, { target: { value: "WORK" } });
  expect(options()).toEqual(["Work", "Work / Travel"]);
  fireEvent.keyDown(box, { key: "ArrowDown" });
  fireEvent.keyDown(box, { key: "Enter" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  const targets = { kind: "conversations", ids: [7], mailbox: inbox10 };
  expect(removals(calls)).toEqual([
    { command: "action_move", args: { targets, folderId: 12 } },
  ]);
});

test("one message of a conversation can be deleted alone", async () => {
  let all = [message(1, "Newest"), message(2, "Middle"), message(3, "Oldest")];
  const calls = serve({ messages: { 10: [all[0] as MessageRow] }, conversation: () => all });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Newest"));
  await screen.findByRole("list", { name: "Conversation" });
  fireEvent.keyDown(window, { key: "n" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  chooseInCard("Delete only this message");
  const targets = { kind: "messages", ids: [2], mailbox: inbox10 };
  await waitFor(() =>
    expect(removals(calls)).toEqual([
      { command: "action_delete", args: { targets, forGood: false } },
    ]),
  );
  all = all.filter(({ id }) => id !== 2);
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [2] }),
  );
  expect(await screen.findByText("Text of 3")).toBeTruthy();

  // The key is for the row in the list.
  fireEvent.keyDown(window, { key: "Delete" });
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  expect(removals(calls)[1]?.args).toMatchObject({ targets: { kind: "conversations" } });
});

/** A mailbox that remembers what was archived, as Rust does. */
function withUndo(change: Mailbox = {}) {
  const steps: Undoable[] = [];
  const rows = { 10: mail };
  return serve({
    messages: rows,
    archive: (targets) => {
      const { ids } = targets as { ids: number[] };
      const gone = mail.filter((row) => ids.includes(row.threadId));
      rows[10] = rows[10].filter((row) => !gone.includes(row));
      steps.push({ id: steps.length + 5, kind: "archive", messages: gone.length });
      return undefined;
    },
    undoable: () => steps.at(-1) ?? null,
    undo: () => {
      const step = steps.pop();
      rows[10] = mail;
      return step ? { count: step.messages, messages: [2], left: 0 } : null;
    },
    ...change,
  });
}
const undoStatus = () => document.querySelector("[data-undo]") as HTMLElement;
const undos = (calls: Call[]) => calls.filter(({ command }) => command === "action_undo");

test("what was archived can be undone with a button, and is chosen again", async () => {
  const calls = withUndo();
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  // What was done before this window was opened is not offered.
  expect(undoStatus().textContent).toBe("");
  fireEvent.keyDown(window, { key: "e" });
  await within(undoStatus()).findByText("Archived: 1");
  await screen.findByText("Text of 3");
  // The list was read without it, so it has to be read again.
  await areGone("Two");
  const button = within(undoStatus()).getByRole("button", { name: "Undo" });
  button.focus();
  fireEvent.click(button);
  await within(undoStatus()).findByText("Put back: 1");
  await screen.findByText("Text of 2");
  expect(undos(calls)).toEqual([{ command: "action_undo", args: { id: null } }]);
  // The button is gone. The focus is somewhere useful.
  expect(document.activeElement).not.toBe(document.body);
});

test("Z and Ctrl+Z undo, but not in a text field, and say if there is nothing", async () => {
  const calls = withUndo();
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "e" });
  await within(undoStatus()).findByText("Archived: 1");
  const search = screen.getByRole("searchbox");
  search.focus();
  fireEvent.keyDown(search, { key: "z" });
  fireEvent.keyDown(search, { key: "z", ctrlKey: true });
  expect(undos(calls)).toHaveLength(0);
  fireEvent.keyDown(window, { key: "z", ctrlKey: true, shiftKey: true });
  expect(undos(calls)).toHaveLength(0);
  fireEvent.keyDown(window, { key: "z" });
  await within(undoStatus()).findByText("Put back: 1");
  fireEvent.keyDown(window, { key: "z", ctrlKey: true });
  await within(undoStatus()).findByText("Nothing to undo");
  // Holding the key does not go on and on.
  fireEvent.keyDown(window, { key: "z", repeat: true });
  expect(undos(calls)).toHaveLength(2);
});

test("the offer goes away after a while, but not from under the pointer", async () => {
  withUndo();
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    fireEvent.keyDown(window, { key: "e" });
    await untilThen(() => expect(undoStatus().textContent).toContain("Archived: 1"));
    const card = undoStatus().firstElementChild as HTMLElement;
    fireEvent.pointerEnter(card);
    pass(OFFER_MS * 2);
    expect(undoStatus().textContent).toContain("Archived: 1");
    fireEvent.pointerLeave(card);
    pass(OFFER_MS - 1);
    expect(undoStatus().textContent).toContain("Archived: 1");
    pass(1);
    expect(undoStatus().textContent).toBe("");
  } finally {
    vi.useRealTimers();
  }
});

test("what could only be done in part can be undone, and says what stays", async () => {
  let step: Undoable | null = null;
  withUndo({
    archive: () => {
      step = { id: 9, kind: "archive", messages: 2 };
      throw { code: "no_archive" };
    },
    undoable: () => step,
    undo: () => ({ count: 1, messages: [1], left: 1 }),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "e" });
  await screen.findByText(/No archive folder/);
  await within(undoStatus()).findByText("Archived: 2");
  fireEvent.keyDown(window, { key: "z" });
  await within(undoStatus()).findByText("Put back: 1, not possible: 1");
  expect(screen.queryByText(/No archive folder/)).toBeNull();
});

test("what was deleted from the results of a search comes back there", async () => {
  let step: Undoable | null = null;
  serve({
    messages: { 10: [] },
    search: () => mail,
    final: () => {
      step = { id: 1, kind: "delete", messages: 1 };
      return 0;
    },
    undoable: () => step,
    undo: () => ({ count: 1, messages: [2], left: 0 }),
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("o");
  await screen.findByText("Found: 3");
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  fireEvent.keyDown(window, { key: "Delete" });
  await screen.findByText("Found: 2");
  fireEvent.keyDown(window, { key: "z" });
  await screen.findByText("Found: 3");
});

test("in the junk folder, messages are said not to be junk", async () => {
  const junk = { isJunk: true };
  const calls = serve({
    folders: [folder(10, "Spam", { role: "junk" })],
    messages: { 10: [message(1, "One", junk), message(2, "Two", junk), message(3, "Three", junk)] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  expect(screen.queryByRole("button", { name: "Mark as junk" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Not junk" }));
  await screen.findByText("Text of 2");
  // With a Chinese input method.
  fireEvent.keyDown(window, { key: "！" });
  await screen.findByText("Text of 3");
  const targets = (id: number) => ({ kind: "conversations", ids: [id], mailbox: inbox10 });
  expect(removals(calls).map(({ args }) => args)).toEqual([
    { targets: targets(1), isJunk: false },
    { targets: targets(2), isJunk: false },
  ]);
});

test("several rows can be junk, a draft cannot, and what was found is hidden then", async () => {
  const calls = serve({
    messages: { 10: [message(1, "One", { draft: true }), message(2, "Two"), message(3, "Three")] },
    search: () => [message(5, "Five", { isJunk: true }), message(6, "Six")],
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  expect(screen.queryByRole("button", { name: "Mark as junk" })).toBeNull();
  fireEvent.click(screen.getByText("Two"));
  fireEvent.click(screen.getByText("Three"), { ctrlKey: true });
  await screen.findByText("2 conversations selected");
  fireEvent.click(screen.getByRole("button", { name: "Mark as junk" }));
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  expect(removals(calls)[0]?.args).toMatchObject({ targets: { ids: [2, 3] }, isJunk: true });

  searchNow("i");
  await screen.findByText("Found: 2");
  fireEvent.click(await screen.findByText("Five"));
  await screen.findByText("Text of 5");
  fireEvent.click(screen.getByRole("button", { name: "Not junk" }));
  await screen.findByText("Found: 1");
  await screen.findByText("Text of 6");
  expect(removals(calls)[1]?.args).toMatchObject({ targets: { ids: [5] }, isJunk: false });
  expect(await screen.findByRole("button", { name: "Mark as junk" })).toBeTruthy();
});
