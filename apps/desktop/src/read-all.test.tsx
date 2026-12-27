// Marking everything in a folder or in all inboxes as read, from the menu of the folder pane.
import { clearMocks } from "@tauri-apps/api/mocks";
import { cleanup, configure, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { FolderView } from "./bindings/FolderView";
import { reloadSettings, updateSettings } from "./settings";
import { account, comes, folder, many, message, options, settle, show, world, type World } from "./test-world";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

const { innerWidth } = window;

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
  window.innerWidth = innerWidth;
});

const unread = (from: number, count: number) =>
  many(from, count).map((row) => ({ ...row, seen: false }));
const ALL = "Mark all as read…";
const item = () => screen.getByRole("menuitem", { name: ALL });
const entry = (name: string) =>
  within(screen.getByRole("navigation", { name: "Accounts and folders" })).getByRole("button", {
    name: new RegExp(`^${name}(?! actions)`),
  });
const menuOf = async (name: string) => {
  await waitFor(() => entry(name));
  fireEvent.contextMenu(entry(name));
  return screen.getByRole("menu", { name: `${name} actions` });
};
const dialog = () => screen.findByRole("dialog");
const confirm = (inside: HTMLElement) =>
  within(inside).getByRole<HTMLButtonElement>("button", { name: "Mark as read" });
const isGone = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
const unreadRows = () => options().filter((row) => row.textContent?.includes("Unread"));

/** Sets the numbers as Rust counts them, and tells the page. */
async function count(mail: World, ...changed: number[]): Promise<void> {
  mail.state.folders = mail.state.folders.map((view) => ({
    ...view,
    unread: (mail.state.lists[view.id] ?? []).filter(({ seen }) => !seen).length,
  }));
  await mail.change(changed.length > 0 ? changed : mail.state.folders.map(({ id }) => id));
  await settle(mail);
}

test("a folder is read after a question with the number, but not what has come since", async () => {
  const mail = world({ 10: unread(1, 3), 11: unread(20, 1234) });
  show();
  await comes(1);
  await count(mail);
  await menuOf("Work");
  // The first one has the focus, so that the keyboard is enough.
  expect(document.activeElement).toBe(item());
  fireEvent.click(item());
  const asked = await dialog();
  expect(asked.getAttribute("aria-label") ?? asked.textContent).toContain("Mark all in “Work” as read?");
  await within(asked).findByText("Unread messages: 1,234, cannot be undone");
  // Enter alone must not do it.
  expect(document.activeElement).toBe(within(asked).getByRole("button", { name: "Cancel" }));
  expect(mail.of("action_read_all")).toEqual([]);

  mail.state.lists[11]?.unshift(message(2000, { seen: false }));
  await count(mail, 11);
  expect(within(asked).getByText("Unread messages: 1,234, cannot be undone")).toBeTruthy();
  expect(mail.of("query_read_all")).toHaveLength(1);
  fireEvent.click(confirm(asked));
  await isGone();
  await count(mail);
  expect(mail.of("action_read_all")).toHaveLength(1);
  expect(mail.of("query_read_all").map(({ args }) => args.mailbox)).toEqual([{ kind: "folder", id: 11 }]);
  // No IDs go through the page.
  expect(mail.of("query_message_ids").concat(mail.of("action_mark"))).toEqual([]);
  expect(entry("Work").textContent).toContain("1 unread");
  expect(entry("Inbox").textContent).toContain("3 unread");
});

test("all inboxes together have a menu as well, and the list follows", async () => {
  const mail = world({ 10: unread(1, 2), 11: unread(5, 1), 20: unread(8, 2) });
  mail.state.accounts = [account(1), account(2)];
  mail.state.folders.push(folder(20, "INBOX", { role: "inbox", accountId: 2 }));
  show();
  await comes(8);
  await count(mail);
  expect(unreadRows()).toHaveLength(4);
  expect((await menuOf("All inboxes")).textContent).toBe(ALL);
  fireEvent.click(item());
  const asked = await dialog();
  await within(asked).findByText("Unread messages: 4, cannot be undone");
  fireEvent.click(confirm(asked));
  await isGone();
  await count(mail);
  expect(unreadRows()).toHaveLength(0);
  expect(entry("Work").textContent).toContain("1 unread");
  await menuOf("All inboxes");
  expect(item()).toHaveProperty("disabled", true);
});

test("with several accounts, the question says which one it is about", async () => {
  const mail = world({ 10: unread(1, 1), 20: unread(8, 2) });
  mail.state.accounts = [account(1), account(2)];
  mail.state.folders.push(folder(20, "INBOX", { role: "inbox", accountId: 2 }));
  show();
  await comes(8);
  await count(mail);
  const second = document.querySelector("[data-folder-id='20']") as Element;
  fireEvent.contextMenu(second);
  fireEvent.click(item());
  expect(within(await dialog()).getByText("b@example.com")).toBeTruthy();
});

