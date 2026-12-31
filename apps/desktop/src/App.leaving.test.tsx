import { mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";

import { App } from "./App";
import type { AccountView } from "./bindings/AccountView";
import type { FolderView } from "./bindings/FolderView";
import type { Mailbox as MailboxName } from "./bindings/Mailbox";
import type { MessageRow } from "./bindings/MessageRow";
import { motion } from "./motion";
import {
  account,
  client,
  events,
  folder,
  mail,
  message,
  removals,
  searchNow,
  serve,
} from "./test-app";

const withMotion = () =>
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
const flying = () => [...document.querySelectorAll<HTMLElement>("[data-flying]")];

test.each([
  // From the third row there are enough below. From the fifteenth, it has to turn back at the end.
  ["in the middle", 3, [3, 4, 5, 6, 7, 8, 9, 10, 11, 12]],
  ["at the end", 15, [15, 16, 17, 18, 19, 20, 14, 13, 12, 11]],
])("E ten times in a row archives ten rows %s", async (_, first, expected) => {
  withMotion();
  const rows = Array.from({ length: 20 }, (_, index) => message(index + 1, `Mail ${index + 1}`));
  let count = 0;
  const calls = serve({
    messages: { 10: rows },
    // The commands take different times, and the list is only read again later.
    archive: async () => {
      count++;
      await new Promise((resolve) => setTimeout(resolve, count % 3 === 0 ? 40 : 0));
    },
  });
  render(<App client={client()} />);
  await screen.findByText("Mail 1");
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "End" });
  for (let at = rows.length; at > first; at--) {
    fireEvent.keyDown(window, { key: "k" });
  }
  await screen.findByText(`Text of ${first}`);
  await new Promise((resolve) => setTimeout(resolve, 160));
  let flights = 0;
  for (let press = 0; press < 10; press++) {
    fireEvent.keyDown(window, { key: "e" });
    // Two at a time, so that some come before the last command is done.
    if (press % 2 === 1) {
      await act(() => new Promise((resolve) => setTimeout(resolve, 15)));
    }
    flights = Math.max(flights, flying().length);
  }
  const archived = () =>
    removals(calls).flatMap(({ args }) => (args as { targets: { ids: number[] } }).targets.ids);
  await waitFor(() => expect(archived()).toEqual(expected));
  expect(flights).toBeGreaterThan(0);
  // Nothing is left of the cards, and no more rows are archived.
  await waitFor(() => {
    expect(flying()).toEqual([]);
    expect(screen.getAllByRole("option")).toHaveLength(10);
  });
  expect(archived()).toEqual(expected);
  // The next message and the folder are in their places again.
  const moving = "[data-folder-pane] button[style*=scale], [data-card][style*=scale]";
  await waitFor(() => expect(document.querySelector(moving)).toBeNull());
  vi.unstubAllGlobals();
});

/** The parts of a row that move, after some frames. */
async function moved(subject: string): Promise<{ x: number; o: number }> {
  for (let count = 0; count < 4; count++) {
    await new Promise(requestAnimationFrame);
  }
  const row = within(screen.getByRole("listbox", { name: "Messages" })).getByText(subject).closest("[role=option]");
  const body = row?.firstElementChild as HTMLElement;
  return { x: motion.now(body, "x"), o: motion.now(body, "o") };
}
const STAYS = { x: 0, o: 1 };

type Leaving = {
  key: string;
  at?: MailboxName;
  provider?: AccountView["provider"];
  role?: FolderView["role"];
  search?: boolean;
  slides: boolean;
};
test.each<[string, Leaving]>([
  ["archived in the inbox", { key: "e", role: "inbox", slides: true }],
  ["archived in another folder", { key: "e", role: null, slides: true }],
  ["archived again in the archive", { key: "e", role: "archive", slides: false }],
  ["archived in the inbox of Gmail", { key: "e", role: "inbox", provider: "gmail", slides: true }],
  ["archived elsewhere at Gmail", { key: "e", role: null, provider: "gmail", slides: false }],
  ["archived in the results of a search", { key: "e", search: true, slides: false }],
  ["moved in the results of a search", { key: "m", search: true, slides: false }],
  ["moved to another folder", { key: "m", role: "inbox", slides: true }],
  ["deleted", { key: "Delete", role: "inbox", slides: true }],
])("a row that is %s only slides away if it leaves", async (_, { slides, ...how }) => {
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  const calls = serve({
    accounts: [{ ...account("up_to_date"), provider: how.provider ?? "other" }],
    folders: [folder(10, "Shown", { role: how.role ?? null }), folder(11, "Target")],
    messages: { 10: how.search ? [] : mail },
    search: () => mail,
    stays: true,
  });
  render(<App client={client()} />);
  if (how.search) {
    await screen.findByText("No messages");
    searchNow("o");
  }
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  // Nothing slides right after the list was scrolled or measured.
  await new Promise((resolve) => setTimeout(resolve, 160));
  fireEvent.keyDown(window, { key: how.key });
  if (how.key === "m") {
    const box = within(await screen.findByRole("dialog", { name: "Move to" })).getByRole("combobox");
    await within(screen.getByRole("dialog")).findByRole("option", { name: "Target" });
    fireEvent.change(box, { target: { value: "Target" } });
    fireEvent.keyDown(box, { key: "Enter" });
  }
  // The next one opens in any case.
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(removals(calls)).toHaveLength(1);
  expect(flying().map((card) => card.textContent)).toEqual(slides ? ["Sender 2Two"] : []);
  if (slides) {
    // How far it is after some time depends on how many frames there were.
    await waitFor(async () => {
      const now = await moved("Two");
      expect(now.x).toBeLessThan(-10);
      expect(now.o).toBeLessThan(1);
    });
    // The list has it all the same, so the row has to come back.
    await waitFor(async () => expect(await moved("Two")).toEqual(STAYS));
  } else {
    expect(await moved("Two")).toEqual(STAYS);
  }
  vi.unstubAllGlobals();
});

