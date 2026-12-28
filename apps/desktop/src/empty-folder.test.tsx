// Emptying the trash and the junk folder from the menu of the folder pane.
import { clearMocks } from "@tauri-apps/api/mocks";
import { cleanup, configure, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { reloadSettings, updateSettings } from "./settings";
import {
  account,
  chosen,
  comes,
  folder,
  isEmpty,
  many,
  message,
  open,
  options,
  read,
  settle,
  show,
  world,
  type World,
} from "./test-world";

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

const TRASH = 14;
const JUNK = 15;
const bins = (trash: number, junk: number): World => {
  const mail = world({ 10: many(1, 1), 11: [], [TRASH]: many(100, trash), [JUNK]: many(5000, junk) });
  const own = { canChange: false, canContain: false };
  mail.state.folders.push(
    folder(TRASH, "Deleted Items", { role: "trash", ...own }),
    folder(JUNK, "[Mail]/Spam", { role: "junk", ...own }),
  );
  return mail;
};
/** Sets the numbers as Rust counts them, and tells the page. */
async function count(mail: World): Promise<void> {
  mail.state.folders = mail.state.folders.map((view) => ({
    ...view,
    messages: (mail.state.lists[view.id] ?? []).length,
  }));
  await mail.change(mail.state.folders.map(({ id }) => id));
  await settle(mail);
}
const start = async (mail: World) => {
  show();
  await comes(1);
  await count(mail);
};
const entry = (id: number) => document.querySelector(`[data-folder-id='${id}']`) as Element;
const item = () => screen.getByRole("menuitem", { name: "Empty…" });
const menuOf = (id: number) => fireEvent.contextMenu(entry(id));
const ask = async (id: number) => {
  menuOf(id);
  fireEvent.click(item());
  return screen.findByRole("dialog");
};
const confirm = (inside: HTMLElement) =>
  within(inside).getByRole<HTMLButtonElement>("button", { name: "Delete forever" });
const isClosed = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

test("only the trash and junk have it, and it is grey when they are empty", async () => {
  const mail = bins(0, 2);
  await start(mail);
  for (const id of [10, 11, 12, 13]) {
    menuOf(id);
    expect(screen.queryByRole("menuitem", { name: "Empty…" })).toBeNull();
    fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  }
  menuOf(TRASH);
  expect(item()).toHaveProperty("disabled", true);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  menuOf(JUNK);
  expect(item()).toHaveProperty("disabled", false);
});

test("the question says how many and where, and only the button does it", async () => {
  const mail = bins(1234, 3);
  await start(mail);
  const asked = await ask(TRASH);
  expect(screen.getByRole("dialog", { name: "Empty “Trash”?" })).toBe(asked);
  await within(asked).findByText("Messages to delete forever: 1,234, cannot be restored");
  // The real name, because the user can have chosen any folder.
  expect(within(asked).getByText("a@example.com: Deleted Items")).toBeTruthy();
  expect(within(asked).queryByText(/Older messages/)).toBeNull();
  expect(within(asked).queryByText(/Cannot be deleted/)).toBeNull();
  expect(document.activeElement).toBe(within(asked).getByRole("button", { name: "Cancel" }));
  fireEvent.click(within(asked).getByRole("button", { name: "Cancel" }));
  await isClosed();
  expect(mail.of("action_empty")).toEqual([]);

  const again = await ask(TRASH);
  await within(again).findByText(/1,234/);
  // Too late for the question.
  mail.state.lists[TRASH]?.unshift(message(9000));
  await count(mail);
  expect(within(again).getByText(/1,234/)).toBeTruthy();
  fireEvent.click(confirm(again));
  await isClosed();
  await count(mail);
  expect(mail.of("query_empty").map(({ args }) => args.folder)).toEqual([TRASH, TRASH]);
  expect(mail.of("action_empty").map(({ args }) => args.id)).toEqual([2]);
  expect(mail.state.lists[TRASH]?.map(({ id }) => id)).toEqual([9000]);
  expect(mail.state.lists[JUNK]).toHaveLength(3);
});

test("with several accounts, it is the folder that was clicked", async () => {
  const mail = bins(2, 0);
  mail.state.accounts = [account(1), account(2)];
  mail.state.folders.push(folder(20, "Papierkorb", { role: "trash", accountId: 2 }));
  mail.state.lists[20] = many(700, 4);
  await start(mail);
  const asked = await ask(20);
  await within(asked).findByText("b@example.com: Papierkorb");
  await within(asked).findByText(/forever: 4,/);
  expect(mail.of("query_empty").map(({ args }) => args.folder)).toEqual([20]);
});

test("what stays is said", async () => {
  const mail = bins(3, 0);
  mail.state.stays = { kept: 2, hasOlder: true };
  await start(mail);
  const asked = await ask(TRASH);
  await within(asked).findByText("Cannot be deleted now: 2");
  expect(
    within(asked).getByText("Older messages not synced yet are kept and will appear later"),
  ).toBeTruthy();
});

test("nothing is left to choose or to read in the folder that is open", async () => {
  const mail = bins(3, 0);
  await start(mail);
  open("Trash");
  await read(101);
  expect(chosen()).toEqual([101]);
  const asked = await ask(TRASH);
  await within(asked).findByText(/forever: 3,/);
  fireEvent.click(confirm(asked));
  await isClosed();
  await waitFor(() => expect(isEmpty()).toBe(true));
  await count(mail);
  expect(options()).toHaveLength(0);
  expect(screen.queryByText("No longer in this list")).toBeNull();
  expect(screen.getByText("No messages")).toBeTruthy();
});

test("what is read in another folder stays", async () => {
  const mail = bins(3, 0);
  await start(mail);
  await read(1);
  const asked = await ask(TRASH);
  await within(asked).findByText(/forever: 3,/);
  fireEvent.click(confirm(asked));
  await isClosed();
  await count(mail);
  expect(chosen()).toEqual([1]);
  expect(screen.getByText("Text of 1")).toBeTruthy();
});

test("it notices that the folder is empty, or used for something else", async () => {
  const mail = bins(3, 0);
  await start(mail);
  const asked = await ask(TRASH);
  await within(asked).findByText(/forever: 3,/);
  mail.state.lists[TRASH] = [];
  await count(mail);
  expect(within(asked).getByText("No messages")).toBeTruthy();
  expect(confirm(asked).disabled).toBe(true);
  mail.state.lists[TRASH] = many(100, 3);
  mail.state.folders = mail.state.folders.map((view) =>
    view.id === TRASH ? { ...view, role: null } : view,
  );
  await count(mail);
  expect(within(asked).getByRole("alert").textContent).toBe("Folder not found");
  expect(confirm(asked).disabled).toBe(true);
});

test("what does not work is said, and can be tried again", async () => {
  const mail = bins(0, 3);
  let problem: string | null = "no_trash";
  mail.state.before = ({ command }) => {
    if ((command === "query_empty" || command === "action_empty") && problem) {
      throw { code: problem };
    }
  };
  await start(mail);
  const refused = await ask(JUNK);
  await waitFor(() =>
    expect(within(refused).getByRole("alert").textContent).toBe(
      "Gmail trash folder is hidden",
    ),
  );
  expect(confirm(refused).disabled).toBe(true);
  fireEvent.click(within(refused).getByRole("button", { name: "Cancel" }));
  await isClosed();
  problem = null;
  const asked = await ask(JUNK);
  await within(asked).findByText(/forever: 3,/);
  problem = "store_failed";
  fireEvent.click(confirm(asked));
  await within(asked).findByRole("alert");
  problem = null;
  fireEvent.click(confirm(asked));
  await isClosed();
  expect(mail.state.lists[JUNK]).toEqual([]);
});

test("in Chinese", async () => {
  updateSettings({ language: "zh" });
  const mail = bins(2, 0);
  mail.state.stays = { kept: 1, hasOlder: true };
  show();
  await screen.findByText("Mail 1");
  await count(mail);
  menuOf(TRASH);
  fireEvent.click(screen.getByRole("menuitem", { name: "清空…" }));
  const asked = await screen.findByRole("dialog", { name: "清空“已删除”？" });
  await within(asked).findByText("2 封邮件永久删除后无法恢复");
  expect(within(asked).getByText("1 封暂时无法删除")).toBeTruthy();
  expect(within(asked).getByText("更早的邮件尚未同步，不会删除，同步后仍会显示")).toBeTruthy();
  fireEvent.click(within(asked).getByRole("button", { name: "永久删除" }));
  await waitFor(() => expect(mail.of("action_empty")).toHaveLength(1));
});
