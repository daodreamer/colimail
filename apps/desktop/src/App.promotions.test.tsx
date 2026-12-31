// Promotions, which are kept apart from the rest of the inbox.
import { emit } from "@tauri-apps/api/event";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "./App";
import type { PromotionReason } from "./bindings/PromotionReason";
import { OPEN_EVENT } from "./mail-target";
import { MAIL_EVENT } from "./queries";
import { getSettings, updateSettings } from "./settings";
import {
  alone,
  type Call,
  changed,
  chosen,
  client,
  folder,
  inbox10,
  type Mailbox,
  many,
  message,
  noticeArea,
  removals,
  rowWith,
  scrollList,
  searchNow,
  serve,
  twoAccounts,
} from "./test-app";

const { innerWidth } = window;
let under: Element | null = null;
beforeEach(() => {
  under = null;
  // Most tests are about something else.
  updateSettings({ knowsPromotions: true });
  vi.spyOn(document, "elementFromPoint").mockImplementation(() => under);
});
afterEach(() => {
  vi.restoreAllMocks();
  window.innerWidth = innerWidth;
});

const why = (reason: PromotionReason = "content", sender = "shop@example.com") => ({ reason, sender });
const folders = [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work"), folder(12, "INBOX/Deep")];
const single = (change: Mailbox = {}): Mailbox => ({
  folders,
  messages: { 10: many(4, (index) => ({ seen: index !== 1 })), 11: [message(9, "Subject 9")] },
  promotions: { 2: why(), 4: why() },
  ...change,
});
const several = (change: Mailbox = {}): Mailbox => ({
  ...twoAccounts,
  messages: {
    10: [message(1, "Subject 1"), message(3, "Subject 3")],
    20: [message(2, "Subject 2", { accountId: 2 }), message(4, "Subject 4", { accountId: 2 })],
    21: [message(5, "Subject 5", { accountId: 2 })],
  },
  promotions: { 3: why(), 4: why() },
  ...change,
});

async function start(mailbox: Mailbox): Promise<Call[]> {
  const calls = serve(mailbox);
  render(<App client={client()} />);
  await screen.findByRole("button", { name: window.innerWidth < 1000 ? /^Inbox|^All inboxes/ : /^Work(?! actions)/ });
  return calls;
}
const pane = () => within(screen.getByRole("navigation", { name: "Accounts and folders" }));
const names = () =>
  pane()
    .getAllByRole("button")
    .filter((one) => one.closest("[data-drop]") && one.getAttribute("aria-haspopup") === null)
    .map((one) => one.textContent);
const entry = () => pane().findByRole("button", { name: /^Promotions(?! actions)/ });
const noEntry = () => pane().queryByRole("button", { name: /^Promotions/ });
const subjects = () =>
  within(screen.getByRole("listbox"))
    .getAllByRole("option")
    .map((row) => /(Subject|Part) \d+/.exec(row.textContent ?? "")?.[0]);
const shows = (...expected: string[]) => waitFor(() => expect(subjects()).toEqual(expected));
const choose = async (subject: string, item: string) => {
  fireEvent.contextMenu(await rowWith(subject), { clientX: 5, clientY: 5 });
  fireEvent.click(await screen.findByRole("menuitem", { name: item }));
};
const sorted = (calls: Call[]) =>
  calls.filter(({ command }) => command === "action_sort").map(({ args }) => args);
const told = () => document.querySelector("[data-undo]")?.textContent;

test("with one account they are below its inbox, and in no other list", async () => {
  await start(single());
  expect(await entry()).toBeTruthy();
  expect(names()).toEqual(["Inbox", "Deep", "Promotions11 unread", "Work"]);
  await shows("Subject 1", "Subject 3");
  fireEvent.click(await entry());
  await shows("Subject 2", "Subject 4");
  expect((await entry()).getAttribute("aria-current")).toBe("page");
});

test("with several accounts there is one place for all of them, below the inboxes", async () => {
  await start(several());
  await entry();
  expect(names().slice(0, 2)).toEqual(["All inboxes55 unread", "Promotions"]);
  expect(names().filter((name) => name === "Promotions")).toHaveLength(1);
  fireEvent.click(await entry());
  await shows("Subject 3", "Subject 4");
  // As in the other list with several accounts.
  expect((await rowWith("Subject 3")).querySelector("[title='a@example.com']")).toBeTruthy();
});

test("without any there is no place for them, unless it is open", async () => {
  const calls = await start(single({ promotions: { 2: why() } }));
  fireEvent.click(await entry());
  await shows("Subject 2");
  await choose("Subject 2", "Move to inbox");
  await screen.findByText("No messages");
  expect(await entry()).toBeTruthy();
  expect(sorted(calls)).toEqual([
    {
      targets: { kind: "conversations", ids: [2], mailbox: { kind: "promotions" } },
      isPromotion: false,
    },
  ]);
  fireEvent.click(pane().getByRole("button", { name: "Inbox" }));
  await waitFor(() => expect(noEntry()).toBeNull());
  await shows("Subject 1", "Subject 2", "Subject 3", "Subject 4");
});

test.each([
  ["one account", single, ["Subject 1", "Subject 2", "Subject 3", "Subject 4"]],
  ["several accounts", several, ["Subject 1", "Subject 2", "Subject 3", "Subject 4"]],
])("turning it off while they are open shows the inbox, with %s", async (_, mailbox, all) => {
  await start(mailbox());
  fireEvent.click(await entry());
  await waitFor(() => expect(subjects()).toHaveLength(2));
  const turn = async () => {
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    const dialog = within(await screen.findByRole("dialog", { name: "Settings" }));
    fireEvent.click(await dialog.findByRole("switch", { name: "Sort promotions automatically" }));
    fireEvent.click(dialog.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  };
  await turn();
  await shows(...all);
  expect(noEntry()).toBeNull();
  expect(chosen()).toEqual([]);
  await turn();
  await waitFor(() => expect(subjects()).toHaveLength(2));
  expect(await entry()).toBeTruthy();
});

test("a narrow window has a button for them", async () => {
  window.innerWidth = 820;
  await start(single());
  const button = await screen.findByRole("button", { name: "Promotions, 1 unread" });
  fireEvent.click(button);
  await shows("Subject 2", "Subject 4");
  expect(button.getAttribute("aria-current")).toBe("page");
  const rest = screen.getByRole("button", { name: "Accounts and folders" });
  expect(rest.getAttribute("aria-current")).toBeNull();
});

test("moving a message there says what follows it and what does not, and can be undone", async () => {
  let isSorted = false;
  await start(
    single({
      sort: () => {
        isSorted = true;
        return ["shop@example.com"];
      },
      undoable: () => (isSorted ? { id: 5, kind: "promotion", messages: 1 } : null),
      undo: () => ({ count: 1, messages: [1], left: 0 }),
    }),
  );
  await choose("Subject 1", "Move to Promotions");
  await shows("Subject 3");
  await waitFor(() =>
    expect(told()).toContain(
      "Moved to Promotions: 1Advertising from shop@example.com will go to Promotions too, but bills, shipping notices and mail with attachments stay in the inbox",
    ),
  );
  fireEvent.click(screen.getByRole("button", { name: "Undo" }));
  await shows("Subject 1", "Subject 3");
});

test.each([
  [[], "Moved to inbox: 1Undo"],
  [["a@example.com"], "Moved to inbox: 1Mail from a@example.com will stay in the inboxUndo"],
  [["a@example.com", "b@example.com"], "Moved to inbox: 1Their mail will stay in the inboxUndo"],
])("moving one back names its sender only if there is one: %j", async (senders, text) => {
  let isSorted = false;
  await start(
    single({
      sort: () => {
        isSorted = true;
        return senders;
      },
      undoable: () => (isSorted ? { id: 5, kind: "not_promotion", messages: 1 } : null),
    }),
  );
  fireEvent.click(await entry());
  await choose("Subject 2", "Move to inbox");
  await waitFor(() => expect(told()).toBe(text));
});

test("without conversations, all of one goes, and what is opened next is not of it", async () => {
  updateSettings({ conversations: false });
  const part = (id: number) => message(id, `Part ${id}`, { threadId: 7 });
  const calls = await start(
    single({ messages: { 10: [part(1), part(2), message(3, "Subject 3")] }, promotions: {} }),
  );
  fireEvent.click(await rowWith("Part 1"));
  await screen.findByText("Text of 1");
  await choose("Part 1", "Move to Promotions");
  await waitFor(() => expect(chosen()).toEqual(["Subject 3"]));
  await shows("Subject 3");
  expect(chosen()).toEqual(["Subject 3"]);
  expect(sorted(calls)).toEqual([{ targets: alone(1), isPromotion: true }]);
  // The other one was never opened.
  expect(calls.filter(({ command, args }) => command === "query_message" && (args as { messageId: number }).messageId === 2)).toEqual([]);
});

test("other folders have nothing about them in the menu", async () => {
  await start(single());
  fireEvent.click(await pane().findByRole("button", { name: "Work" }));
  fireEvent.contextMenu(await rowWith("Subject 9"), { clientX: 5, clientY: 5 });
  await screen.findByRole("menu");
  expect(screen.queryByRole("menuitem", { name: /Promotions|Move to inbox/ })).toBeNull();
});

test("moving them to their own inbox with the dialog takes them out", async () => {
  const calls = await start(single());
  fireEvent.click(await entry());
  await choose("Subject 2", "Move to…");
  const dialog = within(await screen.findByRole("dialog"));
  fireEvent.click(await dialog.findByRole("option", { name: "Inbox" }));
  await shows("Subject 4");
  expect(sorted(calls)).toHaveLength(1);
  expect(removals(calls)).toEqual([]);
});

test("a search says that a message is among them, and can take it out", async () => {
  const found = [
    message(2, "Subject 2", { folders: [10], isPromotion: true }),
    message(1, "Subject 1", { folders: [10] }),
    message(9, "Subject 9", { folders: [11] }),
  ];
  const calls = await start(single({ search: () => found }));
  await rowWith("Subject 1");
  searchNow("subject");
  const place = async (subject: string) =>
    (await rowWith(subject)).querySelector("[data-folder]")?.getAttribute("title");
  await screen.findByText("Found: 3");
  await waitFor(async () => expect(await place("Subject 2")).toBe("Promotions"));
  expect(await place("Subject 1")).toBe("Inbox");
  const items = async (subject: string) => {
    fireEvent.contextMenu(await rowWith(subject), { clientX: 5, clientY: 5 });
    const menu = await screen.findByRole("menu");
    const labels = within(menu).getAllByRole("menuitem").map((item) => item.textContent);
    fireEvent.keyDown(menu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    return labels.filter((label) => /Promotions|to inbox/.test(label ?? ""));
  };
  expect(await items("Subject 1")).toEqual(["Move to Promotions"]);
  expect(await items("Subject 9")).toEqual([]);
  await choose("Subject 2", "Move to inbox");
  expect(sorted(calls)).toEqual([
    { targets: { kind: "messages", ids: [2], mailbox: null }, isPromotion: false },
  ]);
});

const MOUSE = { pointerId: 1, pointerType: "mouse", button: 0 };
const carry = (row: Element, to: Element) => {
  fireEvent.pointerDown(row, { ...MOUSE, buttons: 1, clientX: 400, clientY: 300 });
  under = to;
  fireEvent.pointerMove(document.body, { ...MOUSE, button: -1, buttons: 1, clientX: 50, clientY: 300 });
};
const drop = () => fireEvent.pointerUp(document.body, { ...MOUSE, buttons: 0, clientX: 50, clientY: 300 });
const look = (element: Element) => element.getAttribute("data-drop-look");

test("dropping messages of several accounts there is the same as the menu", async () => {
  const calls = await start(several());
  fireEvent.click(await rowWith("Subject 1"));
  fireEvent.click(await rowWith("Subject 2"), { ctrlKey: true });
  carry(await rowWith("Subject 2"), pane().getByRole("button", { name: /^Work(?! actions)/ }));
  const card = () => document.querySelector("[data-drag-card]")?.textContent;
  expect(look(pane().getByRole("button", { name: /^Work(?! actions)/ }))).toBe("refuses");
  expect(card()).toContain("different accounts");
  drop();
  expect(removals(calls)).toEqual([]);
  await act(() => new Promise((resolve) => setTimeout(resolve)));
  carry(await rowWith("Subject 2"), await entry());
  expect(look(await entry())).toBe("over");
  expect([...document.querySelectorAll("[data-drag-card]")].at(-1)?.textContent).toBe("Conversations: 2");
  drop();
  expect(sorted(calls)).toEqual([
    { targets: { kind: "conversations", ids: [1, 2], mailbox: { kind: "inboxes" } }, isPromotion: true },
  ]);
  expect(removals(calls)).toEqual([]);
});

test("they can be dropped on all inboxes, on their own, and in folders", async () => {
  const calls = await start(several());
  fireEvent.click(await entry());
  await shows("Subject 3", "Subject 4");
  const [own, other] = pane().getAllByRole("button", { name: /^Inbox(?! actions)/ }) as [HTMLElement, HTMLElement];
  const all = pane().getByRole("button", { name: /^All inboxes(?! actions)/ });
  carry(await rowWith("Subject 4"), all);
  expect([all, own, other, await entry()].map(look)).toEqual(["over", "refuses", "accepts", "refuses"]);
  expect(look(pane().getByRole("button", { name: /^Work(?! actions)/ }))).toBe("accepts");
  drop();
  await shows("Subject 3");
  await act(() => new Promise((resolve) => setTimeout(resolve)));
  carry(await rowWith("Subject 3"), own);
  drop();
  await screen.findByText("No messages");
  expect(sorted(calls)).toEqual(
    [4, 3].map((id) => ({
      targets: { kind: "conversations", ids: [id], mailbox: { kind: "promotions" } },
      isPromotion: false,
    })),
  );
  expect(removals(calls)).toEqual([]);
});

test("what is in another folder cannot be dropped there", async () => {
  const calls = await start(single());
  fireEvent.click(await pane().findByRole("button", { name: "Work" }));
  carry(await rowWith("Subject 9"), await entry());
  expect(look(await entry())).toBe("refuses");
  drop();
  expect(sorted(calls)).toEqual([]);
});

test.each([
  ["content", "In Promotions because it is advertising"],
  ["chosen", "Moved to Promotions by hand"],
  ["sender", "Advertising from shop@example.com goes to Promotions"],
  ["learned", "Mail from shop@example.com was often deleted without reading"],
] as const)("the message says why it is there: %s", async (reason, text) => {
  const calls = await start(single({ promotions: { 2: why(reason), 4: why() } }));
  fireEvent.click(await rowWith("Subject 1"));
  await screen.findByText("Text of 1");
  expect(screen.queryByRole("button", { name: "Move to inbox" })).toBeNull();
  fireEvent.click(await entry());
  fireEvent.click(await rowWith("Subject 2"));
  await screen.findByText(text);
  fireEvent.click(screen.getByRole("button", { name: "Move to inbox" }));
  await shows("Subject 4");
  expect(chosen()).toEqual(["Subject 4"]);
  expect(sorted(calls)).toHaveLength(1);
});

test.each([true, false])(
  "a message that is sorted out while it is read stays, and can be brought back (conversations: %s)",
  async (conversations) => {
    updateSettings({ conversations });
    // The page is only told of what is sorted by the changes that Rust makes.
    const mailbox = single({ promotions: {} });
    const calls = await start(mailbox);
    fireEvent.click(await rowWith("Subject 2"));
    await screen.findByText("Text of 2");
    const { invoke } = await import("@tauri-apps/api/core");
    await act(() =>
      invoke("action_sort", { targets: { kind: "messages", ids: [2], mailbox: null }, isPromotion: true }),
    );
    await shows("Subject 1", "Subject 3", "Subject 4");
    expect(screen.getByText("Text of 2")).toBeTruthy();
    await screen.findByText("No longer in this list");
    expect(chosen()).toEqual([]);
    fireEvent.click(await screen.findByRole("button", { name: "Move to inbox" }));
    await waitFor(() => expect(chosen()).toEqual(["Subject 2"]));
    expect(sorted(calls).at(-1)).toEqual({ targets: alone(2, inbox10), isPromotion: false });
  },
);

test("they are announced once, also after a restart", async () => {
  updateSettings({ knowsPromotions: false });
  const text = "Marketing mail is now kept in Promotions";
  const mailbox = single({ promotions: {} });
  await start(mailbox);
  await shows("Subject 1", "Subject 2", "Subject 3", "Subject 4");
  expect(screen.queryByText(text)).toBeNull();
  expect(getSettings().knowsPromotions).toBe(false);
  cleanup();
  await start(single());
  expect(within(noticeArea()).getByText(await screen.findByText(text).then(() => text))).toBeTruthy();
  fireEvent.click(within(noticeArea()).getByRole("button", { name: "Show" }));
  await shows("Subject 2", "Subject 4");
  expect(screen.queryByText(text)).toBeNull();
  cleanup();
  await start(single());
  await entry();
  expect(screen.queryByText(text)).toBeNull();
});

test("whoever has moved one there is not told where they are", async () => {
  updateSettings({ knowsPromotions: false });
  await start(single({ promotions: {} }));
  await choose("Subject 1", "Move to Promotions");
  await entry();
  expect(screen.queryByText("Marketing mail is now kept in Promotions")).toBeNull();
});

test("a notification opens a message that was sorted out meanwhile", async () => {
  const mailbox = several();
  await start(mailbox);
  await rowWith("Subject 1");
  mailbox.target = { accountId: 2, messageId: 4 };
  await act(() => emit(OPEN_EVENT));
  await waitFor(() => expect(chosen()).toEqual(["Subject 4"]));
  expect((await entry()).getAttribute("aria-current")).toBe("page");
  mailbox.target = { accountId: 2, messageId: 2 };
  await act(() => emit(OPEN_EVENT));
  await waitFor(() => expect(chosen()).toEqual(["Subject 2"]));
  expect((await entry()).getAttribute("aria-current")).toBeNull();
});

test("marking all of them as read is about nothing else", async () => {
  const calls = await start(single());
  fireEvent.contextMenu(await entry());
  fireEvent.click(await screen.findByRole("menuitem", { name: "Mark all as read…" }));
  await screen.findByRole("dialog", { name: /Promotions/ });
  await waitFor(() =>
    expect(calls.find(({ command }) => command === "query_read_all")?.args).toEqual({
      mailbox: { kind: "promotions" },
    }),
  );
});

test("the visible rows stay where they are when many above them are sorted out", async () => {
  const mailbox = single({ messages: { 10: many(1000) }, promotions: {} });
  await start(mailbox);
  await rowWith("Subject 1");
  scrollList(500 * 76 + 10);
  const first = await rowWith("Subject 501");
  const top = () => screen.getByRole("listbox").scrollTop;
  expect(first).toBeTruthy();
  const leave = async (isLeft: (id: number) => boolean) => {
    mailbox.messages = { 10: (mailbox.messages?.[10] ?? []).filter(({ id }) => isLeft(id)) };
    await act(() => emit(MAIL_EVENT, { ...changed, folders: [10] }));
  };
  // Then the rows are on another page.
  await leave((id) => id > 300);
  await waitFor(() => expect(top()).toBe(200 * 76 + 10));
  await rowWith("Subject 501");
  // The next ones take the place of the first visible one, as when it is deleted.
  await leave((id) => id !== 501 && id > 310);
  await waitFor(() => expect(top()).toBe(190 * 76 + 10));
  // Those that were seen at first still count, and the list has become much shorter.
  await leave((id) => id > 500);
  await waitFor(() => expect(top()).toBe(10));
});
