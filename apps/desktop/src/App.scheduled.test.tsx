// Messages that are sent later, which have a place of their own.
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "./App";
import type { OutboxEntry } from "./bindings/OutboxEntry";
import { MAIL_EVENT } from "./queries";
import { fieldValue, presets } from "./send-time";
import { account, changed, client, type Mailbox, message, noticeArea, serve, twoAccounts } from "./test-app";

const NOW = new Date(2027, 0, 6, 12, 0);
const now = NOW.getTime() / 1000;
const HOUR = 3600;
const { innerWidth } = window;
let outbox: OutboxEntry[];

beforeEach(() => {
  outbox = [];
  vi.useFakeTimers({ toFake: ["Date"], now: NOW });
});
afterEach(() => {
  window.innerWidth = innerWidth;
});

const entry = (id: number, change: Partial<OutboxEntry> = {}): OutboxEntry => ({
  id,
  accountId: 1,
  subject: `Later ${id}`,
  recipients: ["b@example.com", "c@example.com"],
  state: "scheduled",
  code: null,
  serverText: null,
  rejected: [],
  mayHaveArrived: false,
  nextAttemptAt: null,
  sendAt: now + id * HOUR,
  savesItself: true,
  wasSearched: false,
  ...change,
});
const missed = (id: number) => entry(id, { state: "failed", code: "overdue", sendAt: now - 30 * HOUR });

function start(change: Mailbox = {}) {
  const calls = serve({ messages: { 10: [message(1, "One")] }, outbox: () => outbox, ...change });
  render(<App client={client()} />);
  return () =>
    calls
      .filter(({ command }) => /^action_(schedule|send_now|edit_unsent)$/.test(command))
      .map(({ command, args }) => [command, args]);
}
const place = () => screen.findByRole("button", { name: /^Scheduled/ });
const list = () => screen.getByRole("group", { name: "Scheduled" });
const item = (id: number) => within(list()).getByText(`Later ${id}`).closest("li") as HTMLElement;
const press = (id: number, name: string) =>
  fireEvent.click(within(item(id)).getByRole("button", { name }));
const tell = () => act(() => emit(MAIL_EVENT, changed));

test("there is a place for them only while there are any, with what was missed first", async () => {
  start();
  await screen.findByText("One");
  expect(screen.queryByRole("button", { name: /^Scheduled/ })).toBeNull();
  outbox = [entry(2), entry(1), missed(3), entry(4, { state: "queued", sendAt: null })];
  await tell();
  expect((await place()).textContent).toBe("Scheduled3");
  expect(noticeArea().textContent).toMatch(/Missed .*Jan 5.*, not sent/);
  fireEvent.click(await place());
  expect((await place()).getAttribute("aria-current")).toBe("page");
  const rows = within(list()).getAllByRole("listitem");
  expect(rows.map((row) => /Later \d/.exec(row.textContent ?? "")?.[0])).toEqual([
    "Later 3",
    "Later 1",
    "Later 2",
  ]);
  expect(rows[0]?.textContent).toMatch(/Missed .*Jan 5.*06:00, not sent/);
  expect(rows[1]?.textContent).toContain("Wed, Jan 6, 13:00");
  expect(rows[1]?.textContent).toContain("b@example.com, c@example.com");
  expect(list().textContent).toContain("Computer must be on with Colimail running");
  // It is not said twice.
  expect(noticeArea().textContent).toBe("");

  outbox = [];
  await tell();
  await screen.findByText("No scheduled messages");
  fireEvent.click(screen.getByRole("button", { name: /^Inbox(?! actions)/ }));
  await screen.findByText("One");
  expect(screen.queryByRole("button", { name: /^Scheduled/ })).toBeNull();
});

test("with several accounts, each says from which one it is sent", async () => {
  outbox = [entry(1, { accountId: 2 })];
  start(twoAccounts);
  fireEvent.click(await place());
  expect(item(1).textContent).toContain("b@example.com, c@example.comFrom b@example.com");
});

test("a narrow window has an icon for them", async () => {
  window.innerWidth = 820;
  outbox = [entry(1)];
  start();
  fireEvent.click(await place());
  expect(item(1)).toBeTruthy();
  expect((await place()).getAttribute("aria-current")).toBe("page");
});

