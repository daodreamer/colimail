// Moving folders, with the dialog and by dragging them. There is no layout here, so the tests say
// what is under the pointer.
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "./App";
import type { FolderView } from "./bindings/FolderView";
import { AIM_MS } from "./panes/MessageList";
import { MAIL_EVENT } from "./queries";
import { DRAG_DISTANCE } from "./pane-drag";
import { updateSettings } from "./settings";
import {
  account,
  type Call,
  changed,
  client,
  folder,
  type Mailbox,
  many,
  message,
  messageOptions,
  noticeArea,
  removals,
  rowWith,
  serve,
} from "./test-app";

let under: Element | null = null;
/** How far the clock is ahead. */
let ahead = 0;
const { innerWidth } = window;
const clock = performance.now.bind(performance);

beforeEach(() => {
  under = null;
  ahead = 0;
  vi.spyOn(document, "elementFromPoint").mockImplementation(() => under);
  vi.spyOn(performance, "now").mockImplementation(() => clock() + ahead);
});
afterEach(() => {
  release();
  vi.restoreAllMocks();
  window.innerWidth = innerWidth;
});

const inbox = folder(10, "INBOX", { role: "inbox" });
const folders = [
  inbox,
  folder(11, "Work"),
  folder(12, "Clients", { selectable: false }),
  folder(13, "Clients/Acme"),
  folder(14, "Work/Old"),
  folder(15, "Work/Old/2020"),
  folder(16, "Trash", { role: "trash" }),
];
const box = (change: Mailbox = {}): Mailbox => ({ folders, messages: { 10: many(3) }, ...change });

async function start(mailbox = box()): Promise<Call[]> {
  const calls = serve(mailbox);
  render(<App client={client()} />);
  await messageOptions();
  await screen.findAllByRole("button", { name: "Work" });
  return calls;
}

const MOUSE = { pointerId: 1, pointerType: "mouse", button: 0 };
const press = (element: Element, more = {}) =>
  fireEvent.pointerDown(element, { ...MOUSE, buttons: 1, clientX: 50, clientY: 300, ...more });
const move = (clientY: number, more = {}) =>
  fireEvent.pointerMove(document.body, { ...MOUSE, button: -1, buttons: 1, clientX: 50, clientY, ...more });
const release = (more = {}) =>
  fireEvent.pointerUp(document.body, { ...MOUSE, buttons: 0, clientX: 50, clientY: 400, ...more });
const button = (name: string) => screen.getByRole("button", { name });
const place = (id: number) => document.querySelector(`[data-drop="folder-${id}"]`) as HTMLElement;
const heading = (email = "a@example.com") =>
  screen.getAllByRole("button").find((one) => one.title === email) as HTMLElement;
const look = (element: Element) =>
  element.closest("[data-drop-look]")?.getAttribute("data-drop-look") ??
  element.querySelector("[data-drop-look]")?.getAttribute("data-drop-look") ??
  null;
const card = () => document.querySelector("[data-drag-card]")?.textContent ?? null;

/** Takes a folder, until it is known where it can go. */
async function take(id: number): Promise<void> {
  press(place(id).querySelector("button, span") as Element);
  move(400);
  await waitFor(() => expect(look(place(10))).not.toBeNull());
  ahead += AIM_MS;
}
async function carry(id: number, to: Element | null): Promise<void> {
  await take(id);
  under = to;
  move(400);
}

const moves = (calls: Call[]) =>
  calls.filter(({ command }) => command === "action_move_folder").map(({ args }) => args);
/** The folders with their depth, as they are shown. */
const outline = () =>
  [...document.querySelectorAll<HTMLElement>("[data-folder-pane] [data-fold-row][data-drop]")].map(
    (row) => {
      let depth = -1;
      for (let up = row.closest("ul"); up; up = up.parentElement?.closest("ul") ?? null) {
        depth += 1;
      }
      return `${"  ".repeat(depth)}${row.querySelector("span")?.textContent}`;
    },
  );
const BEFORE = ["Inbox", "Trash", "Clients", "  Acme", "Work", "  Old", "    2020"];
const AFTER = ["Inbox", "Trash", "Clients", "  Acme", "  Old", "    2020", "Work"];
const nothingIsLeft = () => {
  expect(document.querySelector("[data-drag-card]")).toBeNull();
  expect(document.querySelector("[data-drop-look]")).toBeNull();
};
const settled = () => act(() => new Promise((resolve) => setTimeout(resolve)));

