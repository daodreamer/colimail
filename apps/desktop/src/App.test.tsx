import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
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
  mockConvertFileSrc("windows");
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
      case "query_messages": {
        const all = mailbox.messages?.[input.folderId as number] ?? [];
        const offset = input.offset as number;
        const rows = all.slice(offset, offset + (input.limit as number));
        return { offset, rows, total: all.length };
      }
      case "query_message_ids": {
        const all = mailbox.messages?.[input.folderId as number] ?? [];
        const offset = input.offset as number;
        return all.slice(offset, offset + (input.limit as number)).map((row) => row.id);
      }
      case "query_message":
        return (
          mailbox.opened?.(input.messageId as number) ?? {
            kind: "ready",
            text: `Text of ${input.messageId}`,
            hasHtml: false,
            hasRemotePictures: false,
            attachments: [],
          }
        );
      case "action_sync_now":
      case "action_open_link":
        return null;
      case "action_open_attachment":
        throw { code: "file_failed" };
      case "action_save_attachment":
        return true;
    }
    throw new Error(`unexpected command ${command}`);
  }, events);
  return calls;
}

/** The messages shown, once there are some. */
async function messageOptions(): Promise<HTMLElement[]> {
  return within(await screen.findByRole("listbox")).findAllByRole("option");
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
        ? { kind: "ready", text: "Finally", hasHtml: false, hasRemotePictures: false, attachments: [] }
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

function many(count: number, change: (index: number) => Partial<MessageRow> = () => ({})) {
  return Array.from({ length: count }, (_, index) =>
    message(index + 1, `Subject ${index + 1}`, change(index)),
  );
}

/** Scrolls the list. happy-dom has no layout, so the position is set by hand. */
function scrollList(top: number) {
  const list = screen.getByRole("listbox");
  Object.defineProperty(list, "scrollTop", { value: top, configurable: true, writable: true });
  fireEvent.scroll(list);
}

function chosen(): string[] {
  return within(screen.getByRole("listbox"))
    .getAllByRole("option")
    .filter((option) => option.getAttribute("aria-selected") === "true")
    .map((option) => option.textContent?.match(/Subject \d+/)?.[0] ?? "");
}

test("a large folder reads only the pages that are shown", async () => {
  // Taller than browsers allow at 68 pixels a row, so the list is scaled.
  const calls = serve({ messages: { 10: many(200_000) } });
  const queries = client();
  render(<App client={queries} />);
  const options = await messageOptions();
  // Only the visible rows and a few more exist.
  expect(options.length).toBeLessThan(30);
  expect(options[0]?.getAttribute("aria-setsize")).toBe("200000");
  const offsets = () =>
    calls
      .filter((call) => call.command === "query_messages")
      .map((call) => (call.args as { offset: number }).offset);
  expect(offsets()).toEqual([0]);

  // Dragging the scroll bar passes many places; only the last is read.
  for (const top of [1_000_000, 2_000_000, 3_000_000]) {
    scrollList(top);
  }
  // Half way down the scroll bar is half way down the rows, not rows times their height.
  scrollList(4_000_000);
  expect((await screen.findAllByText(/^Subject 100\d{3}$/)).length).toBeGreaterThan(5);
  expect(offsets().length).toBeLessThanOrEqual(3);
  expect(Math.max(...offsets())).toBeGreaterThan(99_000);
  // The first page is no longer watched, and will be forgotten.
  const first = queries.getQueryCache().find({ queryKey: ["messages", 10, 0] });
  expect(first?.getObserversCount()).toBe(0);
  expect(first?.gcTime).toBe(10_000);
});

test("Ctrl, Shift and Ctrl+A choose several messages", async () => {
  const calls = serve({ messages: { 10: many(500) } });
  render(<App client={client()} />);
  await messageOptions();

  fireEvent.click(screen.getByText("Subject 2"));
  fireEvent.click(screen.getByText("Subject 4"), { ctrlKey: true });
  expect(chosen()).toEqual(["Subject 2", "Subject 4"]);
  expect(await screen.findByText("2 messages selected.")).toBeTruthy();

  fireEvent.click(screen.getByText("Subject 6"), { shiftKey: true });
  await vi.waitFor(() =>
    expect(chosen()).toEqual(["Subject 4", "Subject 5", "Subject 6"]),
  );

  fireEvent.click(screen.getByText("Subject 1"));
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown", shiftKey: true });
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown", shiftKey: true });
  await vi.waitFor(() =>
    expect(chosen()).toEqual(["Subject 1", "Subject 2", "Subject 3"]),
  );

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "a", ctrlKey: true });
  expect(await screen.findByText("500 messages selected.")).toBeTruthy();
  expect(calls).toContainEqual({
    command: "query_message_ids",
    args: { folderId: 10, offset: 0, limit: 500 },
  });

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
  expect(await screen.findByText("Text of 3")).toBeTruthy();
});

