// Dragging messages to folders. There is no layout here, so the tests say what is under the pointer.
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "./App";
import { OPEN_EVENT } from "./mail-target";
import { AIM_MS } from "./panes/MessageList";
import { MAIL_EVENT } from "./queries";
import { DRAG_DISTANCE, OPEN_AFTER_MS } from "./pane-drag";
import { updateSettings } from "./settings";
import {
  account,
  type Call,
  changed,
  chosen,
  client,
  folder,
  many,
  type Mailbox,
  marks,
  message,
  messageOptions,
  pass,
  removals,
  rowWith,
  scrollList,
  searchNow,
  serve,
  stopClock,
  untilThen,
} from "./test-app";

let under: Element | null = null;
const { innerWidth } = window;

beforeEach(() => {
  under = null;
  vi.spyOn(document, "elementFromPoint").mockImplementation(() => under);
});
afterEach(() => {
  release();
  vi.restoreAllMocks();
  window.innerWidth = innerWidth;
});

const folders = [
  folder(10, "INBOX", { role: "inbox" }),
  folder(11, "Work"),
  folder(12, "Clients", { selectable: false }),
  folder(13, "Clients/Acme"),
  folder(20, "INBOX", { role: "inbox", accountId: 2 }),
  folder(21, "Choir", { accountId: 2 }),
];
const box = (change: Mailbox = {}): Mailbox => ({ folders, messages: { 10: many(5) }, ...change });
const two = (): Mailbox =>
  box({
    accounts: [account("up_to_date"), account("up_to_date", null, 2)],
    messages: { 10: many(3), 20: [message(9, "Subject 9", { accountId: 2 })] },
  });

async function start(mailbox = box()): Promise<Call[]> {
  const calls = serve(mailbox);
  render(<App client={client()} />);
  await messageOptions();
  await screen.findByRole("button", { name: "Work" });
  return calls;
}

const MOUSE = { pointerId: 1, pointerType: "mouse", button: 0 };
const press = (element: Element, more = {}) =>
  fireEvent.pointerDown(element, { ...MOUSE, buttons: 1, clientX: 400, clientY: 300, ...more });
const move = (clientX: number, more = {}) =>
  fireEvent.pointerMove(document.body, { ...MOUSE, button: -1, buttons: 1, clientX, clientY: 300, ...more });
const release = (more = {}) =>
  fireEvent.pointerUp(document.body, { ...MOUSE, buttons: 0, clientX: 50, clientY: 300, ...more });
const button = (name: string) => screen.getByRole("button", { name });
const over = (element: Element | null, more = {}) => {
  under = element;
  move(50, more);
};
/** Drags the row there, and does not let go. */
const carry = (row: Element, to: Element | null) => {
  press(row);
  over(to);
};

const card = () => document.querySelector("[data-drag-card]");
const look = (element: Element) => element.getAttribute("data-drop-look");
const dragged = () =>
  [...document.querySelectorAll("[data-dragged]")].map(
    (row) => /Subject \d+/.exec(row.textContent ?? "")?.[0],
  );
const opened = (calls: Call[]) => calls.filter(({ command }) => command === "query_message");
const moveOf = (ids: number[], folderId = 11, kind = "conversations") => ({
  command: "action_move",
  args: { targets: { kind, ids, mailbox: { kind: "folder", id: 10 } }, folderId },
});
const nothingIsLeft = () => {
  expect(card()).toBeNull();
  expect(dragged()).toEqual([]);
  expect(document.querySelector("[data-drop-look]")).toBeNull();
};