async function openDialog(name: string): Promise<HTMLElement> {
  fireEvent.contextMenu(button(name));
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  return screen.findByRole("dialog", { name: `Move “${name}” to` });
}
const offered = async (dialog: HTMLElement) =>
  (await within(dialog).findAllByRole("option")).map((option) => option.textContent as string);

test.each<[string, Mailbox]>([
  ["usual ones", {}],
  ["names that are used", { folders: [...folders, folder(17, "Acme"), folder(18, "Old"), folder(19, "Clients/Work")] }],
  [
    "a server with all of them in the inbox",
    {
      isInside: true,
      folders: [
        inbox,
        folder(11, "INBOX/Work"),
        folder(13, "INBOX/Acme"),
        folder(14, "INBOX/Work/Old"),
        folder(16, "INBOX/Trash", { role: "trash", canContain: true }),
      ],
    },
  ],
])("the dialog and dragging offer the same places: %s", async (_, change) => {
  const all = change.folders ?? folders;
  await start(box(change));
  for (const { id, canChange, name, path } of all) {
    if (!canChange) {
      continue;
    }
    await take(id);
    const taking = [
      ...(look(heading()) === "accepts" ? [""] : []),
      ...all.filter((one) => look(place(one.id)) === "accepts").map((one) => one.name),
    ];
    fireEvent.keyDown(window, { key: "Escape" });
    release();
    await settled();
    fireEvent.contextMenu(place(id).querySelector("button, span") as Element);
    fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
    const dialog = await screen.findByRole("dialog", { name: `Move “${path.at(-1)}” to` });
    const options = await within(dialog).findAllByRole("option");
    // The names on the server, which are different for all.
    expect(options.map(({ title }) => title).sort(), name).toEqual(taking.sort());
    expect(options.filter(({ title }) => !title).map((one) => one.textContent)).toEqual(
      taking.includes("") ? ["Top level"] : [],
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  }
});

test("a folder is dropped with everything in it, and brought back", async () => {
  const calls = await start();
  fireEvent.click(button("2020"));
  await waitFor(() => expect(button("2020").getAttribute("aria-current")).toBe("page"));
  expect(outline()).toEqual(BEFORE);
  await take(14);
  // The folder itself, what is in it, where it is, and what takes no folders.
  expect([14, 15, 11, 16].map((id) => look(place(id)))).toEqual(Array(4).fill("refuses"));
  expect(look(button("Work"))).toBe("refuses");
  expect(card()).toBe("Old");
  under = place(12);
  move(401);
  expect([look(place(12)), card()]).toEqual(["over", "OldTo “Clients”"]);
  release();
  nothingIsLeft();
  await waitFor(() => expect(outline()).toEqual(AFTER));
  expect(button("2020").getAttribute("aria-current")).toBe("page");
  expect(heading().getAttribute("aria-expanded")).toBe("true");
  const offer = (await screen.findByText("Moved “Old” to “Clients”")).closest("[data-undo]");
  fireEvent.click(within(offer as HTMLElement).getByRole("button", { name: "Undo" }));
  await screen.findByText("Moved “Old” back");
  await waitFor(() => expect(outline()).toEqual(BEFORE));
  expect(moves(calls)).toEqual([
    { folderId: 14, parentId: 12 },
    { folderId: 14, parentId: 11 },
  ]);
  expect(removals(calls)).toEqual([]);
});

test("the heading of the account is the top, for folders but not for messages", async () => {
  const calls = await start(
    box({
      accounts: [account("up_to_date"), account("up_to_date", null, 2)],
      folders: [...folders, folder(20, "INBOX", { role: "inbox", accountId: 2 })],
    }),
  );
  press(await rowWith("Subject 2"), { clientX: 400 });
  under = heading();
  move(300);
  expect([look(heading()), card()]).toEqual([null, "Sender 2Subject 2"]);
  release();
  nothingIsLeft();
  await settled();

  await carry(14, heading("b@example.com"));
  expect([look(heading("b@example.com")), card()]).toEqual(["refuses", "Old"]);
  expect(look(button("All inboxes"))).toBe("refuses");
  under = heading();
  move(402);
  expect([look(heading()), card()]).toEqual(["over", "OldTo top level"]);
  release();
  await screen.findByText("Moved “Old” to top level");
  expect(moves(calls)).toEqual([{ folderId: 14, parentId: null }]);
  expect(removals(calls)).toEqual([]);
});

test.each<[string, () => void]>([
  ["Escape", () => fireEvent.keyDown(window, { key: "Escape" })],
  ["the right button", () => move(400, { button: 2, buttons: 3 })],
  ["a pointer that is cancelled", () => fireEvent.pointerCancel(document.body, MOUSE)],
  ["another window", () => fireEvent.blur(window)],
  ["letting go outside", () => ((under = null), release({ clientX: -200 }))],
  ["a button that was let go unseen", () => move(401, { buttons: 0 })],
])("%s ends it, and everything works as before", async (_, interrupt) => {
  const calls = await start();
  await carry(14, place(12));
  expect(look(place(12))).toBe("over");
  interrupt();
  nothingIsLeft();
  under = place(12);
  release();
  // The browser makes a click out of it.
  fireEvent.click(button("Acme"));
  expect(button("Acme").getAttribute("aria-current")).toBeNull();
  await settled();
  expect(moves(calls)).toEqual([]);
  expect(outline()).toEqual(BEFORE);
  fireEvent.click(button("Acme"));
  await waitFor(() => expect(button("Acme").getAttribute("aria-current")).toBe("page"));
});

test("the pane scrolls towards its edge, but not away from a folder that was taken there", async () => {
  await start();
  const pane = document.querySelector("[data-folder-pane] nav") as HTMLElement;
  vi.spyOn(pane, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 100, 200, 400));
  let top = 0;
  Object.defineProperty(pane, "scrollTop", { get: () => top, set: (value: number) => (top = value) });
  const frames = async () => {
    for (let count = 0; count < 5; count += 1) {
      await act(() => new Promise((resolve) => requestAnimationFrame(resolve)));
    }
  };
  press(button("Old"), { clientY: 480 });
  move(470);
  await frames();
  expect([card(), top]).toEqual(["Old", 0]);
  move(490);
  await waitFor(() => expect(top).toBeGreaterThan(0));
});