test("no card flies from several rows, for good, from a search or after another row was chosen", async () => {
  withMotion();
  let done = (_: unknown) => {};
  serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: [...mail, message(4, "Four"), message(5, "Five")] },
    final: () => 1,
    search: () => mail,
    archive: () => new Promise((resolve) => (done = resolve)),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  // Another row meanwhile: the message that is shown stays.
  fireEvent.keyDown(window, { key: "e" });
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 2");
  await act(async () => done(null));
  expect(flying()).toEqual([]);
  expect(screen.getByText("Text of 2")).toBeTruthy();
  // For good.
  fireEvent.keyDown(window, { key: "Delete" });
  const dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  expect(flying()).toEqual([]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Delete forever" }));
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(flying()).toEqual([]);
  // The first two are on their way out and cannot be chosen.
  fireEvent.click(screen.getByRole("option", { name: /Sender 4/ }), { ctrlKey: true });
  await screen.findByText(/2 .*selected/);
  await new Promise((resolve) => setTimeout(resolve, 160));
  fireEvent.keyDown(window, { key: "e" });
  await act(async () => done(null));
  await waitFor(() => expect(screen.queryByText(/2 .*selected/)).toBeNull());
  expect(flying()).toEqual([]);
  // The next message comes from behind all the same.
  const card = document.querySelector<HTMLElement>("[data-card]") as HTMLElement;
  expect(motion.now(card, "s")).toBeLessThan(0.99);
  // A deleted message leaves the results of a search, but nobody knows from which folder.
  searchNow("o");
  await screen.findByText("Found: 3");
  fireEvent.click(await screen.findByRole("option", { name: /Sender 2/ }));
  await screen.findByText("Text of 2");
  vi.unstubAllGlobals();
});

test("the card flies to the folder of the account that the message belongs to", async () => {
  withMotion();
  const roles = (accountId: number, more: FolderView[]) => [
    folder(accountId * 10, "INBOX", { accountId, role: "inbox" }),
    folder(accountId * 10 + 2, "Trash", { accountId, role: "trash" }),
    ...more,
  ];
  serve({
    accounts: [account("up_to_date"), { ...account("up_to_date", null, 2), provider: "gmail" }],
    folders: [
      ...roles(1, [folder(11, "Archive", { role: "archive" })]),
      ...roles(2, [folder(21, "All", { accountId: 2, role: "all" })]),
    ],
    messages: { 10: [mail[0], mail[1]] as MessageRow[], 20: [message(3, "Three", { accountId: 2 })] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  const target = (id: number) => document.querySelector<HTMLElement>(`[data-folder-id="${id}"]`);
  // Its target grows for a moment.
  const isHit = (id: number) =>
    waitFor(() => expect(motion.now(target(id) as HTMLElement, "s")).toBeGreaterThan(1.02), {
      interval: 10,
    });
  fireEvent.keyDown(window, { key: "e" });
  await isHit(11);
  fireEvent.keyDown(window, { key: "Delete" });
  await isHit(12);
  await screen.findByText("Text of 3");
  fireEvent.keyDown(window, { key: "e" });
  await isHit(21);
  await waitFor(() => expect(flying()).toEqual([]));
  await waitFor(() => expect(target(21)?.style.transform).toBe(""));
  vi.unstubAllGlobals();
});

test("a row does not move if the command fails", async () => {
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  await new Promise((resolve) => setTimeout(resolve, 160));
  mockIPC(() => {
    throw { code: "store_failed" };
  }, events);
  for (const key of ["e", "Delete"]) {
    fireEvent.keyDown(window, { key });
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(await moved("Two")).toEqual(STAYS);
    expect(screen.getByText("Text of 2")).toBeTruthy();
  }
  vi.unstubAllGlobals();
});
