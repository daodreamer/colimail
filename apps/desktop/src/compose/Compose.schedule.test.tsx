// Sending a message later, from the window for writing.
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { Frame } from "../App";
import { reloadSettings } from "../settings";
import { Compose } from "./Compose";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

const at = (day: number, hour: number) => new Date(2027, 0, day, hour).getTime() / 1000;
let calls: { command: string; args: unknown }[];
let refuse: string | null;

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  vi.useFakeTimers({ toFake: ["Date"], now: new Date(2027, 0, 6, 12) });
  calls = [];
  refuse = null;
  const state = { messageId: null, upload: "waiting", code: null, isDetached: false, size: 0, maxSize: 1e8 };
  mockConvertFileSrc("windows");
  mockIPC(
    (command, args) => {
      if (/^action_(send|schedule)/.test(command)) {
        calls.push({ command, args });
        if (refuse !== null) {
          throw { code: refuse };
        }
      }
      return {
        query_app_version: "0.0.0",
        query_accounts: [
          { id: 1, email: "a@example.com", displayName: null, provider: "other", status: { state: "up_to_date", code: null } },
        ],
        query_signatures: [],
        query_templates: [],
        query_fonts: [],
        query_addresses: [],
        query_clock: true,
        query_preferences: { composeFont: "Arial", composeFontKind: "sans-serif", composeSize: 14 },
        query_composition: { kind: "new", accountId: 1 },
        query_draft_state: state,
        action_save_draft: state,
      }[command];
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  vi.useRealTimers();
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name, { selector: "input" });
async function open(to: string, subject: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <Frame client={client}>
      <Compose />
    </Frame>,
  );
  await screen.findByRole("option", { name: "a@example.com" });
  fireEvent.change(field("To"), { target: { value: to } });
  fireEvent.change(field("Subject"), { target: { value: subject } });
}
const button = () => screen.getByRole("button", { name: "Schedule send" });
const choose = async (name: RegExp) => {
  fireEvent.click(button());
  fireEvent.click(await screen.findByRole("menuitem", { name }));
};

test("a usual time sends the message then, and not now", async () => {
  await open("b@example.com,", "Hi");
  button().focus();
  fireEvent.click(button());
  const menu = await screen.findByRole("menu", { name: "Schedule send" });
  expect(document.activeElement?.textContent).toMatch(/^This evening/);
  fireEvent.keyDown(document.activeElement as Element, { key: "ArrowDown" });
  expect(document.activeElement?.textContent).toMatch(/^Tomorrow morning/);
  fireEvent.keyDown(menu, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(button());
  // A second click closes it as well.
  fireEvent.click(button());
  fireEvent.click(button());
  expect(screen.queryByRole("menu")).toBeNull();
  expect(calls).toEqual([]);

  await choose(/^Tomorrow morning/);
  await waitFor(() => expect(calls).toHaveLength(1));
  expect(calls[0]).toMatchObject({
    command: "action_schedule_composition",
    args: { sendAt: at(7, 8), content: { subject: "Hi" } },
  });
});

test("any other time starts with tomorrow morning", async () => {
  await open("b@example.com,", "Hi");
  await choose(/^Custom time/);
  const dialog = await screen.findByRole("dialog", { name: "Custom time" });
  expect(field("Custom time").value).toBe("2027-01-07T08:00");
  fireEvent.change(field("Custom time"), { target: { value: "2027-01-09T10:00" } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Schedule send" }));
  await waitFor(() => expect(calls).toHaveLength(1));
  expect(calls[0]).toMatchObject({ args: { sendAt: at(9, 10) } });
});

test("what stops a message from being sent also stops it here", async () => {
  await open("", "Hi");
  await choose(/^This evening/);
  expect((await screen.findByRole("alert")).textContent).toContain("No recipients");
  fireEvent.change(field("To"), { target: { value: "wrong," } });
  await choose(/^This evening/);
  await waitFor(() => expect(screen.getByRole("alert").textContent).not.toContain("No recipients"));
  expect(calls).toEqual([]);
});

test("the question about what is missing keeps the time", async () => {
  await open("b@example.com,", "");
  await choose(/^Monday morning/);
  const dialog = await screen.findByRole("dialog");
  expect(calls).toEqual([]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Send anyway" }));
  await waitFor(() => expect(calls).toHaveLength(1));
  expect(calls[0]).toMatchObject({
    command: "action_schedule_composition",
    args: { sendAt: at(11, 8) },
  });
});

test("the window goes on if Rust refuses it", async () => {
  refuse = "time_passed";
  await open("b@example.com,", "Hi");
  await choose(/^This evening/);
  expect((await screen.findByRole("alert")).textContent).toContain("Send time has passed");
  refuse = null;
  await choose(/^Tomorrow morning/);
  await waitFor(() => expect(calls).toHaveLength(2));
});