/** After a drag has ended without a drop, with the button still held or not. */
async function hasNoEffect(calls: Call[], isHeld = true): Promise<void> {
  nothingIsLeft();
  under = button("Work");
  // Without a pause after the button was let go, as in the browser.
  const row = within(screen.getByRole("listbox")).getByText("Subject 4");
  if (isHeld) {
    move(60);
    nothingIsLeft();
    release();
  }
  // The browser makes a click out of it.
  fireEvent.click(row);
  fireEvent.click(button("Work"));
  expect(chosen()).toEqual([]);
  await act(() => new Promise((resolve) => setTimeout(resolve)));
  expect(removals(calls)).toEqual([]);
  expect(marks(calls)).toEqual([]);
  expect(opened(calls)).toEqual([]);
  // Then everything is as before.
  press(row);
  release();
  fireEvent.click(row);
  expect(chosen()).toEqual(["Subject 4"]);
  expect(card()).toBeNull();
}

test("a row that is not chosen is moved without being chosen, opened or marked", async () => {
  const calls = await start(box({ messages: { 10: many(5, () => ({ seen: false })) } }));
  const row = await rowWith("Subject 2");
  press(row);
  move(400 - DRAG_DISTANCE + 1);
  expect(card()).toBeNull();
  move(400 - DRAG_DISTANCE);
  expect(card()?.textContent).toBe("Sender 2Subject 2");
  expect(dragged()).toEqual(["Subject 2"]);
  over(button("Work"));
  expect(look(button("Work"))).toBe("over");
  release();
  nothingIsLeft();
  await waitFor(() => expect(screen.queryByText("Subject 2")).toBeNull());
  expect(removals(calls)).toEqual([moveOf([2])]);
  expect(chosen()).toEqual([]);
  expect(marks(calls)).toEqual([]);
  expect(opened(calls)).toEqual([]);
});

test("dropping does the same as the dialog, for one, for several and for the open one", async () => {
  const run = async (names: string[], doMove: () => Promise<void>) => {
    const calls = serve(box());
    const { unmount } = render(<App client={client()} />);
    await screen.findByRole("button", { name: "Work" });
    for (const [index, name] of names.entries()) {
      fireEvent.click(await rowWith(name), { ctrlKey: index > 0 });
    }
    await doMove();
    await waitFor(() => expect(screen.queryByText(names[0] as string)).toBeNull());
    const interesting = /^(action_(?!use_language|take)|query_undo)/;
    const result = [
      calls.filter(({ command }) => interesting.test(command)),
      chosen(),
      (await messageOptions()).map((row) => row.textContent),
    ];
    unmount();
    return result;
  };
  for (const names of [["Subject 2"], ["Subject 2", "Subject 4"]]) {
    const dialog = await run(names, async () => {
      fireEvent.keyDown(window, { key: "m" });
      const picker = await screen.findByRole("dialog", { name: "Move to" });
      fireEvent.click(await within(picker).findByRole("option", { name: "Work" }));
    });
    const drop = await run(names, async () => {
      carry(await rowWith("Subject 2"), button("Work"));
      expect(dragged()).toEqual(names);
      release();
    });
    expect(drop).toEqual(dialog);
  }
});

test("a drop can be undone", async () => {
  const undoable = { id: 4, kind: "move", messages: 1 } as const;
  let step: typeof undoable | null = null;
  const calls = await start(
    box({ undoable: () => step, undo: () => ({ messages: [2], count: 1, left: 0 }) as never }),
  );
  carry(await rowWith("Subject 2"), button("Work"));
  step = undoable;
  release();
  await screen.findByText("Moved: 1");
  await waitFor(() => expect(screen.queryByText("Subject 2")).toBeNull());
  fireEvent.click(button("Undo"));
  await rowWith("Subject 2");
  expect(calls.filter(({ command }) => command === "action_undo")).toHaveLength(1);
});

test("a conversation goes as a whole", async () => {
  const calls = await start(
    box({ messages: { 10: [message(1, "Subject 1", { threadId: 7, threadSize: 3 })] } }),
  );
  carry(await rowWith("Subject 1"), button("Work"));
  release();
  expect(removals(calls)).toEqual([moveOf([7])]);
});