test("End goes to the last message even when its page was not read", async () => {
  serve({ messages: { 10: many(5_000) } });
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "End" });
  expect(await screen.findByText("Text of 5000")).toBeTruthy();
  expect(chosen()).toEqual(["Subject 5000"]);
});

test("the choice stays on the same messages when new mail arrives above them", async () => {
  const inbox = many(300);
  serve({ messages: { 10: inbox } });
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.click(screen.getByText("Subject 3"));
  fireEvent.click(screen.getByText("Subject 5"), { ctrlKey: true });

  inbox.unshift(message(1001, "Newer"), message(1002, "Newest"));
  const event: Event = { kind: "changed", accounts: [], folders: [10], messages: [1001, 1002] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Newest")).toBeTruthy();
  expect(chosen()).toEqual(["Subject 3", "Subject 5"]);

  // The keyboard moves on from where the active message is now.
  fireEvent.keyDown(window, { key: "j" });
  await vi.waitFor(() => expect(chosen()).toEqual(["Subject 6"]));
});

const formatted: Opened = {
  kind: "ready",
  text: "Plain words",
  hasHtml: true,
  hasRemotePictures: true,
  attachments: [
    {
      id: 5,
      filename: "a.pdf",
      mimeType: "application/pdf",
      size: 2048,
      isInline: false,
      isViewable: true,
    },
    {
      id: 6,
      filename: "a.exe",
      mimeType: "application/pdf",
      size: 10,
      isInline: false,
      isViewable: false,
    },
    {
      id: 7,
      filename: "logo.png",
      mimeType: "image/png",
      size: 10,
      isInline: true,
      isViewable: true,
    },
  ],
};

test("formatted messages are shown in a frame without permissions", async () => {
  serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));

  const frame = () => screen.getByTitle("Message");
  await screen.findByTitle("Message");
  // Anything more would let the sender use the application.
  expect(frame().getAttribute("sandbox")).toBe("allow-popups");
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1");

  fireEvent.click(screen.getByRole("button", { name: "Show pictures" }));
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1?remote");
  fireEvent.click(screen.getByRole("button", { name: "Hide pictures" }));
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1");

  fireEvent.click(screen.getByRole("button", { name: "Show plain text" }));
  expect(screen.getByText("Plain words")).toBeTruthy();
  expect(screen.queryByTitle("Message")).toBeNull();
});

test("attachments can be opened if that is harmless, and saved", async () => {
  const calls = serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));

  fireEvent.click(await screen.findByRole("button", { name: "Open a.pdf" }));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "The file could not be written or opened.",
  );
  fireEvent.click(screen.getByRole("button", { name: "Save a.exe" }));
  expect(calls).toContainEqual({ command: "action_save_attachment", args: { attachmentId: 6 } });
  expect(screen.getByRole("button", { name: "Save a.pdf" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Open a.exe" })).toBeNull();
  expect(screen.queryByText("logo.png")).toBeNull();
});

test("a link is only opened after showing where it goes", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /Inbox/ });
  const link = { address: "https://evil.example/login", target: "evil.example" };
  const opened = () => calls.filter((call) => call.command === "action_open_link");

  await act(() => emit("link", link));
  const dialog = await screen.findByRole("dialog", { name: "Open this link?" });
  expect(within(dialog).getByText("evil.example")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(opened()).toEqual([]);

  await act(() => emit("link", link));
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  await vi.waitFor(() =>
    expect(opened()).toEqual([
      { command: "action_open_link", args: { address: "https://evil.example/login" } },
    ]),
  );
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("without accounts, one can be added", async () => {
  serve({ accounts: [] });
  render(<App client={client()} />);
  expect(await screen.findByText("No accounts yet.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Add account" }));
  const dialog = await screen.findByRole("dialog", { name: "Add account" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await vi.waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});
