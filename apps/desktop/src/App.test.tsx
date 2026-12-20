import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "./App";
import type { AccountView } from "./bindings/AccountView";
import type { Event } from "./bindings/Event";
import type { FolderView } from "./bindings/FolderView";
import type { MessageRow } from "./bindings/MessageRow";
import type { Opened } from "./bindings/Opened";
import { MAIL_EVENT } from "./queries";
import { reloadSettings } from "./settings";

beforeEach(() => {
  // Tests run in English unless they change it, whatever the machine's language.
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  cleanup();
  // The application stops listening asynchronously, which needs the mocks.
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
  document.documentElement.className = "";
});

// The application listens for events in every test.
const events = { shouldMockEvents: true };

// Retrying would make failures take seconds.
const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });

function account(state: AccountView["status"]["state"], code: string | null = null): AccountView {
  return {
    id: 1,
    email: "a@example.com",
    displayName: null,
    provider: "other",
    status: { state, code },
  };
}

function folder(id: number, name: string, change: Partial<FolderView> = {}): FolderView {
  return {
    id,
    accountId: 1,
    name,
    path: name.split("/"),
    role: null,
    selectable: true,
    unread: 0,
    ...change,
  };
}

function message(id: number, subject: string, change: Partial<MessageRow> = {}): MessageRow {
  return {
    id,
    receivedAt: 1_700_000_000 - id,
    subject,
    from: [{ name: `Sender ${id}`, email: `s${id}@example.com` }],
    preview: null,
    hasAttachments: false,
    seen: true,
    flagged: false,
    answered: false,
    draft: false,
    ...change,
  };
}

type Mailbox = {
  accounts?: AccountView[];
  folders?: FolderView[];
  messages?: Record<number, MessageRow[]>;
  opened?: (id: number) => Opened;
};

/** Answers the commands from a small mailbox, and records them. */
function serve(mailbox: Mailbox = {}) {
  const calls: { command: string; args: unknown }[] = [];
  mockIPC((command, args) => {
    calls.push({ command, args });
    const input = args as Record<string, number>;
    switch (command) {
      case "query_app_version":
        return "1.2.3";
      case "query_accounts":
        return mailbox.accounts ?? [account("up_to_date")];
      case "query_folders":
        return mailbox.folders ?? [folder(10, "INBOX", { role: "inbox" })];
      case "query_messages":
        return { rows: mailbox.messages?.[input.folderId as number] ?? [], next: null };
      case "query_message":
        return (
          mailbox.opened?.(input.messageId as number) ?? {
            kind: "ready",
            text: `Text of ${input.messageId}`,
            hasHtml: false,
            attachments: [],
          }
        );
      case "action_sync_now":
        return null;
    }
    throw new Error(`unexpected command ${command}`);
  }, events);
  return calls;
}

/** The messages shown, once there are some. */
async function messageOptions(): Promise<HTMLElement[]> {
  return within(await screen.findByRole("listbox")).getAllByRole("option");
}

test("opens the inbox of the first account and shows a chosen message", async () => {
  serve({
    folders: [folder(11, "Archive"), folder(10, "INBOX", { role: "inbox", unread: 2 })],
    messages: { 10: [message(1, "Hello"), message(2, "World", { seen: false })] },
  });
  render(<App client={client()} />);

  expect(await screen.findByText("Hello")).toBeTruthy();
  const inbox = screen.getByRole("button", { name: /Inbox/ });
  expect(inbox.getAttribute("aria-current")).toBe("page");
  expect(inbox.textContent).toContain("2 unread");
  expect(screen.getByText("Up to date")).toBeTruthy();
  expect(screen.getByText("No message selected.")).toBeTruthy();

  fireEvent.click(screen.getByText("World"));
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("World");
});