test("a message goes alone if there are no conversations", async () => {
  updateSettings({ conversations: false });
  const calls = await start();
  carry(await rowWith("Subject 3"), button("Work"));
  release();
  expect(removals(calls)).toEqual([moveOf([3], 11, "messages")]);
});

test("search results can be dropped where the dialog could move them", async () => {
  const calls = await start(box({ search: () => many(3) }));
  searchNow("subject");
  await waitFor(async () => expect(await messageOptions()).toHaveLength(3));
  const row = await rowWith("Subject 2");
  // They can be from anywhere, so every folder is offered, as in the dialog.
  carry(row, button("Inbox"));
  expect(look(button("Inbox"))).toBe("over");
  over(button("Work"));
  release();
  expect(removals(calls)).toEqual([
    { command: "action_move", args: { targets: { kind: "messages", ids: [2], mailbox: null }, folderId: 11 } },
  ]);
});

test("places that do not take the messages look different, and nothing happens there", async () => {
  const calls = await start(two());
  const [first] = screen.getAllByRole("button", { name: /^Inbox/ });
  fireEvent.click(first as Element);
  const row = await rowWith("Subject 2");
  press(row);
  move(300);
  const refused = [
    button("All inboxes"),
    first as Element,
    button("Choir"),
    screen.getByText("Clients").parentElement as Element,
  ];
  expect(refused.map(look)).toEqual(refused.map(() => "refuses"));
  expect([button("Work"), button("Acme")].map(look)).toEqual(["accepts", "accepts"]);
  for (const place of refused) {
    over(place);
    expect(look(place)).toBe("refuses");
    release();
    nothingIsLeft();
    await act(() => new Promise((resolve) => setTimeout(resolve)));
    press(row);
    move(300);
  }
  over(screen.getByRole("listbox"));
  release();
  expect(removals(calls)).toEqual([]);
});

test("messages of several accounts cannot be dropped anywhere", async () => {
  const calls = await start(two());
  fireEvent.click(await rowWith("Subject 2"));
  fireEvent.click(await rowWith("Subject 9"), { ctrlKey: true });
  carry(await rowWith("Subject 9"), button("Work"));
  expect(card()?.textContent).toBe("Conversations: 2Cannot move messages from different accounts");
  expect(["Work", "Choir"].map((name) => look(button(name)))).toEqual(["refuses", "refuses"]);
  release();
  nothingIsLeft();
  expect(removals(calls)).toEqual([]);
});

test("in all inboxes, the folders of the account of the message take it", async () => {
  const calls = await start(two());
  carry(await rowWith("Subject 9"), button("Choir"));
  expect(["Work", "Choir"].map((name) => look(button(name)))).toEqual(["refuses", "over"]);
  release();
  expect(removals(calls)).toEqual([
    {
      command: "action_move",
      args: { targets: { kind: "conversations", ids: [9], mailbox: { kind: "inboxes" } }, folderId: 21 },
    },
  ]);
});