test("a click that slips onto the next folder moves nothing", async () => {
  const calls = await start();
  press(button("Old"));
  move(300 + DRAG_DISTANCE);
  await waitFor(() => expect(look(place(12))).toBe("accepts"));
  ahead -= AIM_MS;
  under = place(12);
  move(320);
  release({ clientY: 320 });
  nothingIsLeft();
  await settled();
  expect(moves(calls)).toEqual([]);
});

test("fingers, the button for the menu and special folders drag nothing", async () => {
  await start();
  for (const [element, more] of [
    [button("Old"), { pointerType: "touch" }],
    [button("Old actions"), {}],
    [button("Inbox"), {}],
    [button("Trash"), {}],
  ] as const) {
    press(element, more);
    move(400, more);
    expect(card()).toBeNull();
    release(more);
  }
});

const change = (mailbox: Mailbox, next: FolderView[]) => {
  mailbox.folders = next;
  return act(() => emit(MAIL_EVENT, { ...changed, folders: [11] }));
};

test("it is asked again where a folder can go when the folders change", async () => {
  const mailbox = box();
  const calls = await start(mailbox);
  await carry(14, place(12));
  await change(mailbox, [...folders, folder(17, "Clients/Old")]);
  await waitFor(() => expect(look(place(12))).toBe("refuses"));
  release();
  nothingIsLeft();
  expect(moves(calls)).toEqual([]);
});

test("a folder that somebody else renames is still dragged, and one that is gone is not", async () => {
  const mailbox = box();
  const calls = await start(mailbox);
  await carry(13, place(11));
  await change(
    mailbox,
    folders.map((one) => (one.id === 13 ? folder(13, "Clients/Apex") : one)),
  );
  await waitFor(() => expect(card()).toBe("ApexTo “Work”"));
  await change(
    mailbox,
    folders.filter(({ id }) => id !== 13),
  );
  await waitFor(nothingIsLeft);
  release();
  expect(moves(calls)).toEqual([]);
});

test("an old answer is refused with a reason, and nothing changes", async () => {
  const mailbox = box();
  await start(mailbox);
  await carry(14, place(12));
  // Nobody has told the page yet.
  mailbox.folders = [...folders, folder(17, "Clients/Old")];
  release();
  nothingIsLeft();
  await within(noticeArea()).findByText("Action failed: Folder already exists");
  expect(outline()).toEqual(BEFORE);
  expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
});