test.each<[string, string, Partial<FolderView>]>([
  ["Inbox", "INBOX", { role: "inbox", canChange: false }],
  ["Trash", "Trash", { role: "trash", canChange: false, canContain: false }],
  ["Junk", "Junk", { role: "junk", canChange: false, canContain: false }],
  ["Drafts", "Drafts", { role: "drafts", canChange: false, canContain: false }],
  ["Work", "Work", {}],
])("%s has it, and it is grey when nothing is unread", async (shown, name, change) => {
  const mail = world({ 10: [], 11: unread(1, 2) });
  const first = name === "INBOX" ? [] : [folder(10, "INBOX", { role: "inbox" })];
  mail.state.folders = [...first, folder(11, name, change)];
  show();
  await waitFor(() => entry(shown));
  await settle(mail);
  const menu = await menuOf(shown);
  expect(item()).toHaveProperty("disabled", true);
  // Also if there is nothing else in the menu, the keys work.
  expect(menu.contains(document.activeElement)).toBe(true);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();

  await count(mail);
  await menuOf(shown);
  expect(item()).toHaveProperty("disabled", false);
  // Somebody else reads them while the menu is open.
  item().focus();
  mail.state.lists[11] = many(1, 2);
  await count(mail);
  expect(item()).toHaveProperty("disabled", true);
  expect(document.activeElement).not.toBe(item());
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
});

test("a folder that cannot be opened does not have it", async () => {
  const mail = world({ 10: [] });
  mail.state.folders = [
    folder(10, "INBOX", { role: "inbox" }),
    folder(11, "Top", { selectable: false, canChange: false }),
    folder(12, "Top/Inner", { path: ["Top", "Inner"] }),
  ];
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Top actions" }));
  expect(screen.getAllByRole("menuitem").map(({ textContent }) => textContent)).toEqual([
    "New folder inside…",
  ]);
  expect(within(screen.getByRole("menu")).queryByRole("separator")).toBeNull();
});

test("the question notices that everything was read, or that the folder is gone", async () => {
  const mail = world({ 10: unread(1, 1), 11: unread(5, 3) });
  show();
  await comes(1);
  await count(mail);
  await menuOf("Work");
  fireEvent.click(item());
  const asked = await dialog();
  await within(asked).findByText("Unread messages: 3, cannot be undone");
  expect(confirm(asked).disabled).toBe(false);
  mail.state.lists[11] = many(5, 3);
  await count(mail, 11);
  expect(within(asked).getByText("No unread messages")).toBeTruthy();
  expect(confirm(asked).disabled).toBe(true);
  mail.state.folders = mail.state.folders.filter(({ id }) => id !== 11);
  await count(mail, 11);
  expect(within(asked).getByRole("alert").textContent).toBe("Folder not found");
  expect(confirm(asked).disabled).toBe(true);
  fireEvent.click(within(asked).getByRole("button", { name: "Cancel" }));
  await isGone();
  expect(mail.of("action_read_all")).toEqual([]);
});

test("what does not work is said, and can be tried again", async () => {
  const mail = world({ 10: unread(1, 2) });
  let isBroken = true;
  mail.state.before = ({ command }) => {
    if (command === "action_read_all" && isBroken) {
      throw { code: "store_failed" };
    }
  };
  show();
  await comes(1);
  await count(mail);
  await menuOf("Inbox");
  fireEvent.click(item());
  const asked = await dialog();
  await within(asked).findByText(/^Unread messages: 2/);
  confirm(asked).focus();
  fireEvent.click(confirm(asked));
  await within(asked).findByRole("alert");
  isBroken = false;
  fireEvent.click(confirm(asked));
  await isGone();
  await count(mail);
  expect(unreadRows()).toHaveLength(0);
});

test("it is in the drawer of a narrow window, and in Chinese", async () => {
  updateSettings({ language: "zh" });
  window.innerWidth = 820;
  const mail = world({ 10: unread(1, 2) });
  show();
  await screen.findByText("Mail 1");
  await count(mail);
  fireEvent.click(screen.getByRole("button", { name: "账户和文件夹" }));
  const pane = await screen.findByRole("navigation", { name: "账户和文件夹" });
  fireEvent.contextMenu(within(pane).getByRole("button", { name: /^收件箱/ }));
  fireEvent.click(screen.getByRole("menuitem", { name: "全部标为已读…" }));
  const asked = await screen.findByRole("dialog", { name: "将“收件箱”全部标为已读？" });
  await within(asked).findByText("2 封未读邮件，无法撤销");
  fireEvent.click(within(asked).getByRole("button", { name: "标为已读" }));
  await waitFor(() => expect(mail.of("action_read_all")).toHaveLength(1));
});