test.each<[string, () => void]>([
  ["Escape", () => fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" })],
  ["the right button", () => move(50, { button: 2, buttons: 3 })],
  ["a menu", () => fireEvent.contextMenu(button("Work"))],
  ["a pointer that is cancelled", () => fireEvent.pointerCancel(document.body, MOUSE)],
  ["a lost capture", () => fireEvent.lostPointerCapture(document.body, MOUSE)],
  ["another window", () => fireEvent.blur(window)],
])("%s ends it without a trace", async (_, interrupt) => {
  const calls = await start();
  carry(await rowWith("Subject 2"), button("Work"));
  expect(look(button("Work"))).toBe("over");
  interrupt();
  expect(screen.queryByRole("menu")).toBeNull();
  await hasNoEffect(calls);
});

test("letting go outside of the window ends it, also if nobody could tell", async () => {
  const calls = await start();
  carry(await rowWith("Subject 2"), null);
  release({ clientX: -200 });
  await hasNoEffect(calls, false);
});

test("a button that was let go unseen ends it with the next movement", async () => {
  const calls = await start();
  carry(await rowWith("Subject 2"), button("Work"));
  move(55, { buttons: 0 });
  await hasNoEffect(calls, false);
});

test("Escape keeps what is chosen, and other keys do nothing meanwhile", async () => {
  const calls = await start();
  fireEvent.click(await rowWith("Subject 1"));
  fireEvent.click(await rowWith("Subject 3"), { ctrlKey: true });
  carry(await rowWith("Subject 4"), button("Work"));
  const list = screen.getByRole("listbox");
  for (const key of ["e", "Delete", "j", "Escape"]) {
    fireEvent.keyDown(list, { key });
  }
  nothingIsLeft();
  expect(chosen()).toEqual(["Subject 1", "Subject 3"]);
  release();
  expect(removals(calls)).toEqual([]);
});

test("new mail moves the rows, but the one that was pressed is moved", async () => {
  const mailbox = box();
  const calls = await start(mailbox);
  press(await rowWith("Subject 2"));
  const arrives = (id: number) => {
    mailbox.messages = { 10: [message(id, `Subject ${id}`), ...(mailbox.messages?.[10] ?? [])] };
    return act(() => emit(MAIL_EVENT, { ...changed, folders: [10] }));
  };
  await arrives(20);
  await rowWith("Subject 20");
  over(button("Work"));
  await arrives(21);
  await rowWith("Subject 21");
  expect(card()?.textContent).toBe("Sender 2Subject 2");
  expect(dragged()).toEqual(["Subject 2"]);
  release();
  expect(removals(calls)).toEqual([moveOf([2])]);
});

test("a row that has scrolled out of the list is still dragged", async () => {
  const calls = await start(box({ messages: { 10: many(400) } }));
  carry(await rowWith("Subject 2"), button("Work"));
  scrollList(300 * 76);
  await rowWith("Subject 301");
  expect(dragged()).toEqual([]);
  move(52);
  expect(look(button("Work"))).toBe("over");
  release();
  expect(removals(calls)).toEqual([moveOf([2])]);
});

test("what another program removes is not dragged any more", async () => {
  const mailbox = box();
  const calls = await start(mailbox);
  fireEvent.click(await rowWith("Subject 2"));
  fireEvent.click(await rowWith("Subject 3"), { ctrlKey: true });
  carry(await rowWith("Subject 3"), button("Work"));
  expect(card()?.textContent).toBe("Conversations: 2");
  const leaves = (id: number) => {
    mailbox.messages = { 10: (mailbox.messages?.[10] ?? []).filter((row) => row.id !== id) };
    return act(() => emit(MAIL_EVENT, { ...changed, folders: [10] }));
  };
  await leaves(2);
  await waitFor(() => expect(card()?.textContent).toBe("Sender 3Subject 3"));
  await leaves(3);
  await waitFor(nothingIsLeft);
  release();
  expect(removals(calls)).toEqual([]);
});

test("another list ends it", async () => {
  const mailbox = two();
  const calls = await start(mailbox);
  carry(await rowWith("Subject 2"), button("Work"));
  // A click in a notification.
  mailbox.target = { accountId: 2, messageId: 9 };
  await act(() => emit(OPEN_EVENT));
  await waitFor(() => expect(chosen()).toEqual(["Subject 9"]));
  nothingIsLeft();
  release();
  expect(removals(calls)).toEqual([]);
});

test("a window that becomes narrow has no folders, which ends it", async () => {
  const calls = await start();
  const row = await rowWith("Subject 2");
  carry(row, button("Work"));
  window.innerWidth = 820;
  fireEvent(window, new Event("resize"));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Work" })).toBeNull());
  nothingIsLeft();
  release();
  await act(() => new Promise((resolve) => setTimeout(resolve)));
  carry(row, null);
  expect(card()).toBeNull();
  release();
  expect(removals(calls)).toEqual([]);
});

test("a folder that has just come under the resting pointer takes nothing", async () => {
  const calls = await start();
  let now = performance.now();
  vi.spyOn(performance, "now").mockImplementation(() => now);
  const row = await rowWith("Subject 2");
  carry(row, button("Work"));
  // The folders move, and with them what is under the pointer.
  under = button("Acme");
  release();
  nothingIsLeft();
  expect(removals(calls)).toEqual([]);

  await act(() => new Promise((resolve) => setTimeout(resolve)));
  carry(row, button("Work"));
  under = button("Acme");
  await waitFor(() => expect(look(button("Acme"))).toBe("over"));
  now += AIM_MS;
  release();
  expect(removals(calls)).toEqual([moveOf([2], 13)]);
});

test("a folded account opens after a while, until the drag is over", async () => {
  updateSettings({ collapsedAccounts: [1, 2] });
  await start(two());
  const heading = (email: string) =>
    screen.getAllByRole("button").find((one) => one.title === email) as HTMLElement;
  const isOpen = (email: string) => heading(email).getAttribute("aria-expanded") === "true";
  const row = await rowWith("Subject 2");
  stopClock();
  carry(row, heading("b@example.com"));
  pass(OPEN_AFTER_MS);
  expect(isOpen("b@example.com")).toBe(false);
  over(heading("a@example.com"));
  pass(OPEN_AFTER_MS - 1);
  expect(isOpen("a@example.com")).toBe(false);
  pass(1);
  expect(isOpen("a@example.com")).toBe(true);
  over(button("Work"));
  expect(look(button("Work"))).toBe("over");
  fireEvent.pointerCancel(document.body, MOUSE);
  expect(isOpen("a@example.com")).toBe(false);
  // Passing over it is not enough.
  carry(row, heading("a@example.com"));
  pass(OPEN_AFTER_MS / 2);
  over(null);
  pass(OPEN_AFTER_MS);
  expect(isOpen("a@example.com")).toBe(false);
  release();
  await untilThen(nothingIsLeft);
});

test("the folder pane scrolls while the pointer is at its edge", async () => {
  await start();
  const pane = document.querySelector("[data-folder-pane] nav") as HTMLElement;
  vi.spyOn(pane, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 100, 200, 400));
  let top = 0;
  Object.defineProperty(pane, "scrollTop", { get: () => top, set: (value: number) => (top = value) });
  press(await rowWith("Subject 2"));
  move(50, { clientY: 495 });
  await waitFor(() => expect(top).toBeGreaterThan(0));
  const lowest = top;
  move(50, { clientY: 105 });
  await waitFor(() => expect(top).toBeLessThan(lowest));
  release();
});