test("the dialog works with the keys, and says why something was refused", async () => {
  const mailbox = box();
  const calls = await start(mailbox);
  const dialog = await openDialog("Old");
  expect(await offered(dialog)).toEqual(["Top level", "Inbox", "Clients", "Clients / Acme"]);
  const field = within(dialog).getByRole("combobox");
  expect(document.activeElement).toBe(field);
  fireEvent.change(field, { target: { value: "xyz" } });
  within(dialog).getByText("Folder not found");
  fireEvent.change(field, { target: { value: "cli" } });
  fireEvent.keyDown(field, { key: "ArrowDown" });
  fireEvent.keyDown(field, { key: "ArrowUp" });
  mailbox.folders = [...folders, folder(17, "Clients/Old")];
  fireEvent.keyDown(field, { key: "Enter" });
  await within(dialog).findByText("Folder already exists");
  mailbox.folders = folders;
  fireEvent.keyDown(field, { key: "Enter" });
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(outline()).toEqual(AFTER));
  await screen.findByText("Moved “Old” to “Clients”");
  expect(moves(calls)).toEqual(Array(2).fill({ folderId: 14, parentId: 12 }));
});

// On Macs, a click gives the focus to the pane and not to the button.
const clickOnMac = (element: Element, type: "click" | "contextMenu") => {
  (element.closest("[data-pane]") as HTMLElement).focus();
  fireEvent[type](element);
};

test.each<[string, string, () => void]>([
  ["a right click", "Old", () => clickOnMac(button("Old"), "contextMenu")],
  ["the button for the menu", "Old", () => clickOnMac(button("Old actions"), "click")],
  [
    "the button for the menu with the keys",
    "Old",
    () => {
      button("Old actions").focus();
      fireEvent.click(button("Old actions"));
    },
  ],
  [
    "a right click on a folder that only holds others",
    "Clients",
    () => clickOnMac(place(12).querySelector("span") as Element, "contextMenu"),
  ],
])("the focus is on the folder after it was moved with %s", async (_, name, openMenu) => {
  await start();
  const id = name === "Old" ? 14 : 12;
  const before = place(id);
  openMenu();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Move to…" }));
  const dialog = await screen.findByRole("dialog", { name: `Move “${name}” to` });
  const field = within(dialog).getByRole("combobox");
  fireEvent.change(field, { target: { value: name === "Old" ? "clients" : "work" } });
  await within(dialog).findAllByRole("option");
  fireEvent.keyDown(field, { key: "Enter" });
  await screen.findByText(name === "Old" ? "Moved “Old” to “Clients”" : "Moved “Clients” to “Work”");
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  await waitFor(() => expect(before.isConnected).toBe(false));
  const row = place(id).querySelector("button");
  expect(row).not.toBeNull();
  await waitFor(() => expect(document.activeElement).toBe(row));
});

test("the focus is on the folder again if nothing was chosen for it", async () => {
  await start();
  clickOnMac(button("Old"), "contextMenu");
  fireEvent.keyDown(await screen.findByRole("menu"), { key: "Escape" });
  await waitFor(() => expect(document.activeElement).toBe(button("Old")));
  clickOnMac(button("Old"), "contextMenu");
  // Not a dialog with a field: here, that gets the focus before the menu has returned it.
  fireEvent.click(await screen.findByRole("menuitem", { name: /^Delete/ }));
  const dialog = await screen.findByRole("dialog");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(document.activeElement).toBe(button("Old"));
});

// WebKit selects the word under a right click.
test("the names in the folder pane cannot be selected", async () => {
  await start();
  const names = [heading(), ...folders.map(({ id }) => place(id))].map(
    (row) => row.querySelector("span") as Element,
  );
  expect(names.filter((name) => !name.closest(".select-none"))).toEqual([]);
});

test("the dialog says so if there is no other place, or if the folder is gone", async () => {
  const mailbox = box({ isInside: true, folders: [inbox, folder(11, "INBOX/Work")] });
  await start(mailbox);
  const dialog = await openDialog("Work");
  await within(dialog).findByText("Nowhere to move");
  await change(mailbox, [inbox]);
  await within(dialog).findByText("Folder not found");
  expect(within(dialog).queryByRole("option")).toBeNull();
});

