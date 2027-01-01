import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { Frame } from "../App";
import type { OutboxEntry } from "../bindings/OutboxEntry";
import { MAIL_EVENT } from "../queries";
import { reloadSettings } from "../settings";
import { Outbox, USUAL_MS } from "./outbox";
import { QUIT_EVENT, QuitQuestion } from "./quit";

const entry = (id: number, change: Partial<OutboxEntry>): OutboxEntry => ({
  id,
  accountId: 1,
  subject: `Subject ${id}`,
  recipients: ["a@example.com", "b@example.com"],
  state: "queued",
  code: null,
  serverText: null,
  rejected: [],
  mayHaveArrived: false,
  nextAttemptAt: null,
  sendAt: null,
  savesItself: true,
  wasSearched: false,
  ...change,
});

let outbox: OutboxEntry[];
let isQuitting: boolean;
let calls: [string, unknown][];

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  outbox = [];
  isQuitting = false;
  calls = [];
  mockIPC(
    (command, args) => {
      if (command.startsWith("action_")) {
        calls.push([command, args]);
      }
      return { query_outbox: outbox, query_quitting: isQuitting }[command] ?? null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  vi.useRealTimers();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

function show() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <Frame client={client}>
      <Outbox accounts={[]} />
      <QuitQuestion />
    </Frame>,
  );
}

const item = (id: number) => screen.getByText(`Subject ${id}`).closest("li") as HTMLElement;
const names = (element: HTMLElement) =>
  within(element)
    .queryAllByRole("button")
    .map((button) => button.textContent);

test("every state says what has happened and what can be done", async () => {
  outbox = [
    entry(1, { code: "outgoing_unreachable" }),
    entry(2, {
      state: "failed",
      code: "recipients_refused",
      rejected: [{ address: "b@example.com", serverText: "nobody" }],
    }),
    entry(3, { state: "unknown", code: "outgoing_unreachable" }),
    entry(4, { state: "unknown", code: "interrupted", wasSearched: true }),
    entry(5, { state: "unknown", code: "interrupted", savesItself: false }),
    entry(6, { state: "uncopied", code: "server_error", serverText: "full" }),
  ];
  show();
  await screen.findByText("Subject 1");
  expect(names(item(1))).toEqual(["Retry", "Cancel sending and edit"]);
  expect(item(2).textContent).toContain("Send failed: Recipients rejected");
  expect(item(2).textContent).toContain("Server rejected b@example.com: nobody");
  expect(names(item(2))).toEqual(["Retry", "Edit"]);
  expect(item(3).textContent).toContain("Not sure if sent, searching…");
  for (const id of [4, 5]) {
    expect(item(id).textContent).toContain("Not sure if sent");
    expect(item(id).textContent).not.toContain("searching");
  }
  for (const id of [3, 4, 5]) {
    expect(names(item(id))).toEqual(["Resend…", "Mark as sent", "Edit"]);
  }
  expect(item(6).textContent).toContain("Server response: full");
  expect(names(item(6))).toEqual(["Save again", "Dismiss"]);
});

test("a failure does not hide that an earlier attempt may have arrived", async () => {
  const earlier = { mayHaveArrived: true };
  outbox = [
    entry(1, { ...earlier, state: "failed", code: "recipients_refused" }),
    entry(2, { ...earlier, code: "outgoing_unreachable" }),
    entry(3, { ...earlier, code: "login_required" }),
  ];
  show();
  await screen.findByText("Subject 1");
  expect(item(1).textContent).not.toContain("Send failed");
  expect(item(1).textContent).toContain("Resend failed: Recipients rejected");
  expect(item(2).textContent).toContain("Waiting to retry: Cannot reach outgoing server");
  expect(item(3).textContent).toContain("Not resent: sign-in required");
  expect(names(item(1))).toEqual(["Resend…", "Mark as sent", "Edit"]);
  fireEvent.click(within(item(1)).getByRole("button", { name: "Resend…" }));
  expect(item(1).textContent).toContain("Recipients may get it twice");
  expect(calls).toEqual([]);
});