test("fingers, other buttons, the bin and the star do not drag", async () => {
  const calls = await start();
  const row = await rowWith("Subject 2");
  under = button("Work");
  for (const [element, more] of [
    [row, { pointerType: "touch" }],
    [row, { button: 2, buttons: 2 }],
    [row.querySelector("[data-delete]") as Element, {}],
    [row.querySelector("[data-star]") as Element, {}],
  ] as const) {
    press(element, more);
    move(50, more);
    expect(card()).toBeNull();
    release(more);
  }
  expect(removals(calls)).toEqual([]);
});

test("clicks with small movements work as before", async () => {
  const calls = await start();
  const click = async (subject: string, more = {}) => {
    const row = await rowWith(subject);
    press(row, more);
    move(400 + DRAG_DISTANCE - 1);
    release({ clientX: 400 + DRAG_DISTANCE - 1 });
    fireEvent.click(row, more);
  };
  await click("Subject 1");
  expect(chosen()).toEqual(["Subject 1"]);
  await click("Subject 3", { shiftKey: true });
  expect(chosen()).toEqual(["Subject 1", "Subject 2", "Subject 3"]);
  await click("Subject 2", { ctrlKey: true });
  expect(chosen()).toEqual(["Subject 1", "Subject 3"]);
  expect(removals(calls)).toEqual([]);
});