test("a folder that cannot return is not offered to", async () => {
  const mailbox = box({ folders: [inbox, folder(11, "Work")] });
  const calls = await start(mailbox);
  await carry(11, place(10));
  // From then on, everything is in the inbox, so there is no way out of it.
  mailbox.isInside = true;
  release();
  await screen.findByText("Moved “Work” to “Inbox”");
  expect(screen.queryByRole("button", { name: "Undo" })).toBeNull();
  fireEvent.keyDown(window, { key: "z" });
  await screen.findByText("Nothing to undo");
  expect(moves(calls)).toHaveLength(1);
});

test("what the server has refused needs no undoing", async () => {
  const mailbox = box();
  const calls = await start(mailbox);
  await carry(14, place(12));
  release();
  await waitFor(() => expect(outline()).toEqual(AFTER));
  await screen.findByText("Moved “Old” to “Clients”");
  await change(mailbox, folders);
  await waitFor(() => expect(outline()).toEqual(BEFORE));
  await waitFor(() => expect(screen.queryByText("Moved “Old” to “Clients”")).toBeNull());
  fireEvent.keyDown(window, { key: "z" });
  await screen.findByText("Nothing to undo");
  expect(moves(calls)).toHaveLength(1);
});

test("messages and folders are brought back in the order of what was done last", async () => {
  let steps = 0;
  const undoable = () => (steps > 0 ? ({ id: steps, kind: "move", messages: 1 } as const) : null);
  const undo = () => {
    steps -= 1;
    return { messages: [2], count: 1, left: 0 } as never;
  };
  const calls = await start(box({ undoable, undo }));
  const mail = async (subject: string) => {
    press(await rowWith(subject), { clientX: 400 });
    under = button("Work");
    move(400);
    steps += 1;
    release();
    await screen.findByText("Moved: 1");
    await settled();
  };
  await mail("Subject 2");
  await carry(14, place(12));
  release();
  await screen.findByText("Moved “Old” to “Clients”");
  await settled();
  await mail("Subject 3");
  const back = () =>
    calls
      .filter(({ command }) => /^action_(undo|move_folder)$/.test(command))
      .map(({ command }) => command)
      .slice(1);
  for (const count of [1, 2, 3]) {
    fireEvent.keyDown(window, { key: "z" });
    await waitFor(() => expect(back()).toHaveLength(count));
    await settled();
  }
  expect(back()).toEqual(["action_undo", "action_move_folder", "action_undo"]);
});

test("in a narrow window, folders are dragged in the drawer, which stays open", async () => {
  window.innerWidth = 820;
  const calls = serve(box());
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.click(button("Accounts and folders"));
  await screen.findByRole("button", { name: "Old" });
  await carry(14, place(12));
  fireEvent.keyDown(window, { key: "Escape" });
  nothingIsLeft();
  release();
  await settled();
  expect(button("Old").closest("[inert]")).toBeNull();
  await carry(14, place(12));
  release();
  await screen.findByText("Moved “Old” to “Clients”");
  expect(moves(calls)).toEqual([{ folderId: 14, parentId: 12 }]);
  // Another width replaces the folders, which ends it.
  await carry(13, place(11));
  window.innerWidth = innerWidth;
  fireEvent(window, new Event("resize"));
  await waitFor(nothingIsLeft);
  release();
  expect(moves(calls)).toHaveLength(1);
});

test("what is open and folded stays when a folder moves", async () => {
  updateSettings({ collapsedAccounts: [2] });
  await start(
    box({
      accounts: [account("up_to_date"), account("up_to_date", null, 2)],
      folders: [...folders, folder(20, "INBOX", { role: "inbox", accountId: 2 })],
      messages: { 10: many(3), 14: [message(7, "Subject 7")] },
    }),
  );
  fireEvent.click(button("Old"));
  await rowWith("Subject 7");
  await carry(14, place(12));
  release();
  await waitFor(() => expect(button("Old").closest("li li")).toBeTruthy());
  await rowWith("Subject 7");
  expect(button("Old").getAttribute("aria-current")).toBe("page");
  expect([heading(), heading("b@example.com")].map((one) => one.ariaExpanded ?? one.getAttribute("aria-expanded"))).toEqual(["true", "false"]);
});