test("they can be sent now, taken back, or sent at another time", async () => {
  outbox = [entry(1), missed(2)];
  const sent = start({
    schedule: (command, { id, sendAt }) => {
      outbox =
        command === "action_schedule"
          ? outbox.map((one) => (one.id === id ? entry(id, { sendAt }) : one))
          : outbox.filter((one) => one.id !== id);
    },
  });
  fireEvent.click(await place());
  expect(within(item(2)).getAllByRole("button").map(({ textContent }) => textContent)).toEqual([
    "Change time",
    "Send now",
    "Edit",
  ]);
  const button = within(item(2)).getByRole("button", { name: "Change time" });
  button.focus();
  press(2, "Change time");
  const menu = await screen.findByRole("menu", { name: "Change time" });
  const items = within(menu).getAllByRole("menuitem");
  expect(items.map(({ textContent }) => textContent)).toEqual([
    "This evening Wed, Jan 6, 18:00",
    "Tomorrow morning Thu, Jan 7, 08:00",
    "Monday morning Mon, Jan 11, 08:00",
    "Custom time…",
  ]);
  expect(document.getElementById(menu.getAttribute("aria-describedby") ?? "")?.textContent).toBe(
    "Computer must be on with Colimail running",
  );
  fireEvent.click(items[1] as Element);
  const at = presets(NOW)[1]?.at;
  await waitFor(() => expect(item(2).textContent).toContain("Thu, Jan 7, 08:00"));
  expect(within(list()).getAllByRole("listitem").at(-1)).toBe(item(2));
  expect(document.activeElement).toBe(button);

  press(1, "Cancel sending and edit");
  await waitFor(() => expect(list().textContent).not.toContain("Later 1"));
  within(item(2)).getByRole("button", { name: "Send now" }).focus();
  press(2, "Send now");
  // The second click of a double click.
  press(2, "Send now");
  await screen.findByText("No scheduled messages");
  expect(document.activeElement).toBe(list());
  expect(sent()).toEqual([
    ["action_schedule", { id: 2, sendAt: at }],
    ["action_edit_unsent", { id: 1 }],
    ["action_send_now", { id: 2 }],
  ]);
});

test("any other time in the future can be chosen, and none in the past", async () => {
  outbox = [entry(5)];
  const sent = start();
  fireEvent.click(await place());
  const button = within(item(5)).getByRole("button", { name: "Change time" });
  button.focus();
  press(5, "Change time");
  fireEvent.click(await screen.findByRole("menuitem", { name: "Custom time…" }));
  const dialog = await screen.findByRole("dialog", { name: "Custom time" });
  const field = within(dialog).getByLabelText<HTMLInputElement>("Custom time", { selector: "input" });
  const confirm = within(dialog).getByRole<HTMLButtonElement>("button", { name: "Change time" });
  // What it is now.
  expect(field.value).toBe("2027-01-06T17:00");
  expect(field.min).toBe(fieldValue(now));
  fireEvent.change(field, { target: { value: "" } });
  expect(confirm.disabled).toBe(true);
  fireEvent.change(field, { target: { value: "2027-01-06T12:00" } });
  fireEvent.click(confirm);
  expect((await within(dialog).findByRole("alert")).textContent).toBe("Send time has passed");
  fireEvent.change(field, { target: { value: "2027-01-06T12:10" } });
  expect(within(dialog).queryByRole("alert")).toBeNull();
  // Meanwhile it goes by.
  vi.setSystemTime(new Date(2027, 0, 6, 12, 10));
  fireEvent.click(confirm);
  await within(dialog).findByRole("alert");
  expect(sent()).toEqual([]);
  fireEvent.change(field, { target: { value: "2028-02-29T09:30" } });
  fireEvent.click(confirm);
  await waitFor(() =>
    expect(sent()).toEqual([
      ["action_schedule", { id: 5, sendAt: new Date(2028, 1, 29, 9, 30).getTime() / 1000 }],
    ]),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(document.activeElement).toBe(button);
});

test("what Rust refuses is said, and the list is read again", async () => {
  outbox = [entry(1)];
  start({
    schedule: () => {
      outbox = [];
      throw { code: "outbox_changed" };
    },
  });
  fireEvent.click(await place());
  press(1, "Send now");
  expect((await within(list()).findByRole("alert")).textContent).toBe("Message status changed");
  await screen.findByText("No scheduled messages");
});

test("a message leaves the list when its time comes, also after the computer has slept", async () => {
  vi.useRealTimers();
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"], now: NOW, shouldAdvanceTime: true });
  outbox = [entry(1)];
  start({
    accounts: [account("up_to_date")],
    outbox: () =>
      outbox.map((one) => ({ ...one, state: (one.sendAt ?? 0) > Date.now() / 1000 ? "scheduled" : "queued" })),
  });
  fireEvent.click(await place());
  expect(item(1)).toBeTruthy();
  await act(() => vi.advanceTimersByTimeAsync(40_000));
  expect(item(1)).toBeTruthy();
  // The clock has gone on, but no timer has.
  vi.setSystemTime(new Date(NOW.getTime() + 2 * HOUR * 1000));
  await act(() => vi.advanceTimersByTimeAsync(31_000));
  await waitFor(() => expect(list().textContent).not.toContain("Later 1"));
});