test("switching folders clears the chosen message", async () => {
  serve({
    folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
    messages: { 10: [message(1, "In inbox")], 11: [message(2, "In work")] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("In inbox"));
  expect(await screen.findByText("Text of 1")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Work" }));
  expect(await screen.findByText("In work")).toBeTruthy();
  expect(screen.getByText("No message selected.")).toBeTruthy();
});

test("shows that a message is downloading, then its text when an event says it changed", async () => {
  let ready = false;
  serve({
    messages: { 10: [message(1, "Big")] },
    opened: () =>
      ready
        ? { kind: "ready", text: "Finally", hasHtml: false, attachments: [] }
        : { kind: "downloading" },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Big"));
  expect(await screen.findByText("Downloading the message…")).toBeTruthy();

  ready = true;
  const event: Event = { kind: "changed", accounts: [], folders: [], messages: [1] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Finally")).toBeTruthy();
});

test("explains a failed download in words", async () => {
  serve({ messages: { 10: [message(1, "Lost")] }, opened: () => ({ kind: "downloading" }) });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Lost"));
  await screen.findByText("Downloading the message…");

  const event: Event = {
    kind: "download_failed",
    messageId: 1,
    error: { code: "server_unavailable" },
  };
  await act(() => emit(MAIL_EVENT, event));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "The message could not be downloaded: The mail server could not be reached.",
  );
});

test("shows the reason when an account has trouble", async () => {
  serve({ accounts: [account("login_required", "login_refused")] });
  render(<App client={client()} />);
  expect(await screen.findByText("Sign-in required")).toBeTruthy();
  expect(screen.getByText(/The server refused the sign-in/)).toBeTruthy();
});

test("reads accounts again when an event says they changed", async () => {
  let state: AccountView["status"]["state"] = "syncing";
  serve({ accounts: [] });
  mockIPC(
    (command) => {
      if (command === "query_accounts") {
        return [account(state)];
      }
      if (command === "query_folders") {
        return [];
      }
      return "1.0.0";
    },
    events,
  );
  render(<App client={client()} />);
  expect(await screen.findByText("Syncing")).toBeTruthy();

  state = "up_to_date";
  const event: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Up to date")).toBeTruthy();
});

test("says so if the application core does not answer", async () => {
  mockIPC(() => {
    throw new Error("failed");
  }, events);
  render(<App client={client()} />);
  expect(await screen.findByText("The application core did not respond.")).toBeTruthy();
});

test("says so if it cannot follow changes", async () => {
  mockIPC((command) => {
    if (command === "plugin:event|listen") {
      throw new Error("not allowed");
    }
    return command === "query_app_version" ? "1.0.0" : [];
  });
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  render(<App client={client()} />);
  expect(await screen.findByText(/Restart the application/)).toBeTruthy();
  expect(error).toHaveBeenCalled();
});

test("switches to Chinese and to the dark theme, and remembers both", async () => {
  serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages here.");

  fireEvent.change(screen.getByRole("combobox", { name: "Language" }), {
    target: { value: "zh" },
  });
  expect(await screen.findByText("这里没有邮件。")).toBeTruthy();
  expect(screen.getByRole("button", { name: /收件箱/ })).toBeTruthy();
  expect(document.documentElement.lang).toBe("zh-CN");

  fireEvent.change(screen.getByRole("combobox", { name: "主题" }), { target: { value: "dark" } });
  expect(document.documentElement.classList.contains("dark")).toBe(true);
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}")).toMatchObject({
    language: "zh",
    theme: "dark",
  });
});

test("J and K move through the messages, and arrows do the same in the list", async () => {
  serve({ messages: { 10: [message(1, "One"), message(2, "Two"), message(3, "Three")] } });
  render(<App client={client()} />);
  await messageOptions();

  const selected = () =>
    within(screen.getByRole("listbox"))
      .getAllByRole("option")
      .filter((option) => option.getAttribute("aria-selected") === "true")
      .map((option) => option.textContent);
  fireEvent.keyDown(window, { key: "j" });
  expect(selected()).toEqual([expect.stringContaining("One")]);
  fireEvent.keyDown(window, { key: "j" });
  fireEvent.keyDown(window, { key: "j" });
  fireEvent.keyDown(window, { key: "j" });
  expect(selected()).toEqual([expect.stringContaining("Three")]);
  fireEvent.keyDown(window, { key: "k" });
  expect(selected()).toEqual([expect.stringContaining("Two")]);

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowUp" });
  expect(selected()).toEqual([expect.stringContaining("One")]);
  expect(await screen.findByText("Text of 1")).toBeTruthy();
});

test("letters typed into a field are not shortcuts", async () => {
  serve({ messages: { 10: [message(1, "One")] } });
  render(<App client={client()} />);
  await messageOptions();
  const field = document.createElement("input");
  document.body.append(field);
  fireEvent.keyDown(field, { key: "j" });
  expect((await messageOptions())[0]?.getAttribute("aria-selected")).toBe("false");
  field.remove();
});

test("? lists the shortcuts, and F9 checks the open account for mail", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /Inbox/ });

  fireEvent.keyDown(window, { key: "?" });
  const dialog = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
  expect(within(dialog).getByText("Next message")).toBeTruthy();
  expect(within(dialog).getByText("Version 1.2.3")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));

  fireEvent.keyDown(window, { key: "F9" });
  expect(calls).toContainEqual({ command: "action_sync_now", args: { accountId: 1 } });
});

test("F6 moves the focus from pane to pane", async () => {
  serve({ messages: { 10: [message(1, "One")] } });
  render(<App client={client()} />);
  await messageOptions();
  const inbox = screen.getByRole("button", { name: /Inbox/ });
  inbox.focus();

  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement?.textContent).toBe("No message selected.");
  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(inbox);
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement?.textContent).toBe("No message selected.");
});

test("the pane widths can be changed from the keyboard and are remembered", async () => {
  serve();
  render(<App client={client()} />);
  const handle = await screen.findByRole("separator", { name: "Resize the folder pane" });
  expect(handle.getAttribute("aria-valuenow")).toBe("240");
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(handle.getAttribute("aria-valuenow")).toBe("256");
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").sidebarWidth).toBe(256);
});