test("sending again needs a second click after the warning", async () => {
  outbox = [entry(3, { state: "unknown", code: "interrupted" })];
  show();
  fireEvent.click(await screen.findByRole("button", { name: "Resend…" }));
  expect(item(3).textContent).toContain("Recipients may get it twice");
  expect(calls).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(calls).toEqual([]);
  fireEvent.click(screen.getByRole("button", { name: "Resend…" }));
  fireEvent.click(screen.getByRole("button", { name: "Resend anyway" }));
  fireEvent.click(screen.getByRole("button", { name: "Mark as sent" }));
  fireEvent.click(screen.getByRole("button", { name: "Edit" }));
  expect(calls).toEqual([
    ["action_retry_sending", { id: 3 }],
    ["action_confirm_sent", { id: 3 }],
    ["action_edit_unsent", { id: 3 }],
  ]);
});

test("messages without a problem only show if they take long", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  outbox = [entry(1, {}), entry(2, { state: "failed", code: "store_failed" })];
  show();
  await screen.findByText("Subject 2");
  expect(screen.queryByText("Subject 1")).toBeNull();
  await act(() => vi.advanceTimersByTimeAsync(USUAL_MS));
  expect(screen.getByText("Subject 1")).toBeTruthy();

  outbox = [];
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [1], folders: [], messages: [] }),
  );
  await waitFor(() => expect(screen.queryByText("Subject 1")).toBeNull());
});

test("quitting is asked about while something was not sent", async () => {
  outbox = [entry(1, {}), entry(2, { state: "failed", code: "store_failed" })];
  show();
  await screen.findByText("Subject 2");
  expect(screen.queryByRole("dialog")).toBeNull();
  isQuitting = true;
  await act(() => emit(QUIT_EVENT));
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain("Unsent messages: 1");
  fireEvent.click(within(dialog).getByRole("button", { name: "Quit now" }));
  expect(calls).toEqual([["action_quit", {}]]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Keep open" }));
  await waitFor(() => expect(calls.at(-1)).toEqual(["action_stay", {}]));
});

test("messages that wait for their time are fine, and those that missed it are not", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const sendAt = Math.floor(Date.now() / 1000) + 3600;
  outbox = [
    entry(1, { state: "scheduled", sendAt }),
    entry(2, { state: "failed", code: "overdue", sendAt: sendAt - 200_000 }),
  ];
  show();
  await screen.findByText("Subject 2");
  await act(() => vi.advanceTimersByTimeAsync(USUAL_MS));
  expect(screen.queryByText("Subject 1")).toBeNull();
  expect(item(2).textContent).toMatch(/Missed .+, not sent/);
  expect(names(item(2))).toEqual(["Change time", "Send now", "Edit"]);
  fireEvent.click(within(item(2)).getByRole("button", { name: "Send now" }));
  expect(calls).toEqual([["action_send_now", { id: 2 }]]);
});

test("a message that may have arrived is not offered another time, although it is overdue", async () => {
  outbox = [
    entry(1, { state: "failed", code: "overdue", sendAt: 1_700_000_000, mayHaveArrived: true }),
  ];
  show();
  await screen.findByText("Subject 1");
  expect(names(item(1))).toEqual(["Resend…", "Mark as sent", "Edit"]);
});

test("quitting mentions messages that should be sent in the next 24 hours", async () => {
  const now = Date.now() / 1000;
  outbox = [
    entry(1, { state: "scheduled", sendAt: now + 23 * 3600 }),
    entry(2, { state: "scheduled", sendAt: now + 25 * 3600 }),
  ];
  isQuitting = true;
  show();
  const dialog = await screen.findByRole("dialog");
  await waitFor(() =>
    expect(dialog.textContent).toContain("1 scheduled message will not be sent on time"),
  );
  expect(dialog.textContent).not.toContain("Unsent");
  outbox = [...outbox, entry(3, { state: "scheduled", sendAt: now + 3600 })];
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [1], folders: [], messages: [] }),
  );
  await waitFor(() =>
    expect(dialog.textContent).toContain("2 scheduled messages will not be sent on time"),
  );
});
