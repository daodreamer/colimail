import type { Editor } from "@tiptap/core";
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import {
  act,
  cleanup,
  configure,
  createEvent,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { App } from "./App";
import type { AccountView } from "./bindings/AccountView";
import type { Event } from "./bindings/Event";
import type { FailureView } from "./bindings/FailureView";
import type { FolderView } from "./bindings/FolderView";
import type { Mailbox as MailboxName } from "./bindings/Mailbox";
import type { MailTarget } from "./bindings/MailTarget";
import type { MessageRow } from "./bindings/MessageRow";
import type { Opened } from "./bindings/Opened";
import type { OutboxEntry } from "./bindings/OutboxEntry";
import type { PrintRequest } from "./api";
import type { Preferences } from "./bindings/Preferences";
import type { SaveView } from "./bindings/SaveView";
import type { SignatureView } from "./bindings/SignatureView";
import type { StrayDraft } from "./bindings/StrayDraft";
import type { Targets } from "./bindings/Targets";
import type { Undoable } from "./bindings/Undoable";
import type { UndoneView } from "./bindings/UndoneView";
import type { UpdateState } from "./bindings/UpdateState";
import { OFFER_MS } from "./components/undo-notice";
import { SAVING_EVENT } from "./components/unsaved-files";
import { UPDATE_EVENT } from "./components/updates";
import { OPEN_EVENT } from "./mail-target";
import { SIGNATURE_EVENT } from "./signature-request";
import { motion } from "./motion";
import { READ_DELAY_MS } from "./panes/MessageCard";
import { MAIL_EVENT } from "./queries";
import { SEARCH_DELAY_MS } from "./search";
import { reloadSettings, updateSettings } from "./settings";

// A busy computer takes several times as long. Nothing here waits for longer than it has to.
vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

beforeEach(() => {
  // Tests run in English unless they change it, whatever the machine's language.
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  vi.useRealTimers();
  telling.forEach(clearTimeout);
  telling = [];
  cleanup();
  // They belong to the page, not to React, and on a busy computer they are still on their way. The next
  // test would find the texts on them and click there.
  for (const card of document.querySelectorAll("[data-flying]")) {
    card.remove();
  }
  // The application stops listening asynchronously, which needs the mocks.
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  // Also if the test has failed. Otherwise everything would move in all that follow.
  vi.unstubAllGlobals();
  localStorage.clear();
  document.documentElement.className = "";
});

// The application listens for events in every test.
const events = { shouldMockEvents: true };

// Retrying would make failures take seconds.
const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });

function account(
  state: AccountView["status"]["state"],
  code: string | null = null,
  id = 1,
): AccountView {
  return {
    id,
    email: `${"abc"[id - 1]}@example.com`,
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
    canChange: change.role === undefined,
    canContain: change.role === undefined || change.role === "inbox",
    unread: 0,
    messages: 0,
    ...change,
  };
}

function message(id: number, subject: string, change: Partial<MessageRow> = {}): MessageRow {
  return {
    id,
    accountId: 1,
    threadId: id,
    threadSize: 1,
    receivedAt: 1_700_000_000 - id,
    subject,
    from: [{ name: `Sender ${id}`, email: `s${id}@example.com` }],
    to: [],
    toCount: 0,
    cc: [],
    ccCount: 0,
    isOutgoing: false,
    isJunk: false,
    preview: null,
    hasAttachments: false,
    seen: true,
    flagged: false,
    answered: false,
    draft: false,
    folders: [],
    ...change,
  };
}

type Mailbox = {
  accounts?: AccountView[];
  folders?: FolderView[];
  messages?: Record<number, MessageRow[]>;
  opened?: (id: number, trusted: readonly string[]) => Opened;
  conversation?: (id: number) => MessageRow[];
  search?: (query: string, accountId: number | null) => MessageRow[];
  failures?: () => FailureView[];
  /** Attachments that are saved together. */
  saves?: () => SaveView[];
  /** Commands about them. */
  save?: (command: string, args: Record<string, unknown>) => unknown;
  strays?: StrayDraft[] | (() => StrayDraft[]);
  outbox?: () => OutboxEntry[];
  update?: () => UpdateState;
  /** Answers the commands that change folders, or fails with what it throws. */
  changeFolder?: (command: string, args: Record<string, unknown>) => unknown;
  /** What the user has just clicked in a notification. */
  target?: MailTarget;
  signatures?: SignatureView[];
  signatureRequest?: number;
  /** What the system answers when starting with the computer is turned on or off. */
  setAutostart?: () => void;
  /** How many messages are gone for good if they are deleted now. */
  final?: (targets: Targets) => number;
  undoable?: () => Undoable | null;
  undo?: () => UndoneView | null;
  /** Called when messages are archived. The command takes as long as what it returns. */
  archive?: (targets: Targets) => Promise<unknown> | void;
  /** What is removed stays in the lists all the same, as in "All mail" at Gmail. */
  stays?: boolean;
  /** Once something was removed, no list can be read any more, as if the computer were very busy. */
  isStuck?: boolean;
};

/** The messages of a mailbox, where the inbox of an account has ten times its ID. */
function inMailbox({ accounts = [], messages = {} }: Mailbox, asked: MailboxName): MessageRow[] {
  if (asked.kind === "folder") {
    return messages[asked.id] ?? [];
  }
  return accounts
    .flatMap(({ id }) => messages[id * 10] ?? [])
    .sort((a, b) => b.receivedAt - a.receivedAt);
}

const PREFERENCES: Preferences = {
  notify: true,
  notifyDetails: true,
  notifySound: "wings",
  checkUpdates: true,
  showPictures: true,
  composeFont: "Arial",
  composeFontKind: "sans-serif",
  composeSize: 14,
};

/** Events that are still to come. */
let telling: ReturnType<typeof setTimeout>[] = [];

/** Answers the commands from a small mailbox, and records them. */
function serve(mailbox: Mailbox = {}) {
  const calls: { command: string; args: unknown }[] = [];
  let preferences: Preferences = { ...PREFERENCES };
  let autostart = false;
  let { signatures = [] } = mailbox;
  let trusted: string[] = [];
  /** Messages that are not in these folders any more. Rust has saved that when a command ends. */
  const gone = new Set<string>();
  const inList = (asked: MailboxName) =>
    inMailbox(mailbox, asked).filter((row) => !gone.has(`${asked.kind === "folder" ? asked.id : row.accountId * 10}/${row.id}`));
  const takeAway = (targets: Targets) => {
    const { ids, kind } = targets;
    const shown = targets.mailbox;
    const folders = shown?.kind === "folder" ? [shown.id] : Object.keys(mailbox.messages ?? {}).map(Number);
    if (mailbox.stays) {
      return;
    }
    for (const id of folders) {
      for (const row of mailbox.messages?.[id] ?? []) {
        if (ids.includes(kind === "conversations" ? row.threadId : row.id)) {
          gone.add(`${id}/${row.id}`);
        }
      }
    }
    // It tells the page a little later.
    const event: Event = { kind: "changed", accounts: [], folders, messages: [] };
    telling.push(setTimeout(() => void emit(MAIL_EVENT, event), 100));
  };
  mockConvertFileSrc("windows");
  mockIPC((command, args) => {
    calls.push({ command, args });
    const input = args as Record<string, number>;
    const { mailbox: asked } = args as { mailbox: MailboxName };
    switch (command) {
      case "query_app_version":
        return "1.2.3";
      case "query_accounts":
        return mailbox.accounts ?? [account("up_to_date")];
      case "query_folders":
        return (
          mailbox.folders?.filter((item) => item.accountId === input.accountId) ?? [
            folder(10, "INBOX", { role: "inbox" }),
          ]
        );
      case "query_messages": {
        if (mailbox.isStuck && gone.size > 0) {
          return new Promise(() => {});
        }
        const all = inList(asked);
        const offset = input.offset as number;
        const rows = all.slice(offset, offset + (input.limit as number));
        return { offset, rows, total: all.length };
      }
      case "query_message_ids": {
        const all = inList(asked);
        const offset = input.offset as number;
        return all.slice(offset, offset + (input.limit as number)).map((row) => row.id);
      }
      case "query_conversation":
        return mailbox.conversation?.(input.messageId as number) ?? [];
      case "query_message":
        return (
          mailbox.opened?.(input.messageId as number, trusted) ?? {
            kind: "ready",
            text: `Text of ${input.messageId}`,
            hasHtml: false,
            remotePictures: { kind: "none" },
            attachments: [],
            recipients: { to: [], cc: [], bcc: [] },
          }
        );
      case "query_account_settings":
        return { kind: "oauth", provider: "gmail", displayName: null };
      case "query_protection":
        return { locked: false, hasPassword: false, waitSeconds: 0 };
      case "query_old_drafts":
        return null;
      case "query_quitting":
        return false;
      case "action_use_language":
      case "action_request_quit":
        return null;
      case "query_signatures":
        return signatures;
      case "action_set_signature": {
        const { signature } = args as { signature: SignatureView };
        signatures = [signature, ...signatures.filter((one) => one.accountId !== signature.accountId)];
        return null;
      }
      case "action_take_signature_request": {
        const { signatureRequest = null } = mailbox;
        mailbox.signatureRequest = undefined;
        return signatureRequest;
      }
      case "action_take_target": {
        const { target = null } = mailbox;
        mailbox.target = undefined;
        return target;
      }
      case "query_missing": {
        const { conversations, ids } = args as { conversations: boolean; ids: number[] };
        const rows = asked && inList(asked);
        const here = rows && new Set(rows.map((row) => (conversations ? row.threadId : row.id)));
        return ids.filter((id) => here && !here.has(id));
      }
      case "query_position": {
        const index = inList(asked).findIndex((row) => row.id === input.messageId);
        return index === -1 ? null : index;
      }
      case "query_preferences":
        return preferences;
      case "action_change_preferences":
        ({ preferences } = args as { preferences: Preferences });
        return null;
      case "query_fonts":
        return [
          { family: "Arial", chineseName: null, kind: "sans-serif", isChinese: false, stack: "Arial" },
          { family: "SimSun", chineseName: "宋体", kind: "serif", isChinese: true, stack: "SimSun" },
        ];
      case "query_trusted_senders":
        return trusted;
      case "action_trust_sender":
        trusted = [...trusted, (args as { address: string }).address].sort();
        return null;
      case "action_distrust_sender":
        trusted = trusted.filter((address) => address !== (args as { address: string }).address);
        return null;
      case "query_autostart":
        return autostart;
      case "action_set_autostart":
        mailbox.setAutostart?.();
        autostart = (args as { enabled: boolean }).enabled;
        return null;
      case "query_outbox":
        return mailbox.outbox?.() ?? [];
      case "query_stray_drafts":
        return (typeof mailbox.strays === "function" ? mailbox.strays() : mailbox.strays) ?? [];
      case "query_update":
        return mailbox.update?.() ?? { kind: "unknown" };
      case "query_failures":
        return mailbox.failures?.() ?? [];
      case "query_saves":
        return mailbox.saves?.() ?? [];
      case "action_save_attachments":
      case "action_save_again":
      case "action_dismiss_save":
        return mailbox.save?.(command, args as Record<string, unknown>) ?? null;
      case "action_delete": {
        const { targets, forGood } = args as { targets: Targets; forGood: boolean };
        const messages = mailbox.final?.(targets) ?? 0;
        if (messages > 0 && !forGood) {
          return { kind: "confirm", messages };
        }
        takeAway(targets);
        return { kind: "done" };
      }
      case "action_create_folder":
      case "action_rename_folder":
      case "action_delete_folder":
      case "query_folder_deletion":
        return mailbox.changeFolder?.(command, args as Record<string, unknown>) ?? null;
      case "action_archive":
      case "action_junk":
      case "action_move": {
        const { targets } = args as { targets: Targets };
        const work = command === "action_archive" ? mailbox.archive?.(targets) : undefined;
        const end = () => {
          takeAway(targets);
          return null;
        };
        return work ? work.then(end) : end();
      }
      case "query_undo":
        return mailbox.undoable?.() ?? null;
      case "action_undo":
        gone.clear();
        return mailbox.undo?.() ?? null;
      case "action_mark":
      case "action_retry_failure":
      case "action_dismiss_failure":
      case "action_sync_now":
      case "action_open_link":
      case "action_compose":
      case "action_answer":
        return null;
      case "action_open_attachment":
        throw { code: "file_failed" };
      case "action_save_attachment":
        return true;
    }
    if (command === "query_search") {
      const { query, accountId } = args as { query: string; accountId: number | null };
      const ids = (mailbox.search?.(query, accountId) ?? []).map((row) => row.id);
      return { ids: ids.slice(0, 10_000), hasMore: ids.length > 10_000 };
    }
    if (command === "query_rows") {
      const { ids } = args as { ids: number[] };
      const all = new Map((mailbox.search?.("", null) ?? []).map((row) => [row.id, row]));
      return ids.flatMap((id) => all.get(id) ?? []);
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
  const inbox = screen.getByRole("button", { name: /^Inbox(?! actions)/ });
  expect(inbox.getAttribute("aria-current")).toBe("page");
  expect(inbox.textContent).toContain("2 unread");
  expect(screen.getByText("Up to date")).toBeTruthy();
  expect(screen.getByText("No message selected")).toBeTruthy();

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
  expect(screen.getByText("No message selected")).toBeTruthy();
});

test("shows that a message is downloading, then its text when an event says it changed", async () => {
  let ready = false;
  serve({
    messages: { 10: [message(1, "Big")] },
    opened: () =>
      ready
        ? { kind: "ready", text: "Finally", hasHtml: false, remotePictures: { kind: "none" }, attachments: [], recipients: { to: [], cc: [], bcc: [] } }
        : { kind: "downloading" },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Big"));
  expect(await screen.findByText("Downloading…")).toBeTruthy();

  ready = true;
  const event: Event = { kind: "changed", accounts: [], folders: [], messages: [1] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Finally")).toBeTruthy();
});

test("explains a failed download in words", async () => {
  serve({ messages: { 10: [message(1, "Lost")] }, opened: () => ({ kind: "downloading" }) });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Lost"));
  await screen.findByText("Downloading…");

  const event: Event = {
    kind: "download_failed",
    messageId: 1,
    error: { code: "server_unavailable" },
  };
  await act(() => emit(MAIL_EVENT, event));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Failed to download message: Server unavailable",
  );
});

test("says why the proxy keeps pictures away, and tries again", async () => {
  const opened: Opened = {
    kind: "ready",
    text: "Hi",
    hasHtml: true,
    remotePictures: { kind: "shown" },
    attachments: [],
    recipients: { to: [], cc: [], bcc: [] },
  };
  serve({ messages: { 10: [message(1, "News")] }, opened: () => opened });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("News"));
  const frame = await screen.findByTitle("Message");
  const event: Event = { kind: "pictures_failed", messageId: 1, error: { code: "proxy_unknown" } };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Images not loaded: System proxy unusable")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(screen.queryByText(/^Images not loaded/)).toBeNull());
  expect(screen.getByTitle("Message")).not.toBe(frame);
  expect(document.activeElement?.tagName).toBe("ARTICLE");
});

test("shows the reason when an account has trouble", async () => {
  serve({ accounts: [account("login_required", "login_refused")] });
  render(<App client={client()} />);
  const status = await screen.findByText(/^Sign-in required/);
  expect(status.textContent).toContain("Authentication failed");
  // Not only for screen readers or under the mouse.
  expect(status.classList.contains("sr-only")).toBe(false);
  expect(heading("a@example.com").getAttribute("aria-describedby")).toBe(status.id);
});

/** The button with the address of an account. */
const heading = (email: string) =>
  within(screen.getByRole("heading", { level: 2, name: new RegExp(`^${email}`) })).getByRole("button");
const storedFolds = () =>
  JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").collapsedAccounts ?? [];

test("accounts with the same name can be told apart", async () => {
  const named = (id: number) => ({ ...account("up_to_date", null, id), displayName: "Lin" });
  serve({ ...twoAccounts, accounts: [named(1), named(2)] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const names = screen.getAllByRole("heading", { level: 2 }).map((item) => item.textContent);
  expect(names).toEqual(["a@example.com", "b@example.com"]);
  expect(heading("b@example.com").title).toBe("b@example.com");
});

test("the folders of an account fold up, stay so, and F6 still gets to the open one", async () => {
  serve(twoAccounts);
  const first = render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Work(?! actions)/ }));
  await screen.findByText("Five");
  const folders = () =>
    document.getElementById(heading("b@example.com").getAttribute("aria-controls") ?? "");
  expect(heading("b@example.com").getAttribute("aria-expanded")).toBe("true");
  expect(heading("b@example.com").textContent).not.toContain("unread");
  expect(folders()?.inert).toBe(false);

  fireEvent.click(heading("b@example.com"));
  expect(heading("b@example.com").getAttribute("aria-expanded")).toBe("false");
  expect(heading("b@example.com").textContent).toContain("3 unread");
  expect(heading("b@example.com").getAttribute("aria-current")).toBe("true");
  expect(folders()?.inert).toBe(true);
  expect(folders()?.style.height).toBe("0px");
  expect(heading("a@example.com").getAttribute("aria-expanded")).toBe("true");
  expect(storedFolds()).toEqual([2]);
  // The folder is still open, and the pane gives the focus to what can take it.
  expect(screen.getByText("Five")).toBeTruthy();
  screen.getByRole("listbox").focus();
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement).toBe(heading("b@example.com"));

  first.unmount();
  reloadSettings();
  render(<App client={client()} />);
  await screen.findByText("One");
  expect(folders()?.inert).toBe(true);
  expect(folders()?.style.height).toBe("0px");
  fireEvent.click(heading("b@example.com"));
  expect(folders()?.inert).toBe(false);
  expect(folders()?.style.height).toBe("");
  expect(storedFolds()).toEqual([]);
});

test("reads accounts again when an event says they changed", async () => {
  let state: AccountView["status"]["state"] = "syncing";
  serve({ accounts: [] });
  mockIPC(
    (command) => {
      if (command === "query_accounts") {
        return [account(state)];
      }
      if (command === "query_start_problem" || command === "query_update") {
        return null;
      }
      if (["query_folders", "query_failures", "query_saves", "query_stray_drafts", "query_outbox"].includes(command)) {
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
  expect(await screen.findByText("Colimail not responding, restart it")).toBeTruthy();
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
  expect(await screen.findByText(/restart Colimail$/)).toBeTruthy();
  expect(error).toHaveBeenCalled();
});

test("switches to Chinese and to the dark theme, and remembers both", async () => {
  const calls = serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));

  const language = within(screen.getByRole("radiogroup", { name: "Language" }));
  expect(language.getByRole<HTMLInputElement>("radio", { name: "English" }).checked).toBe(true);
  fireEvent.click(language.getByRole("radio", { name: "中文" }));
  expect(await screen.findByText("无邮件")).toBeTruthy();
  expect(screen.getByRole("button", { name: /^收件箱/ })).toBeTruthy();
  expect(document.documentElement.lang).toBe("zh-CN");
  // The tray follows.
  const reported = calls.filter(({ command }) => command === "action_use_language");
  expect(reported.map(({ args }) => args)).toEqual([{ language: "en" }, { language: "zh" }]);

  const theme = within(screen.getByRole("radiogroup", { name: "主题" }));
  fireEvent.click(theme.getByRole("radio", { name: "深色" }));
  expect(theme.getByRole<HTMLInputElement>("radio", { name: "深色" }).checked).toBe(true);
  expect(document.documentElement.classList.contains("dark")).toBe(true);
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}")).toMatchObject({
    language: "zh",
    theme: "dark",
  });
});

test("the font of new messages can be any font of the computer", async () => {
  const calls = serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const list = (name: string) => screen.getByRole<HTMLSelectElement>("combobox", { name });
  await screen.findByRole("option", { name: "SimSun" });
  await waitFor(() => expect(list("Default font").value).toBe("Arial"));
  fireEvent.change(list("Default font"), { target: { value: "SimSun" } });
  fireEvent.change(list("Default font size"), { target: { value: "16" } });
  await waitFor(() => expect(list("Default font size").value).toBe("16"));
  const changes = calls.filter(({ command }) => command === "action_change_preferences");
  expect(changes.at(-1)?.args).toEqual({
    preferences: { ...PREFERENCES, composeFont: "SimSun", composeFontKind: "serif", composeSize: 16 },
  });
});

test("notifications and starting with the computer can be changed", async () => {
  const mailbox: Mailbox = { messages: { 10: [] } };
  const calls = serve(mailbox);
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const box = (name: string) => screen.getByRole<HTMLInputElement>("switch", { name });
  await waitFor(() => expect(box("New mail notifications").checked).toBe(true));

  fireEvent.click(box("Show sender and subject"));
  fireEvent.click(box("New mail notifications"));
  await waitFor(() => expect(box("Show sender and subject").disabled).toBe(true));
  const changes = calls.filter(({ command }) => command === "action_change_preferences");
  expect(changes.map(({ args }) => args)).toEqual([
    { preferences: { ...PREFERENCES, notifyDetails: false } },
    { preferences: { ...PREFERENCES, notify: false, notifyDetails: false } },
  ]);

  const autostart = () => box("Start at login");
  expect(autostart().checked).toBe(false);
  fireEvent.click(autostart());
  await waitFor(() => expect(autostart().checked).toBe(true));
  // What the system does not accept is not shown as if it had.
  mailbox.setAutostart = () => {
    throw { code: "autostart_failed" };
  };
  fireEvent.click(autostart());
  expect(await screen.findByText("Failed to change startup setting")).toBeTruthy();
  await waitFor(() => expect(autostart().checked).toBe(true));

  fireEvent.click(screen.getByRole("button", { name: "Quit Colimail" }));
  await waitFor(() =>
    expect(calls.some(({ command }) => command === "action_request_quit")).toBe(true),
  );
});

test.each([
  ["Windows NT 10.0; Win64; x64", { ctrlKey: true }],
  ["Macintosh; Intel Mac OS X 10_15_7", { metaKey: true }],
])("the sound of new messages can be chosen and is played once: %s", async (system, modifier) => {
  const agent = vi.spyOn(navigator, "userAgent", "get");
  agent.mockReturnValue(`Mozilla/5.0 (${system})`);
  const calls = serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ...modifier });
  const sounds = screen.getByRole<HTMLFieldSetElement>("radiogroup", { name: "Sound" });
  const sound = (name: string) =>
    within(sounds).getByRole<HTMLInputElement>("radio", { name });
  await waitFor(() => expect(sound("Wings").checked).toBe(true));
  const of = (name: string) =>
    calls.filter(({ command }) => command === name).map(({ args }) => args);
  // It is only played when somebody chooses it.
  expect(of("action_play_sound")).toEqual([]);

  fireEvent.click(sound("Hummingbird"));
  await waitFor(() => expect(sound("Hummingbird").checked).toBe(true));
  await waitFor(() => expect(of("action_play_sound")).toEqual([{ sound: "bird" }]));
  expect(of("action_change_preferences")).toEqual([
    { preferences: { ...PREFERENCES, notifySound: "bird" } },
  ]);

  const notify = screen.getByRole("switch", { name: "New mail notifications" });
  expect(sounds.disabled).toBe(false);
  fireEvent.click(notify);
  await waitFor(() => expect(sounds.disabled).toBe(true));
  expect(sound("Hummingbird").checked).toBe(true);
});

test("on Linux, the sound of new messages is that of the desktop", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (X11; Linux x86_64)");
  serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  await screen.findByRole("switch", { name: "New mail notifications" });
  expect(screen.queryByRole("radiogroup", { name: "Sound" })).toBeNull();
});

test("a click on a notification chooses its message", async () => {
  const mailbox: Mailbox = {
    accounts: [account("up_to_date"), account("up_to_date", null, 2)],
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(20, "INBOX", { accountId: 2, role: "inbox" }),
      folder(21, "Work", { accountId: 2 }),
    ],
    messages: { 10: [message(1, "One")], 20: [message(2, "Two"), message(3, "Three")] },
    // The window was opened by the click.
    target: { accountId: 2, messageId: 3 },
  };
  serve(mailbox);
  render(<App client={client()} />);
  const selected = () =>
    screen
      .queryAllByRole("option", { selected: true })
      .map((option) => option.textContent)
      .join();
  await waitFor(() => expect(selected()).toContain("Three"));

  // It is already open the next time.
  const click = async (target: MailTarget) => {
    mailbox.target = target;
    await act(() => emit(OPEN_EVENT));
  };
  await click({ accountId: 2, messageId: 2 });
  await waitFor(() => expect(selected()).toContain("Two"));
  await click({ accountId: 1, messageId: 1 });
  await waitFor(() => expect(selected()).toContain("One"));
  // Several, or one that is gone, only open the list.
  await click({ accountId: null, messageId: null });
  await waitFor(() => expect(screen.getAllByRole("option", { selected: false }).length).toBe(3));
  await click({ accountId: 2, messageId: 99 });
  await waitFor(() => expect(screen.queryByText("One")).toBeNull());
  expect(selected()).toBe("");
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

test("a message is started from the account that is open, with a button or keys", async () => {
  const calls = serve();
  render(<App client={client()} />);
  const started = () => calls.filter(({ command }) => command === "action_compose");
  // The inbox of the only account opens by itself.
  await waitFor(() => expect(calls.some(({ command }) => command === "query_messages")).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: "New message" }));
  fireEvent.keyDown(document.body, { key: "c" });
  fireEvent.keyDown(document.body, { key: "n", ctrlKey: true });
  // Copying is not a shortcut of ours.
  fireEvent.keyDown(document.body, { key: "c", ctrlKey: true });
  expect(started().map(({ args }) => args)).toEqual(Array(3).fill({ accountId: 1 }));
});

test("without an account there is nothing to write with", async () => {
  const calls = serve({ accounts: [] });
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Welcome to Colimail" });
  expect(screen.queryByRole("button", { name: "New message" })).toBeNull();
  fireEvent.keyDown(document.body, { key: "c" });
  expect(calls.some(({ command }) => command === "action_compose")).toBe(false);
});

test("a setting changed in another window applies here too", async () => {
  serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "New message" });
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "zh" }));
  act(() => {
    window.dispatchEvent(new StorageEvent("storage", { key: "colimail.settings" }));
  });
  expect(await screen.findByRole("button", { name: "写信" })).toBeTruthy();
});

test("? lists the shortcuts, and F9 checks the open account for mail", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /^Inbox(?! actions)/ });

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
  const inbox = screen.getByRole("button", { name: /^Inbox(?! actions)/ });
  inbox.focus();

  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement?.textContent).toBe("No message selected");
  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(inbox);
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement?.textContent).toBe("No message selected");
});

test("the pane widths can be changed from the keyboard and are remembered", async () => {
  serve();
  render(<App client={client()} />);
  const handle = await screen.findByRole("separator", { name: "Resize folder pane" });
  expect(handle.getAttribute("aria-valuenow")).toBe("224");
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(handle.getAttribute("aria-valuenow")).toBe("240");
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").sidebarWidth).toBe(240);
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
  // Taller than browsers allow at 76 pixels a row, so the list is scaled.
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
  const first = queries.getQueryCache().find({ queryKey: ["messages", 10, "conversations", 0] });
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
  expect(await screen.findByText("2 conversations selected")).toBeTruthy();

  fireEvent.click(screen.getByText("Subject 6"), { shiftKey: true });
  await waitFor(() =>
    expect(chosen()).toEqual(["Subject 4", "Subject 5", "Subject 6"]),
  );

  fireEvent.click(screen.getByText("Subject 1"));
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown", shiftKey: true });
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown", shiftKey: true });
  await waitFor(() =>
    expect(chosen()).toEqual(["Subject 1", "Subject 2", "Subject 3"]),
  );

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "a", ctrlKey: true });
  expect(await screen.findByText("500 conversations selected")).toBeTruthy();
  expect(calls).toContainEqual({
    command: "query_message_ids",
    args: { mailbox: { kind: "folder", id: 10 }, conversations: true, offset: 0, limit: 500 },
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
  await waitFor(() => expect(chosen()).toEqual(["Subject 6"]));
});

const formatted: Opened = {
  kind: "ready",
  text: "Plain words",
  hasHtml: true,
  remotePictures: { kind: "blocked", reason: "unconfirmed", sender: "s1@example.com" },
  recipients: { to: [], cc: [], bcc: [] },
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

  fireEvent.click(screen.getByRole("button", { name: "Show once" }));
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1?remote");
  fireEvent.click(screen.getByRole("button", { name: "Hide images" }));
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1");

  chooseInCard("Show plain text");
  expect(screen.getByText("Plain words")).toBeTruthy();
  expect(screen.queryByTitle("Message")).toBeNull();
  chooseInCard("Show formatting");
  expect(frame()).toBeTruthy();
});

test("pictures are shown at once unless something is suspicious", async () => {
  const blocked = { ...formatted, remotePictures: { kind: "blocked", reason: "junk", sender: null } };
  const calls = serve({
    messages: { 10: [message(1, "Offer"), message(2, "News"), message(3, "Junk")] },
    opened: (id, trusted) =>
      id === 3
        ? (blocked as Opened)
        : id === 2 || trusted.includes("s1@example.com")
          ? ({ ...formatted, remotePictures: { kind: "shown" } } as Opened)
          : formatted,
  });
  render(<App client={client()} />);
  const address = async (id: number) => {
    const frame = await screen.findByTitle("Message");
    await waitFor(() => expect(frame.isConnected).toBe(true));
    return screen.getByTitle("Message").getAttribute("src")?.replace(`http://mail.localhost/message/${id}`, "");
  };
  fireEvent.click(await screen.findByText("News"));
  expect(await address(2)).toBe("?remote");
  expect(screen.queryByRole("button", { name: /images|once|Trust/ })).toBeNull();

  // Trusting would not help there.
  fireEvent.click(screen.getByText("Junk"));
  expect(await screen.findByText("Junk mail, images hidden")).toBeTruthy();
  expect(await address(3)).toBe("");
  expect(screen.queryByRole("button", { name: "Trust this sender" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show once" }));
  expect(await address(3)).toBe("?remote");

  fireEvent.click(screen.getByText("Offer"));
  expect(await screen.findByText("Sender not verified, images hidden")).toBeTruthy();
  expect(await address(1)).toBe("");
  const trust = screen.getByRole("button", { name: "Trust this sender" });
  trust.focus();
  fireEvent.click(trust);
  await waitFor(async () => expect(await address(1)).toBe("?remote"));
  expect(calls.filter(({ command }) => command === "action_trust_sender").map(({ args }) => args)).toEqual([
    { address: "s1@example.com" },
  ]);
  expect(screen.queryByRole("button", { name: "Trust this sender" })).toBeNull();
  await waitFor(() => expect(document.activeElement?.tagName).toBe("ARTICLE"));

  // The settings can take it back, which applies to the message that is open.
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const remove = await screen.findByRole("button", { name: "Remove s1@example.com" });
  remove.focus();
  fireEvent.click(remove);
  await waitFor(async () => expect(await address(1)).toBe(""));
  await waitFor(() => expect(screen.queryByText("Trusted senders")).toBeNull());
  const automatic = screen.getByRole("switch", { name: "Show images automatically" });
  expect(document.activeElement).toBe(automatic);
  fireEvent.click(automatic);
  await waitFor(() => {
    const [change] = calls.filter(({ command }) => command === "action_change_preferences");
    expect(change?.args).toMatchObject({ preferences: { notify: true, showPictures: false } });
  });
});

/** Opens the menu of the message that is read. */
function openCardMenu(): HTMLElement {
  fireEvent.click(screen.getByRole("button", { name: "More actions" }));
  return screen.getByRole("menu");
}
function chooseInCard(name: string): void {
  fireEvent.click(within(openCardMenu()).getByRole("menuitem", { name }));
}

test("the focus can be seen in a formatted message if a key has led there", async () => {
  serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));
  const frame = await screen.findByTitle("Message");
  const shows = () => frame.parentElement?.hasAttribute("data-focused");
  const enter = () => {
    // What browsers do: the frame is the active element, and the window has lost the focus.
    Object.defineProperty(document, "activeElement", { value: frame, configurable: true });
    fireEvent.blur(window);
  };
  // With the mouse.
  enter();
  expect(shows()).toBe(false);
  fireEvent.keyDown(window, { key: "Tab" });
  enter();
  expect(shows()).toBe(true);
  // The last Tab leaves the page, which then has the focus without any element.
  fireEvent.focus(window);
  expect(shows()).toBe(false);
  // Tab went to something else first, and then the frame was clicked.
  fireEvent.keyDown(window, { key: "Tab" });
  fireEvent.focusIn(screen.getByRole("listbox"));
  enter();
  expect(shows()).toBe(false);
  delete (document as { activeElement?: unknown }).activeElement;
});

test("attachments can be opened if that is harmless, and saved", async () => {
  const calls = serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));

  fireEvent.click(await screen.findByRole("button", { name: "Open a.pdf" }));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "File access failed",
  );
  fireEvent.click(screen.getByRole("button", { name: "Save a.exe" }));
  expect(calls).toContainEqual({ command: "action_save_attachment", args: { attachmentId: 6 } });
  expect(screen.getByRole("button", { name: "Save a.pdf" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Open a.exe" })).toBeNull();
  expect(screen.queryByText("logo.png")).toBeNull();
});

const saving = (change: Partial<SaveView> = {}): SaveView => ({
  id: 9,
  messageId: 1,
  isRunning: false,
  done: 0,
  total: 2,
  failed: [],
  ...change,
});

test("all attachments are saved together, once, while the user goes on", async () => {
  let saves: SaveView[] = [];
  let end = (_result: unknown) => {};
  const calls = serve({
    messages: { 10: [message(1, "Offer"), message(2, "Other")] },
    opened: (id) => (id === 1 ? formatted : { ...formatted, attachments: formatted.kind === "ready" ? formatted.attachments.slice(0, 1) : [] }),
    saves: () => saves,
    save: () => new Promise((resolve) => (end = resolve)),
  });
  const started = () => calls.filter(({ command }) => command === "action_save_attachments");
  const change = (next: SaveView[]) => {
    saves = next;
    return act(() => emit(SAVING_EVENT));
  };
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));
  const button = await screen.findByRole("button", { name: "Save all" });
  button.focus();
  fireEvent.click(button);
  fireEvent.click(button);
  // Pictures in the text are not listed, so they are not meant.
  expect(started()).toEqual([
    { command: "action_save_attachments", args: { messageId: 1, attachmentIds: [5, 6] } },
  ]);

  await change([saving({ isRunning: true, done: 1 })]);
  await waitFor(() => expect(button.textContent).toBe("Saving 1 of 2"));
  expect(button.getAttribute("aria-disabled")).toBe("true");
  expect(document.activeElement).toBe(button);
  // Of a single one, there is nothing to save together.
  fireEvent.click(screen.getByText("Other"));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Save a.exe" })).toBeNull());
  expect(screen.queryByRole("button", { name: /^Sav(e all|ing)/ })).toBeNull();
  // It goes on, and is not started again.
  fireEvent.click(screen.getAllByText("Offer")[0] as HTMLElement);
  fireEvent.click(await screen.findByRole("button", { name: "Saving 1 of 2" }));
  expect(started()).toHaveLength(1);
  await act(async () => end({ saved: 2, failed: 0 }));
  await change([]);

  fireEvent.click(await screen.findByRole("button", { name: "Save all" }));
  await act(async () => end({ saved: 2, failed: 0 }));
  expect(await screen.findByText("Attachments saved: 2")).toBeTruthy();
  expect(started()).toHaveLength(2);
  // The user has changed their mind.
  fireEvent.click(screen.getByRole("button", { name: "Save all" }));
  await act(async () => end(null));
  expect(screen.queryByText("Attachments saved: 2")).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a notice says which attachments were not saved, and saves only those", async () => {
  const failed = [
    { name: "a.pdf", code: "disk_full" },
    { name: null, code: "disk_full" },
    { name: "a.exe", code: "directory_missing" },
  ];
  let saves = [saving({ failed })];
  let end = (_result: unknown) => {};
  const calls = serve({
    messages: { 10: [message(1, "Offer")] },
    saves: () => saves,
    save: () => new Promise((resolve) => (end = resolve)),
  });
  const again = () => calls.filter(({ command }) => command.startsWith("action_save_again"));
  const change = (next: SaveView[]) => {
    saves = next;
    return act(() => emit(SAVING_EVENT));
  };
  render(<App client={client()} />);
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toBe(
    "Attachments not saved (3): Disk full, Destination folder not found",
  );
  const names = (reason: string) =>
    within(screen.getByRole("list", { name: reason })).getAllByRole("listitem").map((item) => item.textContent);
  expect(names("Disk full")).toEqual(["a.pdf", "Unnamed file"]);
  expect(names("Destination folder not found")).toEqual(["a.exe"]);
  const retry = screen.getByRole("button", { name: "Retry" });
  retry.focus();
  fireEvent.click(retry);
  fireEvent.click(retry);
  fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  expect(again()).toEqual([{ command: "action_save_again", args: { id: 9, elsewhere: false } }]);
  await change([saving({ isRunning: true, done: 1, total: 3, failed })]);
  await waitFor(() => expect(retry.textContent).toBe("Saving 1 of 3"));
  expect(document.activeElement).toBe(retry);
  expect(screen.queryByRole("alert")).toBeNull();
  await act(async () => end({ saved: 2, failed: 1 }));
  await change([saving({ failed: failed.slice(2) })]);
  // It is a new one, which is said again.
  expect((await screen.findByRole("alert")).textContent).toContain("not saved (1)");

  fireEvent.click(screen.getByRole("button", { name: "Choose another folder…" }));
  expect(again()[1]?.args).toEqual({ id: 9, elsewhere: true });
  await act(async () => end({ saved: 1, failed: 0 }));
  await change([]);
  await waitFor(() => expect(screen.queryByText(/not saved/)).toBeNull());
});

test("a link is only opened after showing where it goes", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /^Inbox(?! actions)/ });
  const link = { address: "https://evil.example/login", target: "evil.example", isMail: false };
  const opened = () => calls.filter((call) => call.command === "action_open_link");

  await act(() => emit("link", link));
  const dialog = await screen.findByRole("dialog", { name: "Open link?" });
  expect(within(dialog).getByText("evil.example")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(opened()).toEqual([]);

  await act(() => emit("link", link));
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  await waitFor(() =>
    expect(opened()).toEqual([
      { command: "action_open_link", args: { address: "https://evil.example/login" } },
    ]),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("a message is printed as it is shown", async () => {
  const calls = serve({
    folders: [folder(10, "INBOX", { role: "inbox" })],
    messages: { 10: [message(1, "Hello")] },
  });
  render(<App client={client()} />);
  await screen.findByText("Hello");
  const printed = () =>
    calls.filter(({ command }) => command === "action_print").map(({ args }) => args);
  // Nothing is shown yet.
  fireEvent.keyDown(document.body, { key: "p", ctrlKey: true });
  expect(printed()).toEqual([]);
  fireEvent.click(screen.getByText("Hello"));
  await screen.findByText("Text of 1");
  const more = await screen.findByRole("button", { name: "More actions" });
  fireEvent.click(more);
  fireEvent.click(await screen.findByRole("menuitem", { name: "Print…" }));
  await waitFor(() => expect(printed().length).toBe(1));
  const { request } = printed()[0] as { request: PrintRequest };
  expect(request.lines[0]?.[0]).toBe("From");
  expect(request.lines.map(([label]) => label)).toContain("Date");
  // The browser would print the whole window.
  const event = createEvent.keyDown(document.body, { key: "p", ctrlKey: true });
  fireEvent(document.body, event);
  expect(event.defaultPrevented).toBe(true);
  // Rust reports the key if it was pressed in the frame of the message.
  await act(() => emit("print"));
  await waitFor(() => expect(printed()).toEqual([{ request }, { request }, { request }]));
});

test("the button for printing waits in its place until the text is there", async () => {
  let opened: Opened = { kind: "downloading" };
  const calls = serve({
    folders: [folder(10, "INBOX", { role: "inbox" })],
    messages: { 10: [message(1, "Hello")] },
    opened: () => opened,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Hello"));
  const button = await screen.findByRole("button", { name: "Print" });
  expect(button.title).toBe("Print (Ctrl+P)");
  expect(button.getAttribute("aria-keyshortcuts")).toBe("Control+P");
  expect(button.getAttribute("aria-disabled")).toBe("true");
  button.focus();
  fireEvent.click(button);
  const printed = () => calls.filter(({ command }) => command === "action_print").length;
  expect(printed()).toBe(0);
  opened = {
    kind: "ready",
    text: "Text",
    hasHtml: false,
    remotePictures: { kind: "none" },
    attachments: [],
    recipients: { to: [], cc: [], bcc: [] },
  };
  await act(() => emit(MAIL_EVENT, { ...changed, messages: null }));
  await waitFor(() => expect(button.getAttribute("aria-disabled")).toBeNull());
  // It is still the same button.
  expect(document.activeElement).toBe(button);
  fireEvent.click(button);
  await waitFor(() => expect(printed()).toBe(1));
});

test("the settings show which accounts have a signature, and lead to it", async () => {
  const signatures = [{ accountId: 1, html: "<p>Ann</p><p>Colimail</p>", inNew: true, inAnswers: true }];
  const calls = serve({ ...twoAccounts, signatures });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const settings = await screen.findByRole("dialog", { name: "Settings" });
  expect(await within(settings).findByText("Ann Colimail")).toBeTruthy();
  expect(within(settings).getByText("No signature")).toBeTruthy();
  fireEvent.click(within(settings).getByRole("button", { name: /^Add signature for / }));
  const dialog = await screen.findByRole("dialog", { name: "Signature" });
  // The editor is only loaded now.
  const text = await within(dialog).findByRole("textbox", { name: "Text of the signature" });
  // It has the buttons for formatting, but not those for pictures and signatures.
  expect(within(dialog).getByRole("button", { name: "Bold" })).toBeTruthy();
  expect(within(dialog).queryByRole("button", { name: "Insert images" })).toBeNull();
  expect(within(dialog).queryByRole("button", { name: /signature…?$/ })).toBeNull();
  const saves = () =>
    calls.filter(({ command }) => command === "action_set_signature").map(({ args }) => args);
  fireEvent.click(within(dialog).getByLabelText("Use in replies and forwards"));
  const wanted = { accountId: 2, html: "", inNew: true, inAnswers: false };
  await waitFor(() => expect(saves()).toEqual([{ signature: wanted }]));
  const { editor } = text as HTMLElement & { editor: Editor };
  act(() => void editor.commands.setContent("<p>Bea</p>", { emitUpdate: true }));
  // What was typed just before is saved as well, and the list shows it.
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  expect(saves().at(-1)).toEqual({ signature: { ...wanted, html: "<p>Bea</p>" } });
  expect(await within(settings).findByText("Bea")).toBeTruthy();
  expect(within(settings).queryByText("No signature")).toBeNull();
});

test("a window for writing can open the signature of its account", async () => {
  const signatures = [{ accountId: 2, html: "<p>Bea</p>", inNew: true, inAnswers: true }];
  // The window was opened for this.
  const mailbox: Mailbox = { ...twoAccounts, signatures, signatureRequest: 2 };
  serve(mailbox);
  render(<App client={client()} />);
  const text = async () =>
    (await screen.findByRole("textbox", { name: "Text of the signature" })).textContent;
  expect(await text()).toBe("Bea");
  fireEvent.click(
    within(screen.getByRole("dialog", { name: "Signature" })).getByRole("button", { name: "Close" }),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  mailbox.signatureRequest = 1;
  await act(() => emit(SIGNATURE_EVENT));
  expect(await text()).toBe("");
});

test("a link to an address starts a message without a question", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /^Inbox(?! actions)/ });
  const address = "mailto:a@x.example?subject=A";
  await act(() => emit("link", { address, target: "a@x.example", isMail: true }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(calls.filter(({ command }) => /link$/.test(command))).toEqual([
    { command: "action_compose_link", args: { address, accountId: null } },
  ]);
});

test("without accounts, one can be added", async () => {
  serve({ accounts: [] });
  render(<App client={client()} />);
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Add account" }));
  const dialog = await screen.findByRole("dialog", { name: "Add account" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

const twoAccounts: Mailbox = {
  accounts: [account("up_to_date"), account("up_to_date", null, 2)],
  folders: [
    folder(10, "INBOX", { role: "inbox", unread: 2 }),
    folder(20, "INBOX", { role: "inbox", unread: 3, accountId: 2 }),
    folder(21, "Work", { unread: 7, accountId: 2 }),
  ],
  messages: {
    10: [message(1, "One"), message(3, "Three")],
    20: [message(2, "Two", { accountId: 2 }), message(4, "Four", { accountId: 2 })],
    21: [message(5, "Five", { accountId: 2 })],
  },
};

test("several accounts open with all inboxes together", async () => {
  const calls = serve(twoAccounts);
  render(<App client={client()} />);
  const subjects = async () =>
    (await messageOptions()).map((row) => row.textContent?.match(/One|Two|Three|Four|Five/)?.[0]);
  await screen.findByText("One");
  expect(await subjects()).toEqual(["One", "Two", "Three", "Four"]);
  const all = screen.getByRole("button", { name: /^All inboxes(?! actions)/ });
  expect(all.getAttribute("aria-current")).toBe("page");
  await waitFor(() => expect(all.textContent).toContain("5 unread"));
  // Only here it is not clear which account a message belongs to.
  const list = screen.getByRole("listbox");
  expect(within(list).getAllByText("b@example.com").length).toBe(2);

  fireEvent.keyDown(window, { key: "F9" });
  for (const accountId of [1, 2]) {
    expect(calls).toContainEqual({ command: "action_sync_now", args: { accountId } });
  }

  fireEvent.click(screen.getByRole("button", { name: "Work 7 unread" }));
  expect(await screen.findByText("Five")).toBeTruthy();
  expect(await subjects()).toEqual(["Five"]);
  expect(all.getAttribute("aria-current")).toBeNull();
  expect(within(screen.getByRole("listbox")).queryByText("b@example.com")).toBeNull();
});

test("a new message in an inbox appears in all inboxes together", async () => {
  const messages = { 10: [message(1, "One")], 20: [message(2, "Two", { accountId: 2 })] };
  serve({ ...twoAccounts, messages });
  render(<App client={client()} />);
  await screen.findByText("Two");
  messages[20].push(message(6, "Late", { accountId: 2 }));
  const event: Event = { kind: "changed", accounts: [], folders: [20], messages: [6] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Late")).toBeTruthy();
});

function searchFor(text: string): HTMLElement {
  const box = screen.getByRole("searchbox", { name: "Search mail" });
  fireEvent.change(box, { target: { value: text } });
  return box;
}
/** Without the time that a search waits for more letters. */
function searchNow(text: string): HTMLElement {
  const box = searchFor(text);
  fireEvent.keyDown(box, { key: "Enter" });
  return box;
}

test("searches while typing, in all accounts or one, and returns to the folder", async () => {
  const found = [
    message(1, "One", { receivedAt: 1_700_000_100 }),
    message(5, "Five", { accountId: 2 }),
  ];
  const calls = serve({
    ...twoAccounts,
    search: (_, accountId) =>
      found.filter((row) => accountId === null || row.accountId === accountId),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");

  fireEvent.keyDown(window, { key: "f", ctrlKey: true });
  const box = searchFor("fi");
  expect(document.activeElement).toBe(box);
  searchFor(" five ");
  expect(await screen.findByText("Found: 2")).toBeTruthy();
  expect(await screen.findByText("Five")).toBeTruthy();
  expect(screen.queryByText("Two")).toBeNull();
  expect(screen.getByText("No message selected")).toBeTruthy();
  const searches = () => calls.filter((call) => call.command === "query_search");
  expect(searches().map((call) => call.args)).toEqual([{ query: "five", accountId: null }]);

  // On from the box to the results.
  fireEvent.keyDown(box, { key: "ArrowDown" });
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  expect(await screen.findByText("Text of 1")).toBeTruthy();

  fireEvent.change(screen.getByRole("combobox", { name: "Search in" }), {
    target: { value: "2" },
  });
  expect(await screen.findByText("Found: 1")).toBeTruthy();
  expect(screen.queryByText("One")).toBeNull();
  expect(searches().at(-1)?.args).toEqual({ query: "five", accountId: 2 });

  fireEvent.keyDown(box, { key: "Escape" });
  expect(await screen.findByText("Two")).toBeTruthy();
  expect((box as HTMLInputElement).value).toBe("");
});

test("results say which folder they are in, and follow moves and new names", async () => {
  const row = message(5, "Five", { accountId: 2, folders: [21] });
  const mailbox: Mailbox = {
    ...twoAccounts,
    folders: [
      ...(twoAccounts.folders ?? []),
      folder(11, "Archive", { role: "archive" }),
      folder(22, "Clients/ACME", { accountId: 2 }),
    ],
    search: () => [message(1, "One", { folders: [10, 11] }), row],
  };
  const calls = serve(mailbox);
  const { container } = render(<App client={client()} />);
  await screen.findByText("Two");
  const named = () =>
    [...container.querySelectorAll("[data-folder]")].map((place) => [
      place.querySelector("[aria-hidden]")?.textContent,
      place.querySelector(".sr-only")?.textContent,
      place.getAttribute("title"),
    ]);
  expect(named()).toEqual([]);
  searchNow("e");
  await waitFor(() => expect(named()).toEqual([["Inbox", "Inbox", "Inbox"], ["Work", "Work", "Work"]]));
  // The account is still there.
  expect(within(await rowWith("Five")).getByTitle("b@example.com")).toBeTruthy();
  // What is only read aloud is cut off with a long name. Otherwise it would make the list wider.
  const cut = [...container.querySelectorAll("[role=option] .truncate > .sr-only")];
  expect(cut).toHaveLength(4);
  for (const text of cut) {
    expect(text.parentElement?.classList.contains("relative")).toBe(true);
  }
  const reads = () => calls.filter(({ command }) => /query_(search|rows)/.test(command)).length;

  row.folders = [22];
  await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [21, 22], messages: [5] }));
  const inner = "Clients / ACME";
  await waitFor(() => expect(named()[1]).toEqual(["ACME", inner, inner]));

  // A new name needs neither another search nor the rows.
  await waitFor(() => expect(calls.filter(({ command }) => command === "query_search")).toHaveLength(2));
  const before = reads();
  mailbox.folders = mailbox.folders?.map((item) =>
    item.id === 22 ? { ...item, name: "Clients/Acme Ltd", path: ["Clients", "Acme Ltd"] } : item,
  );
  await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [22], messages: [] }));
  await waitFor(() => expect(named()[1]?.[1]).toBe("Clients / Acme Ltd"));
  expect(reads()).toBe(before);

  fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
  await screen.findByText("Two");
  expect(named()).toEqual([]);
});

test("choosing a folder ends the search", async () => {
  serve({ ...twoAccounts, search: () => [] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const box = searchNow("nothing");
  expect(await screen.findByText("No results")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /^Work(?! actions)/ }));
  expect(await screen.findByText("Five")).toBeTruthy();
  expect((box as HTMLInputElement).value).toBe("");
});

test("waits for the input method before searching", async () => {
  const calls = serve({ messages: { 10: [message(1, "One")] }, search: () => [] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const box = screen.getByRole("searchbox");
  fireEvent.compositionStart(box);
  searchFor("huiyi");
  fireEvent.keyDown(box, { key: "Enter", isComposing: true });
  await new Promise((resolve) => setTimeout(resolve, 2 * SEARCH_DELAY_MS));
  const searches = () => calls.filter((call) => call.command === "query_search");
  expect(searches()).toEqual([]);

  searchFor("会议");
  fireEvent.compositionEnd(box);
  expect(await screen.findByText("No results")).toBeTruthy();
  expect(searches().map((call) => call.args)).toEqual([{ query: "会议", accountId: null }]);
});

test("many results are read a page at a time, and all of them can be chosen", async () => {
  const calls = serve({ messages: { 10: [] }, search: () => many(12_000) });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("subject");
  expect(await screen.findByText("Newest 10,000 only")).toBeTruthy();
  await screen.findByText("Subject 1");
  const pages = () => calls.filter((call) => call.command === "query_rows");
  expect(pages()).toHaveLength(1);
  expect((pages()[0]?.args as { ids: number[] }).ids).toHaveLength(100);

  scrollList(5_000 * 76);
  expect(await screen.findByText("Subject 5001")).toBeTruthy();
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "a", ctrlKey: true });
  expect(await screen.findByText("10,000 messages selected")).toBeTruthy();
});

test("new matches appear, and the choice stays", async () => {
  const found = [message(2, "Two"), message(3, "Three")];
  serve({ messages: { 10: [] }, search: () => found });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("t");
  fireEvent.click(await screen.findByText("Three"));
  found.unshift(message(1, "Ten"));
  const event: Event = { kind: "changed", accounts: [], folders: [10], messages: [1] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Ten")).toBeTruthy();
  const row = (await messageOptions()).find((option) => option.textContent?.includes("Three"));
  expect(row?.getAttribute("aria-selected")).toBe("true");
  expect(screen.getByText("Text of 3")).toBeTruthy();
});

test("says so when a search fails", async () => {
  serve({
    messages: { 10: [] },
    search: () => {
      throw { code: "store_failed" };
    },
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("x");
  expect((await screen.findByRole("alert")).textContent).toBe("Search failed");
});

test("an account that needs a new login offers it, and its dialog opens", async () => {
  serve({ accounts: [account("login_required"), account("up_to_date", null, 2)] });
  render(<App client={client()} />);
  const buttons = await screen.findAllByRole("button", { name: "Sign in again" });
  expect(buttons).toHaveLength(1);
  fireEvent.click(buttons[0] as HTMLElement);
  const dialog = await screen.findByRole("dialog", { name: "Account settings" });
  expect(within(dialog).getByText("a@example.com")).toBeTruthy();
});

describe.each([1200, 820])("without accounts, %i wide", (width) => {
  const { innerWidth: before } = window;
  beforeEach(() => {
    window.innerWidth = width;
  });
  afterEach(() => {
    window.innerWidth = before;
  });
  const addButton = () => screen.getByRole("button", { name: "Add account" });
  const changed: Event = { kind: "changed", accounts: [1], folders: [10], messages: null };

  test("there is only a card and the way to the settings", async () => {
    serve({ accounts: [] });
    render(<App client={client()} />);
    await screen.findByRole("heading", { name: "Welcome to Colimail" });
    expect(document.activeElement).toBe(addButton());
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(screen.queryByRole("separator")).toBeNull();
    // These keys are for messages.
    for (const key of ["j", "e", "o", "r", "Delete"]) {
      fireEvent.keyDown(document.body, { key });
    }
    fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
    fireEvent.keyDown(document.body, { key: "F6" });
    expect(screen.getByLabelText("Settings", { selector: "aside" }).contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.body, { key: "F6" });
    expect(document.activeElement).toBe(addButton());
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.keyDown(document.body, { key: ",", ctrlKey: true });
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(await within(settings).findByRole("button", { name: "Add account" }));
    expect(await screen.findByRole("dialog", { name: "Add account" })).toBeTruthy();
  });

  test("the first account brings the mail, and the focus stays in the window", async () => {
    const mailbox: Mailbox = { ...twoAccounts, accounts: [] };
    serve(mailbox);
    render(<App client={client()} />);
    await screen.findByRole("heading", { name: "Welcome to Colimail" });
    fireEvent.click(addButton());
    const dialog = await screen.findByRole("dialog", { name: "Add account" });
    mailbox.accounts = [account("up_to_date")];
    await act(() => emit(MAIL_EVENT, changed));
    expect(await screen.findByRole("searchbox")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Welcome to Colimail" })).toBeNull();
    // The dialog is still the same one.
    expect(dialog.isConnected).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement?.closest("[data-folder-pane]")).toBeTruthy();
  });

  test("when the last account goes, the card has the focus as soon as nothing covers it", async () => {
    const mailbox: Mailbox = { ...twoAccounts, accounts: [account("up_to_date")] };
    serve(mailbox);
    render(<App client={client()} />);
    const search = await screen.findByRole("searchbox");
    // From something that has nothing to do with the folders.
    search.focus();
    fireEvent.change(search, { target: { value: "trip" } });
    fireEvent.keyDown(search, { key: ",", ctrlKey: true });
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    mailbox.accounts = [];
    await act(() => emit(MAIL_EVENT, changed));
    await waitFor(() => expect(document.querySelector("[data-welcome]")).toBeTruthy());
    expect(settings.isConnected).toBe(true);
    expect(settings.contains(document.activeElement)).toBe(true);
    fireEvent.click(within(settings).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(addButton());

    // What was searched for has nothing to do with the next account.
    mailbox.accounts = [account("syncing", null, 2)];
    // Its folders are not known yet, so nothing opens.
    mailbox.folders = [];
    await act(() => emit(MAIL_EVENT, changed));
    expect((await screen.findByRole<HTMLInputElement>("searchbox")).value).toBe("");
  });
});

test("accounts that cannot be read are no reason to welcome anybody", async () => {
  serve({
    get accounts(): AccountView[] {
      throw { code: "store_failed" };
    },
  });
  render(<App client={client()} />);
  expect(await screen.findByText("Failed to read accounts")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Welcome to Colimail" })).toBeNull();
  // The settings have the logs.
  expect(screen.getByRole("button", { name: "Settings" })).toBeTruthy();
});

test("a refused Outlook account shows where to turn on IMAP until it works again", async () => {
  const outlook = (state: AccountView["status"]["state"], code: string | null): AccountView => ({
    ...account(state, code),
    provider: "outlook",
  });
  const mailbox = { accounts: [outlook("login_required", "login_refused")] };
  serve(mailbox);
  render(<App client={client()} />);
  expect(await screen.findByText("Turn on IMAP in Outlook on the web")).toBeTruthy();
  act(() => updateSettings({ language: "zh" }));
  expect(screen.getByText("需在 Outlook 网页版开启 IMAP")).toBeTruthy();

  const changed: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  // The saved login has expired, which only takes a new one.
  mailbox.accounts = [outlook("login_required", null)];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(screen.queryByText(/开启 IMAP/)).toBeNull());
  expect(screen.getByRole("button", { name: "重新登录" })).toBeTruthy();

  mailbox.accounts = [outlook("login_required", "login_refused")];
  await act(() => emit(MAIL_EVENT, changed));
  expect(await screen.findByText(/开启 IMAP/)).toBeTruthy();
  mailbox.accounts = [outlook("syncing", null)];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(screen.queryByText(/开启 IMAP/)).toBeNull());
});

test("nothing of an account stays open after it was removed", async () => {
  const [first, second] = [account("up_to_date"), account("up_to_date", null, 2)];
  const mailbox = { ...twoAccounts, accounts: [first, second] };
  serve(mailbox);
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Work(?! actions)/ }));
  fireEvent.click(await screen.findByText("Five"));
  await screen.findByText("Text of 5");
  fireEvent.click(heading("b@example.com"));
  fireEvent.click(heading("a@example.com"));
  expect(storedFolds()).toEqual([2, 1]);
  await chooseAction("b@example.com", "b@example.com settings");
  await screen.findByRole("dialog", { name: "Account settings" });

  mailbox.accounts = [first];
  const event: Event = { kind: "changed", accounts: [2], folders: [20, 21], messages: null };
  await act(() => emit(MAIL_EVENT, event));
  // The only inbox that is left opens.
  expect(await screen.findByText("Three")).toBeTruthy();
  expect(heading("a@example.com").getAttribute("aria-current")).toBe("true");
  expect(
    screen.getByRole("button", { name: /^Inbox(?! actions)/, hidden: true }).getAttribute("aria-current"),
  ).toBe("page");
  expect(screen.queryByText("Text of 5")).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByRole("button", { name: /All inboxes/ })).toBeNull();
  // Another account may get its ID one day.
  expect(storedFolds()).toEqual([1]);
  fireEvent.click(heading("a@example.com"));

  mailbox.accounts = [];
  await act(() => emit(MAIL_EVENT, { ...event, accounts: [1] }));
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
  expect(screen.queryByText("Three")).toBeNull();
});

test("what could not be done is not said anymore when the last account is gone", async () => {
  const mailbox: Mailbox = {
    accounts: [account("up_to_date")],
    messages: { 10: [message(1, "One")] },
    archive: () => {
      throw { code: "no_archive" };
    },
  };
  serve(mailbox);
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  fireEvent.keyDown(window, { key: "e" });
  expect(await screen.findByText(/^Action failed: /)).toBeTruthy();
  mailbox.accounts = [];
  const event: Event = { kind: "changed", accounts: [1], folders: [10], messages: null };
  await act(() => emit(MAIL_EVENT, event));
  await screen.findByRole("heading", { name: "Welcome to Colimail" });
  await waitFor(() => expect(screen.queryByText(/^Action failed: /)).toBeNull());
});

/** Three messages, of which the second is a reply that was sent. */
function trip(): { inbox: MessageRow[]; all: MessageRow[] } {
  const part = (id: number, subject: string, change: Partial<MessageRow> = {}) =>
    message(id, subject, { threadId: 1, receivedAt: 1_700_000_000 + id, ...change });
  const first = part(1, "Trip", { seen: false });
  const sent = part(2, "Re: Trip", { from: [{ name: "Me", email: "a@example.com" }] });
  const last = part(3, "Re: Re: Trip");
  return {
    inbox: [{ ...last, threadSize: 3, seen: false }, message(9, "Alone")],
    all: [last, sent, first],
  };
}

test("a conversation is one row, and all of its messages can be read", async () => {
  const { inbox, all } = trip();
  serve({ messages: { 10: inbox }, conversation: () => all });
  render(<App client={client()} />);
  const [row, alone] = await messageOptions();
  expect(row?.textContent).toContain("3 messages");
  expect(row?.textContent).toContain("Unread");
  expect(alone?.textContent).not.toContain("messages");

  fireEvent.click(row as HTMLElement);
  const parts = await screen.findByRole("list", { name: "Conversation" });
  const others = () =>
    within(parts)
      .getAllByRole("button")
      .map((button) => button.textContent);
  // The newest one is in front, and the others are behind it in their order.
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(within(screen.getByRole("article")).getByText("Sender 3")).toBeTruthy();
  expect(others()).toEqual([
    expect.stringContaining("Me"),
    expect.stringMatching(/Unread.*Sender 1/),
  ]);

  fireEvent.click(screen.getByRole("button", { name: "3 messages" }));
  fireEvent.click(within(parts).getAllByRole("button")[0] as HTMLElement);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(within(screen.getByRole("article")).getByText("Me")).toBeTruthy();
  expect(others()).toEqual([
    expect.stringContaining("Sender 3"),
    expect.stringMatching(/Unread.*Sender 1/),
  ]);
  fireEvent.keyDown(window, { key: "n" });
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  fireEvent.keyDown(window, { key: "n" });
  fireEvent.keyDown(window, { key: "p" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();

  // The list goes from conversation to conversation.
  fireEvent.keyDown(window, { key: "j" });
  expect(await screen.findByText("Text of 9")).toBeTruthy();
});

test("a new message in a conversation does not replace the one that is read", async () => {
  const { inbox, all } = trip();
  const mailbox: Mailbox = { messages: { 10: inbox }, conversation: () => all };
  serve(mailbox);
  render(<App client={client()} />);
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  await screen.findByText("Text of 3");

  const next = message(4, "News", { threadId: 1, threadSize: 4 });
  mailbox.messages = { 10: [next, message(9, "Alone")] };
  mailbox.conversation = () => [next, ...all];
  const event: Event = { kind: "changed", accounts: [], folders: [10], messages: [4] };
  await act(() => emit(MAIL_EVENT, event));
  const button = await screen.findByRole("button", { name: "4 messages" });
  expect(button.title).toBe("Expand or collapse conversation (O)");
  expect(screen.getByText("Text of 3")).toBeTruthy();
  // It is still the chosen conversation, now with another newest message.
  const [row] = await messageOptions();
  expect(row?.textContent).toContain("News");
  expect(row?.getAttribute("aria-selected")).toBe("true");
});

const deckButton = (name = "3 messages") => screen.getByRole("button", { name });
const isSpread = () => screen.getByRole("list", { name: "Conversation" }).inert !== true;
async function openTrip(change: Partial<Mailbox> = {}) {
  const { inbox, all } = trip();
  const conversation = (id: number) => (id === 9 ? inbox.slice(1) : all);
  const calls = serve({ messages: { 10: inbox }, conversation, ...change });
  render(<App client={client()} />);
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  await screen.findByText("Text of 3");
  await screen.findByRole("button", { name: /Sender 1/ });
  return calls;
}
const strips = () =>
  within(screen.getByRole("list", { name: "Conversation" })).getAllByRole("button");

test("the messages of a conversation can be spread out, chosen and folded up with keys", async () => {
  await openTrip();
  const listbox = screen.getByRole("listbox");
  act(() => listbox.focus());
  expect(deckButton().getAttribute("aria-expanded")).toBe("false");
  expect(deckButton().getAttribute("aria-keyshortcuts")).toBe("O");
  expect(isSpread()).toBe(false);

  // The one next to the message comes first, and the others are before it.
  fireEvent.keyDown(listbox, { key: "o" });
  expect(deckButton("Collapse").getAttribute("aria-expanded")).toBe("true");
  expect(isSpread()).toBe(true);
  expect(strips().indexOf(document.activeElement as HTMLElement)).toBe(1);
  // Holding the key is not pressing it again.
  fireEvent.keyDown(document.activeElement as Element, { key: "o", repeat: true });
  expect(isSpread()).toBe(true);
  fireEvent.keyDown(document.activeElement as Element, { key: "o" });
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article"));

  fireEvent.keyDown(document.activeElement as Element, { key: "o" });
  act(() => strips()[0]?.focus());
  fireEvent.click(strips()[0] as HTMLElement);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Re: Trip" }));

  fireEvent.click(deckButton());
  expect(strips()[1]).toBe(document.activeElement);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article"));
});

test("Escape folds a conversation up only from the reading pane, and after a menu or a dialog", async () => {
  await openTrip();
  fireEvent.keyDown(window, { key: "o" });
  const listbox = screen.getByRole("listbox");
  act(() => listbox.focus());
  fireEvent.keyDown(listbox, { key: "Escape" });
  act(() => screen.getByRole("searchbox").focus());
  fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
  expect(isSpread()).toBe(true);

  const more = screen.getByRole("button", { name: "More actions" });
  more.focus();
  fireEvent.click(more);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(isSpread()).toBe(true);
  fireEvent.keyDown(document.activeElement as Element, { key: "?" });
  const dialog = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
  expect(dialog.textContent).toContain("Expand or collapse conversation");
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(isSpread()).toBe(true);
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));

  act(() => more.focus());
  fireEvent.keyDown(more, { key: "Escape", isComposing: true });
  expect(isSpread()).toBe(true);
  fireEvent.keyDown(more, { key: "Escape" });
  expect(isSpread()).toBe(false);
});

test("other keys in a conversation that is spread out, and where the focus goes", async () => {
  await openTrip();
  const listbox = screen.getByRole("listbox");
  // N goes to the next one and folds up. Its strip cannot keep the focus.
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(document.activeElement as Element, { key: "n" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article"));
  // Who is in the list stays there.
  fireEvent.keyDown(window, { key: "o" });
  act(() => listbox.focus());
  fireEvent.keyDown(listbox, { key: "p" });
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(listbox);
  // Another row, and back.
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(document.activeElement as Element, { key: "j" });
  await screen.findByText("Text of 9");
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Alone" }));
  expect(screen.queryByRole("button", { name: /^\d+ messages$/ })).toBeNull();
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(window, { key: "k" });
  await screen.findByText("Text of 3");
  await screen.findByRole("button", { name: /Sender 1/ });
  expect(isSpread()).toBe(false);
});

test("one message is archived or deleted while the conversation is spread out", async () => {
  const { inbox, all } = trip();
  let shown = all;
  // The conversation has others, so its row is still in the list.
  const calls = await openTrip({ messages: { 10: inbox }, conversation: () => shown, stays: true });
  fireEvent.keyDown(window, { key: "o" });
  const leave = async (id: number) => {
    shown = shown.filter((message) => message.id !== id);
    await act(() =>
      emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [id] }),
    );
  };
  screen.getByRole("button", { name: "More actions" }).focus();
  chooseInCard("Archive only this message");
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  await leave(3);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(isSpread()).toBe(true);
  expect(strips()).toHaveLength(1);
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Re: Trip" }));
  chooseInCard("Delete only this message");
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  expect(removals(calls).map(({ args }) => args)).toMatchObject([
    { targets: alone(3) },
    { targets: alone(2) },
  ]);
  await leave(2);
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  expect(screen.queryByRole("list", { name: "Conversation" })).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Trip" }));
});

test("a found message is opened inside its conversation", async () => {
  const { inbox, all } = trip();
  serve({ messages: { 10: inbox }, conversation: () => all, search: () => all.slice(1) });
  render(<App client={client()} />);
  await messageOptions();
  searchNow("trip");
  await screen.findByText("Found: 2");
  const [sent, first] = await messageOptions();
  fireEvent.click(sent as HTMLElement);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  // Another message of the same conversation.
  fireEvent.click(first as HTMLElement);
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  expect(screen.getByRole("list", { name: "Conversation" })).toBeTruthy();
});

test("conversations can be turned off", async () => {
  const { inbox, all } = trip();
  const calls = serve({ messages: { 10: inbox }, conversation: () => all });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const toggle = screen.getByRole<HTMLInputElement>("switch", {
    name: "Group by conversation",
  });
  expect(toggle.checked).toBe(true);
  fireEvent.click(toggle);
  expect(toggle.checked).toBe(false);
  // The settings stay open for that.
  fireEvent.click(within(screen.getByRole("dialog", { name: "Settings" })).getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "query_messages",
      args: { mailbox: { kind: "folder", id: 10 }, conversations: false, offset: 0, limit: 100 },
    }),
  );
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(screen.queryByRole("list", { name: "Conversation" })).toBeNull();
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").conversations).toBe(false);
});

test("accounts can be added, changed and removed in the settings, which stay open", async () => {
  const mailbox: Mailbox = {
    accounts: [account("up_to_date"), account("login_required", "login_refused", 2)],
    messages: { 10: [], 20: [] },
  };
  serve(mailbox);
  const queries = client();
  render(<App client={queries} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const settings = screen.getByRole("dialog", { name: "Settings" });
  const accounts = within(within(settings).getByRole("region", { name: "Accounts" }));
  expect(accounts.getByText("b@example.com")).toBeTruthy();
  expect(accounts.getByText("Sign-in required · Authentication failed")).toBeTruthy();
  const top = () => screen.getAllByRole("dialog").filter((dialog) => dialog !== settings);
  const escape = () => fireEvent(top()[0] as Element, new Event("cancel", { cancelable: true }));

  fireEvent.click(accounts.getByRole("button", { name: "Add account" }));
  expect(top().map((dialog) => dialog.getAttribute("aria-labelledby"))).toHaveLength(1);
  expect(screen.getByLabelText("Email address")).toBeTruthy();
  escape();
  expect(top()).toEqual([]);
  expect(settings.isConnected).toBe(true);

  const change = accounts.getByRole("button", { name: "Change b@example.com" });
  fireEvent.click(change);
  const inner = await screen.findByRole("dialog", { name: "Account settings" });
  expect(within(inner).getByText("b@example.com")).toBeTruthy();
  // Windows takes the last one for what is on top.
  expect(settings.compareDocumentPosition(inner)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  escape();
  expect(top()).toEqual([]);

  // Its button is gone together with the account, so the focus needs another place.
  mailbox.accounts = [account("up_to_date")];
  (document.activeElement as HTMLElement).blur();
  await act(() => queries.invalidateQueries({ queryKey: ["accounts"] }));
  await waitFor(() => expect(change.isConnected).toBe(false));
  await waitFor(() =>
    expect(document.activeElement).toBe(accounts.getByRole("button", { name: "Add account" })),
  );
  expect(settings.isConnected).toBe(true);
});

test("the bottom of the folder pane has the settings and the shortcuts", async () => {
  serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  const settings = await screen.findByRole("button", { name: "Settings" });
  const names = [...(settings.parentElement?.children ?? [])].map(
    (button) => button.getAttribute("aria-label") ?? button.textContent,
  );
  expect(names).toEqual(["Settings", "Keyboard shortcuts (?)"]);
});

type Call = { command: string; args: unknown };
const marks = (calls: Call[]) =>
  calls.filter(({ command }) => command === "action_mark").map(({ args }) => args);
const markOf = (ids: number[], mark: string, value: boolean) => ({
  targets: { kind: "messages", ids, mailbox: null },
  mark,
  value,
});
/** From here on, timers only run with `pass`, and a little with every look of `untilThen`. */
const stopClock = () => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
const pass = (ms: number) => act(() => vi.advanceTimersByTime(ms));
/** `waitFor` for a stopped clock. */
const untilThen = (check: () => void) => vi.waitFor(check, { timeout: 10_000, interval: 10 });

test("a message is read once it was shown for a while, but not when skipped over", async () => {
  const unread = { seen: false };
  const calls = serve({
    messages: {
      10: [message(1, "One", unread), message(2, "Two", unread), message(3, "Three", unread)],
    },
    opened: (id) =>
      id === 3
        ? { kind: "downloading" }
        : { kind: "ready", text: `Text of ${id}`, hasHtml: false, remotePictures: { kind: "none" }, attachments: [], recipients: { to: [], cc: [], bcc: [] } },
  });
  render(<App client={client()} />);
  await messageOptions();
  stopClock();
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  pass(READ_DELAY_MS / 2);
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Text of 2")).toBeTruthy());
  // By now, the first one would have been read.
  pass(READ_DELAY_MS / 2);
  expect(marks(calls)).toEqual([]);
  pass(READ_DELAY_MS / 2);
  expect(marks(calls)).toEqual([markOf([2], "seen", true)]);

  // There is nothing to read yet.
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Downloading…")).toBeTruthy());
  pass(READ_DELAY_MS * 2);
  expect(marks(calls)).toHaveLength(1);
});

test("U and S change the message that is shown, and what the user says counts", async () => {
  const row = message(1, "One", { seen: false });
  const calls = serve({ messages: { 10: [row] }, conversation: () => [{ ...row }] });
  render(<App client={client()} />);
  fireEvent.keyDown(window, { key: "u" });
  const one = await screen.findByText("One");
  stopClock();
  fireEvent.click(one);
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  const refresh = () =>
    act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [1] }));

  fireEvent.keyDown(window, { key: "u" });
  row.seen = true;
  await refresh();
  const button = (name: string) => screen.getByRole("button", { name });
  await untilThen(() => expect(button("Mark as unread")).toBeTruthy());
  fireEvent.click(button("Mark as unread"));
  row.seen = false;
  await refresh();
  await untilThen(() => expect(button("Mark as read")).toBeTruthy());
  pass(READ_DELAY_MS * 2);
  fireEvent.keyDown(window, { key: "s" });
  expect(marks(calls)).toEqual([
    markOf([1], "seen", true),
    markOf([1], "seen", false),
    markOf([1], "flagged", true),
  ]);
});

test("the star of a row changes the conversation without opening it", async () => {
  const calls = serve({
    messages: { 10: [message(1, "One", { threadId: 7, threadSize: 3 }), message(2, "Two")] },
  });
  render(<App client={client()} />);
  const [first] = await messageOptions();
  fireEvent.click(first?.querySelector("[data-star]") as Element);
  expect(screen.getByText("No message selected")).toBeTruthy();
  const targets = (ids: number[]) => ({
    kind: "conversations",
    ids,
    mailbox: { kind: "folder", id: 10 },
  });
  expect(marks(calls)).toEqual([{ targets: targets([7]), mark: "flagged", value: true }]);

  // Several at once, by key and by button.
  fireEvent.click(first as Element);
  fireEvent.click(screen.getByText("Two"), { ctrlKey: true });
  await screen.findByText("2 conversations selected");
  fireEvent.keyDown(window, { key: "u" });
  fireEvent.click(screen.getByRole("button", { name: "Remove star" }));
  expect(marks(calls).slice(1)).toEqual([
    { targets: targets([7, 2]), mark: "seen", value: false },
    { targets: targets([7, 2]), mark: "flagged", value: false },
  ]);
});

test("all messages of a conversation can be marked as read", async () => {
  const all = [message(1, "Newest", { seen: true }), message(2, "Older", { seen: false })];
  all.push(message(3, "Oldest", { seen: false }));
  const calls = serve({ messages: { 10: [all[0] as MessageRow] }, conversation: () => all });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Newest"));
  fireEvent.click(await screen.findByRole("button", { name: "Mark all as read" }));
  expect(marks(calls)).toEqual([markOf([2, 3], "seen", true)]);
});

test("found messages are marked one by one", async () => {
  const calls = serve({
    messages: { 10: [] },
    search: () => [message(1, "One", { threadId: 7 }), message(2, "Two", { threadId: 7 })],
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("o");
  await screen.findByText("Found: 2");
  const [first] = await messageOptions();
  fireEvent.click(first?.querySelector("[data-star]") as Element);
  expect(marks(calls)).toEqual([markOf([1], "flagged", true)]);
});

test("says what a server did not accept until that is dismissed or tried again", async () => {
  let failures: FailureView[] = [];
  const calls = serve({ messages: { 10: [] }, failures: () => failures });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  expect(screen.queryByRole("alert")).toBeNull();

  const failure = { accountId: 1, messages: 1200, code: "server_error" };
  failures = [
    { id: 5, change: { kind: "mark", mark: "seen", value: true }, ...failure },
    { id: 6, change: { kind: "delete" }, ...failure },
  ];
  const event: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  await act(() => emit(MAIL_EVENT, event));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain(
    "a@example.com: failed to mark messages as read (1,200): Server error",
  );
  expect(alert.textContent).toContain("failed to delete messages (1,200)");
  fireEvent.click(within(alert).getAllByRole("button", { name: "Retry" })[0] as Element);
  fireEvent.click(within(alert).getAllByRole("button", { name: "Dismiss" })[1] as Element);
  expect(calls).toContainEqual({ command: "action_retry_failure", args: { id: 5 } });
  expect(calls).toContainEqual({ command: "action_dismiss_failure", args: { id: 6 } });

  failures = [];
  await act(() => emit(MAIL_EVENT, event));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

const unsent = (id: number, change: Partial<OutboxEntry> = {}): OutboxEntry => ({
  id,
  accountId: 1,
  subject: `Unsent ${id}`,
  recipients: ["b@example.com"],
  state: "failed",
  code: "server_error",
  serverText: null,
  rejected: [],
  mayHaveArrived: false,
  nextAttemptAt: null,
  savesItself: true,
  wasSearched: false,
  ...change,
});
const refused = (id: number): FailureView => ({
  id,
  accountId: 1,
  change: { kind: "delete" },
  messages: 3,
  code: "server_error",
});
const changed: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
const noticeArea = () => screen.getByRole("group", { name: "Notices" });

test("notices come and go below the list and the message, which stay as they are", async () => {
  let outbox: OutboxEntry[] = [];
  let failures: FailureView[] = [];
  let strays: StrayDraft[] = [];
  let update: UpdateState = { kind: "unknown" };
  serve({
    messages: { 10: [message(1, "One"), message(2, "Two")] },
    opened: () => formatted,
    outbox: () => outbox,
    failures: () => failures,
    strays: () => strays,
    update: () => update,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  const frame = await waitFor(() => {
    const found = document.querySelector("iframe");
    expect(found).toBeTruthy();
    return found as HTMLIFrameElement;
  });
  const list = screen.getByRole("listbox");
  expect(noticeArea().textContent).toBe("");
  // A frame that leaves the document, even for a moment, loads its message again.
  const moved: Node[] = [];
  const observer = new MutationObserver((changes) =>
    moved.push(...changes.flatMap(({ removedNodes }) => [...removedNodes])),
  );
  observer.observe(document.body, { childList: true, subtree: true });
  const stays = () => {
    moved.push(...observer.takeRecords().flatMap(({ removedNodes }) => [...removedNodes]));
    expect(moved.filter((node) => node.contains(frame) || node.contains(list))).toEqual([]);
    expect(document.querySelector("iframe")).toBe(frame);
    expect(screen.getByRole("listbox")).toBe(list);
    expect(screen.getByRole("option", { selected: true }).textContent).toContain("Two");
  };

  update = { kind: "available", version: "2.1.0" };
  await act(() => emit(UPDATE_EVENT));
  await screen.findByText("Version 2.1.0 available");
  stays();
  outbox = [unsent(1)];
  failures = [refused(5)];
  strays = [{ messageId: 7, accountId: 1, subject: "Stray" }];
  await act(() => emit(MAIL_EVENT, changed));
  await screen.findByText("Unsent 1");
  await screen.findByText("Stray");
  stays();
  // The list comes first, then the message, then what needs the user the most.
  const area = noticeArea();
  expect(list.compareDocumentPosition(area)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  expect(frame.compareDocumentPosition(area)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  const text = area.textContent ?? "";
  const places = ["Unsent 1", "failed to delete", "Stray", "2.1.0"].map((part) =>
    text.indexOf(part),
  );
  expect(places).not.toContain(-1);
  expect(places).toEqual([...places].sort((a, b) => a - b));

  outbox = [];
  failures = [];
  strays = [];
  await act(() => emit(MAIL_EVENT, changed));
  fireEvent.click(within(area).getByRole("button", { name: "Later" }));
  await waitFor(() => expect(area.textContent).toBe(""));
  stays();
  observer.disconnect();
});

test("each alert is added once and whole, whatever comes before or after it", async () => {
  let outbox: OutboxEntry[] = [];
  const failures = [refused(5)];
  serve({
    messages: { 10: [message(1, "One")] },
    outbox: () => outbox,
    failures: () => failures,
  });
  render(<App client={client()} />);
  await screen.findByText("One");
  // What a screen reader is told about: elements that are added, with what they say at that moment.
  const said: string[] = [];
  const observer = new MutationObserver((changes) => {
    for (const { addedNodes, type } of changes) {
      expect(type).toBe("childList");
      for (const node of addedNodes) {
        if (node instanceof HTMLElement) {
          const alerts = node.matches("[role=alert]") ? [node] : node.querySelectorAll("[role=alert]");
          said.push(...[...alerts].map((alert) => alert.textContent ?? ""));
        }
      }
    }
  });
  const list = await screen.findByRole("alert", { name: "Failed changes" });
  observer.observe(noticeArea(), {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["role", "aria-hidden", "inert", "hidden"],
  });
  outbox = [unsent(1)];
  await act(() => emit(MAIL_EVENT, changed));
  await screen.findByText("Unsent 1");
  await waitFor(() => expect(said).toHaveLength(1));
  expect(said[0]).toContain("Server error");
  expect(screen.getByRole("alert", { name: "Failed changes" })).toBe(list);

  // The same thing that fails once more is said once more.
  mockIPC((command) => {
    if (command.startsWith("action_")) {
      throw { code: "no_archive" };
    }
    return command === "query_outbox" ? outbox : command === "query_failures" ? failures : null;
  }, events);
  fireEvent.click(screen.getByText("One"));
  for (const count of [2, 3]) {
    fireEvent.keyDown(window, { key: "e" });
    await waitFor(() => expect(said).toHaveLength(count));
    expect(said.at(-1)).toBe("Action failed: No archive folder");
  }
  observer.disconnect();
});

test("the focus stays among the notices while there are any, then goes to the list", async () => {
  let outbox = [unsent(1, { state: "unknown", code: "interrupted" })];
  let failures = [refused(5)];
  const calls = serve({
    messages: { 10: [message(1, "One")] },
    outbox: () => outbox,
    failures: () => failures,
  });
  render(<App client={client()} />);
  const again = await screen.findByRole("button", { name: "Resend…" });
  again.focus();
  fireEvent.click(again);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(document.activeElement as Element);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Resend…" }));

  outbox = [];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(document.activeElement).toBe(noticeArea()));
  const dismiss = screen.getByRole("button", { name: "Dismiss" });
  dismiss.focus();
  failures = [];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("listbox")));
  // That is not a reason to open a message.
  expect(screen.queryByRole("option", { selected: true })).toBeNull();
  expect(calls.some(({ command }) => command === "query_message")).toBe(false);

  // Whoever is somewhere else stays there.
  failures = [refused(6)];
  await act(() => emit(MAIL_EVENT, changed));
  await screen.findByRole("button", { name: "Dismiss" });
  screen.getByRole("searchbox").focus();
  failures = [];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(noticeArea().textContent).toBe(""));
  expect(document.activeElement).toBe(screen.getByRole("searchbox"));
});

// Text for screen readers is positioned. Unless the pane around it is as well, the pane does not cut
// it off, and it makes the whole page taller than the window.
test("hidden text stays inside of the panes that scroll", async () => {
  const all = [message(1, "Newest", { seen: false }), message(2, "Older", { seen: false })];
  serve({
    folders: [folder(10, "INBOX", { role: "inbox", unread: 2 })],
    messages: { 10: [all[0] as MessageRow] },
    conversation: () => all,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Newest"));
  await screen.findByRole("list", { name: "Conversation" });
  const hidden = [...document.querySelectorAll(".sr-only")];
  // The strips of the conversation only scroll if there are many.
  const panes = new Set(hidden.map((text) => text.closest(".overflow-y-auto, ol")));
  // Folders, list, conversation and message.
  expect(panes.size).toBe(4);
  for (const pane of panes) {
    expect(pane?.className).toMatch(/(^| )(relative|absolute)( |$)/);
  }
});

const removals = (calls: Call[]) =>
  calls.filter(({ command }) => /^action_(move|archive|junk|delete)$/.test(command));
const inbox10: MailboxName = { kind: "folder", id: 10 };
const mail = [message(1, "One", { threadId: 7 }), message(2, "Two"), message(3, "Three")];

test("rows are archived and deleted, and the next one opens", async () => {
  const calls = serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  fireEvent.keyDown(window, { key: "Delete" });
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  // There is no older one, and the one before is on its way out, although the list still has it.
  fireEvent.click(screen.getByRole("button", { name: "Archive" }));
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  fireEvent.keyDown(window, { key: "e" });
  const targets = (ids: number[]) => ({ kind: "conversations", ids, mailbox: inbox10 });
  await waitFor(() =>
    expect(removals(calls)).toEqual([
      { command: "action_delete", args: { targets: targets([2]), forGood: false } },
      { command: "action_archive", args: { targets: targets([3]) } },
      { command: "action_archive", args: { targets: targets([7]) } },
    ]),
  );
});

test("what was removed is not opened, read or removed again, however long the list still shows it", async () => {
  const rows = mail.map((row) => ({ ...row, seen: row.id === 1 }));
  const calls = serve({ messages: { 10: rows }, isStuck: true });
  render(<App client={client()} />);
  const two = await screen.findByText("Two");
  stopClock();
  const start = performance.now();
  let passed = 0;
  vi.spyOn(performance, "now").mockImplementation(() => start + passed);
  const wait = () => {
    // Much longer than any row takes to leave.
    passed += 60_000;
    pass(60_000);
  };
  fireEvent.click(two);
  await untilThen(() => expect(screen.getByText("Text of 2")).toBeTruthy());
  fireEvent.keyDown(window, { key: "Delete" });
  await untilThen(() => expect(screen.getByText("Text of 3")).toBeTruthy());
  const from = calls.length;
  wait();
  fireEvent.keyDown(window, { key: "e" });
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  for (const key of ["j", "j", "k"]) {
    fireEvent.keyDown(window, { key });
  }
  fireEvent.click(two);
  fireEvent.click(two.closest("[role=option]")?.querySelector("[data-delete]") as Element);
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "End" });
  wait();
  expect(screen.getByText("Text of 1")).toBeTruthy();
  const later = calls.slice(from);
  expect(opened(later).map(({ args }) => args)).toEqual([{ messageId: 1 }]);
  expect(marks(later)).toEqual([markOf([3], "seen", true)]);
  expect(deletedIds(later)).toEqual([[3]]);
});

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
    // Some are done at once and some take longer, and the list is only read again later than that.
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

test("keys that were pressed before a command failed do nothing, and neither does a key that is held", async () => {
  const waiting: { resolve: (value: unknown) => void; reject: (reason: unknown) => void }[] = [];
  const calls = serve({
    messages: { 10: mail },
    archive: () => new Promise((resolve, reject) => waiting.push({ resolve, reject })),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  for (let press = 0; press < 3; press++) {
    fireEvent.keyDown(window, { key: "e" });
  }
  await waitFor(() => expect(waiting).toHaveLength(1));
  await act(async () => waiting[0]?.reject({ code: "store_failed" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByText("Text of 1")).toBeTruthy();
  expect(removals(calls)).toHaveLength(1);

  fireEvent.keyDown(window, { key: "e" });
  fireEvent.keyDown(window, { key: "e", repeat: true });
  await waitFor(() => expect(waiting).toHaveLength(2));
  await act(async () => waiting[1]?.resolve(null));
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(removals(calls)).toHaveLength(2);
});

/** The row that has this subject. */
const rowWith = async (subject: string) =>
  (await within(await screen.findByRole("listbox", { name: "Messages" })).findByText(subject)).closest(
    "[role=option]",
  ) as HTMLElement;
const clickBin = async (subject: string) =>
  void fireEvent.click((await rowWith(subject)).querySelector("[data-delete]") as Element);
/** Opens the menu of a row and returns what is in it. */
async function openRowMenu(subject: string): Promise<(string | null)[]> {
  fireEvent.contextMenu(await rowWith(subject), { button: 2, clientX: 5, clientY: 5 });
  return screen.getAllByRole("menuitem").map((item) => item.textContent);
}
const pick = (name: string) => void fireEvent.click(screen.getByRole("menuitem", { name }));
const opened = (calls: Call[]) => calls.filter(({ command }) => command === "query_message");
const conversationsOf = (ids: number[]) => ({ kind: "conversations", ids, mailbox: inbox10 });
const ALL_ITEMS = [
  "Reply",
  "Reply to all",
  "Forward",
  "Mark as read",
  "Add star",
  "Archive",
  "Move to…",
  "Mark as junk",
  "Delete",
];

test("a row can be deleted with the mouse without opening it", async () => {
  // The one that is opened below is read already, because on a busy computer it is shown for long enough to
  // become read.
  const calls = serve({ messages: { 10: mail.map((row) => ({ ...row, seen: row.id === 1 })) } });
  render(<App client={client()} />);
  await clickBin("Two");
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  expect(removals(calls)).toEqual([
    { command: "action_delete", args: { targets: conversationsOf([2]), forGood: false } },
  ]);
  expect(screen.getByText("No message selected")).toBeTruthy();
  // What is read stays, whatever is deleted around it.
  fireEvent.click(await rowWith("One"));
  await screen.findByText("Text of 1");
  await clickBin("Three");
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
  expect(screen.getByText("Text of 1")).toBeTruthy();
  expect(new Set(opened(calls).map(({ args }) => (args as { messageId: number }).messageId))).toEqual(
    new Set([1]),
  );
  expect(marks(calls)).toEqual([]);
});

test("the bin of the row that is read does what the key does, and the keys wait for it", async () => {
  const waiting: ((value: unknown) => void)[] = [];
  const calls = serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await rowWith("One"));
  await screen.findByText("Text of 1");
  mockSlowDelete(calls, waiting);
  await clickBin("One");
  // The same row twice is one row, and the key is for the next one.
  await clickBin("One");
  fireEvent.keyDown(window, { key: "Delete" });
  // Another row does not have to wait, and what waits for the first one does not go with it.
  await clickBin("Three");
  await waitFor(() => expect(waiting).toHaveLength(2));
  await act(async () => waiting[1]?.({ kind: "done" }));
  expect(waiting).toHaveLength(2);
  await act(async () => waiting[0]?.({ kind: "done" }));
  await waitFor(() => expect(waiting).toHaveLength(3));
  expect(deletedIds(calls)).toEqual([[7], [3], [2]]);
});

/** From now on, deleting takes until the test answers. */
function mockSlowDelete(calls: Call[], waiting: ((value: unknown) => void)[]) {
  mockIPC((command, args) => {
    calls.push({ command, args });
    if (command === "action_delete") {
      return new Promise((resolve) => waiting.push(resolve));
    }
    if (command === "query_undo") {
      return null;
    }
    return new Promise(() => {});
  }, events);
}
const deletedIds = (calls: Call[]) =>
  removals(calls).map(({ args }) => (args as { targets: { ids: number[] } }).targets.ids);

test("a row that is gone but still shown is not deleted twice", async () => {
  const calls = serve({
    messages: { 10: mail },
    // In the trash by now, where deleting is final.
    final: () => (deletedIds(calls).length > 1 ? 1 : 0),
    isStuck: true,
  });
  render(<App client={client()} />);
  await openRowMenu("Two");
  // The menu is still open while the key for another window, for example, deletes the row.
  const again = screen.getByRole("menuitem", { name: "Delete" });
  await clickBin("Two");
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
  await clickBin("Two");
  fireEvent.click(again);
  await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
  expect(deletedIds(calls)).toEqual([[2]]);
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a failed deletion is said and changes nothing", async () => {
  const calls = serve({
    messages: { 10: mail },
    final: () => {
      throw { code: "store_failed" };
    },
  });
  render(<App client={client()} />);
  fireEvent.click(await rowWith("One"));
  await screen.findByText("Text of 1");
  await clickBin("Two");
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Action failed: /);
  expect(screen.getByText("Text of 1")).toBeTruthy();
  // It can be tried again.
  await clickBin("Two");
  await waitFor(() => expect(deletedIds(calls)).toEqual([[2], [2]]));
});

test("the bin asks in the trash, and hides what was found", async () => {
  const calls = serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: mail },
    search: () => mail,
    final: ({ kind }) => (kind === "conversations" ? 1 : 0),
  });
  render(<App client={client()} />);
  expect((await rowWith("Two")).querySelector("[data-delete]")?.getAttribute("title")).toBe(
    "Delete forever",
  );
  await clickBin("Two");
  const dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Delete forever" }));
  await waitFor(() => expect(deletedIds(calls)).toEqual([[2], [2]]));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  searchNow("o");
  await screen.findByText("Found: 3");
  await clickBin("Three");
  await screen.findByText("Found: 2");
  expect(removals(calls).at(-1)?.args).toEqual({
    targets: { kind: "messages", ids: [3], mailbox: null },
    forGood: false,
  });
});

test("the menu of a row is for that row, which is not opened, and stays so with new mail", async () => {
  // The one that is opened is read already. Otherwise it would become read by itself after a while.
  const rows = { 10: mail.map((row) => ({ ...row, seen: row.id === 3 })) };
  const calls = serve({ messages: rows });
  render(<App client={client()} />);
  fireEvent.click(await rowWith("Three"));
  await screen.findByText("Text of 3");
  expect(await openRowMenu("Two")).toEqual(ALL_ITEMS);
  rows[10] = [message(9, "New", { receivedAt: 1_800_000_000 }), ...rows[10]];
  await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [] }));
  await rowWith("New");
  pick("Archive");
  await waitFor(() =>
    expect(removals(calls)).toEqual([
      { command: "action_archive", args: { targets: conversationsOf([2]) } },
    ]),
  );
  screen.getByRole("listbox", { name: "Messages" }).focus();
  await openRowMenu("One");
  expect(document.activeElement?.textContent).toBe("Reply");
  pick("Mark as read");
  // The keys go on working in the list.
  expect(document.activeElement).toBe(screen.getByRole("listbox", { name: "Messages" }));
  await openRowMenu("One");
  pick("Add star");
  await openRowMenu("One");
  pick("Reply to all");
  expect(marks(calls)).toEqual([
    { targets: conversationsOf([7]), mark: "seen", value: true },
    { targets: conversationsOf([7]), mark: "flagged", value: true },
  ]);
  expect(calls.find(({ command }) => command === "action_answer")?.args).toEqual({
    messageId: 1,
    kind: "reply_all",
  });
  await openRowMenu("New");
  pick("Move to…");
  await screen.findByRole("dialog", { name: "Move to" });
  // Only the one that was chosen has ever been opened.
  expect(screen.getByText("Text of 3")).toBeTruthy();
  const ids = opened(calls).map(({ args }) => (args as { messageId: number }).messageId);
  expect(new Set(ids)).toEqual(new Set([3]));
});

test("the menu of several rows is for all of them, and has only what can be done", async () => {
  const calls = serve({
    ...twoAccounts,
    messages: {
      10: [message(1, "One", { draft: true }), message(3, "Three")],
      20: [message(2, "Two", { accountId: 2, flagged: true })],
    },
  });
  render(<App client={client()} />);
  expect(await openRowMenu("One")).toEqual([
    "Continue editing",
    "Mark as unread",
    "Add star",
    "Archive",
    "Move to…",
    "Delete",
  ]);
  pick("Continue editing");
  expect(calls.at(-1)).toEqual({ command: "action_edit_draft", args: { messageId: 1 } });
  fireEvent.click(await rowWith("One"));
  fireEvent.click(await rowWith("Two"), { ctrlKey: true });
  await screen.findByText("2 conversations selected");
  // Of two accounts, and the keys act on the second one, which has a star.
  expect(await openRowMenu("One")).toEqual([
    "Mark as unread",
    "Remove star",
    "Archive",
    "Mark as junk",
    "Delete",
  ]);
  pick("Delete");
  await waitFor(() => expect(deletedIds(calls)).toEqual([[1, 2]]));
  await clickBin("Three");
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  expect(removals(calls).at(-1)?.args).toMatchObject({
    targets: { kind: "conversations", ids: [3], mailbox: { kind: "inboxes" } },
  });
});

test("what the menu says about the message that is read counts", async () => {
  let answer = (_: Opened) => {};
  const calls = serve({
    messages: { 10: [message(2, "Two", { seen: false })] },
    opened: () => new Promise((resolve) => (answer = resolve)) as unknown as Opened,
  });
  render(<App client={client()} />);
  const row = await rowWith("Two");
  fireEvent.click(row);
  await waitFor(() => expect(opened(calls)).toHaveLength(1));
  // It is marked by itself a while after this, unless the user has said something.
  const text = { kind: "ready", text: "Here", hasHtml: false } as const;
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    answer({ ...text, attachments: [], remotePictures: { kind: "none" }, recipients: { to: [], cc: [], bcc: [] } });
    await untilThen(() => expect(screen.getByText("Here")).toBeTruthy());
    fireEvent.contextMenu(row, { button: 2, clientX: 5, clientY: 5 });
    pick("Mark as read");
    pass(READ_DELAY_MS * 2);
    expect(marks(calls)).toEqual([{ targets: conversationsOf([2]), mark: "seen", value: true }]);
  } finally {
    vi.useRealTimers();
  }
});

test("in a search, the menu goes by the message that it is for", async () => {
  const calls = serve({
    messages: { 10: [] },
    search: () => [message(5, "Five", { isJunk: true }), message(6, "Six")],
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("i");
  await screen.findByText("Found: 2");
  expect(await openRowMenu("Six")).toContain("Mark as junk");
  expect(await openRowMenu("Five")).toContain("Not junk");
  pick("Not junk");
  await screen.findByText("Found: 1");
  expect(removals(calls).map(({ args }) => args)).toEqual([
    { targets: { kind: "messages", ids: [5], mailbox: null }, isJunk: false },
  ]);
});

test("the message that is read can be answered and forwarded", async () => {
  const calls = serve({
    messages: { 10: [message(1, "Report", { draft: true }), message(2, "Letter")] },
  });
  render(<App client={client()} />);
  const answers = () =>
    calls.filter(({ command }) => command === "action_answer").map(({ args }) => args);
  fireEvent.keyDown(document.body, { key: "r" });
  fireEvent.click(await screen.findByRole("option", { name: /Letter/ }));
  for (const name of ["Reply", "Reply to all", "Forward"]) {
    fireEvent.click(await screen.findByRole("button", { name }));
  }
  for (const key of ["r", "a", "f"]) {
    fireEvent.keyDown(document.body, { key });
    // Holding the key does not open more windows.
    fireEvent.keyDown(document.body, { key, repeat: true });
    fireEvent.keyDown(document.body, { key, ctrlKey: true });
  }
  const kinds = ["reply", "reply_all", "forward"];
  expect(answers()).toEqual([...kinds, ...kinds].map((kind) => ({ messageId: 2, kind })));

  fireEvent.click(screen.getByRole("option", { name: /Report/ }));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Reply" })).toBeNull());
  fireEvent.keyDown(document.body, { key: "r" });
  expect(answers().length).toBe(6);
});

test("drafts open in a window for writing, but not by just looking at them", async () => {
  const calls = serve({
    messages: { 10: [message(1, "Report", { draft: true }), message(2, "Letter")] },
    strays: [{ messageId: 9, accountId: 1, subject: "Lost" }],
  });
  render(<App client={client()} />);
  const edited = () =>
    calls.filter(({ command }) => command === "action_edit_draft").map(({ args }) => args);
  const row = await screen.findByRole("option", { name: /Report/ });
  expect(row.textContent).toContain("Draft");
  fireEvent.click(row);
  // One is for the draft in the list above.
  const buttons = () => screen.getAllByRole("button", { name: "Continue editing" });
  await waitFor(() => expect(buttons().length).toBe(2));
  expect(edited()).toEqual([]);
  fireEvent.doubleClick(row);
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" });
  expect(edited()).toEqual([{ messageId: 1 }, { messageId: 1 }]);
  // Two clicks on the star are for the star.
  fireEvent.doubleClick(row.querySelector("[data-star]") as Element);
  expect(edited()).toHaveLength(2);
  const strays = screen.getByRole("region", { name: "Drafts without a folder" });
  expect(strays.textContent).toContain("Lost");
  fireEvent.click(within(strays).getByRole("button"));
  expect(edited().at(-1)).toEqual({ messageId: 9 });

  const other = screen.getByRole("option", { name: /Letter/ });
  fireEvent.click(other);
  fireEvent.doubleClick(other);
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" });
  expect(edited().length).toBe(3);
  expect(buttons().length).toBe(1);
});

test("that a draft cannot be opened can be dismissed", async () => {
  serve({
    messages: { 10: [message(1, "Report", { draft: true })] },
    strays: [{ messageId: 9, accountId: 1, subject: "Lost" }],
  });
  render(<App client={client()} />);
  const strays = await screen.findByRole("region", { name: "Drafts without a folder" });
  mockIPC(() => {
    throw { code: "window_failed" };
  }, events);
  fireEvent.click(within(strays).getByRole("button", { name: "Continue editing" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/^Cannot open message: /);
  const dismiss = screen.getByRole("button", { name: "Dismiss" });
  dismiss.focus();
  fireEvent.click(dismiss);
  expect(screen.queryByRole("alert")).toBeNull();
  // The other notice is still there.
  expect(document.activeElement).toBe(noticeArea());
});

test("nothing is deleted for good without asking", async () => {
  const calls = serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: mail },
    final: () => 1200,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.click(screen.getByRole("button", { name: "Delete forever" }));
  let dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  expect(dialog.textContent).toContain("1,200");
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const forGood = () => removals(calls).map(({ args }) => (args as { forGood: boolean }).forGood);
  expect(forGood()).toEqual([false]);
  expect(screen.getByText("Text of 1")).toBeTruthy();

  fireEvent.keyDown(window, { key: "Delete" });
  dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Delete forever" }));
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(forGood()).toEqual([false, false, true]);
});

test("a question about one row stops the keys that wait for another one", async () => {
  let done = (_: unknown) => {};
  const calls = serve({
    folders: [folder(12, "Trash", { role: "trash" })],
    messages: { 12: mail },
    final: () => 1,
    archive: () => new Promise((resolve) => (done = resolve)),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "e" });
  fireEvent.keyDown(window, { key: "!" });
  await clickBin("Three");
  await screen.findByRole("dialog", { name: "Delete forever?" });
  await act(async () => done(null));
  await screen.findByText("Text of 2");
  expect(removals(calls).map(({ command }) => command)).toEqual(["action_archive", "action_delete"]);
});

describe.each(["Cancel", "go on"])("keys that were pressed before a question, then %s", (answer) => {
  test("do nothing after deleting for good", async () => {
    const calls = serve({
      folders: [folder(12, "Trash", { role: "trash" })],
      messages: { 12: mail },
      final: () => 1,
    });
    render(<App client={client()} />);
    fireEvent.click(await screen.findByText("One"));
    await screen.findByText("Text of 1");
    fireEvent.keyDown(window, { key: "Delete" });
    fireEvent.keyDown(window, { key: "!" });
    const dialog = await screen.findByRole("dialog", { name: "Delete forever?" });
    const button = answer === "Cancel" ? "Cancel" : "Delete forever";
    fireEvent.click(within(dialog).getByRole("button", { name: button }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await screen.findByText(answer === "Cancel" ? "Text of 1" : "Text of 2");
    expect(removals(calls).map(({ command }) => command)).toEqual(
      answer === "Cancel" ? ["action_delete"] : ["action_delete", "action_delete"],
    );
    // What is pressed from now on counts again.
    fireEvent.keyDown(window, { key: "!" });
    await waitFor(() => expect(removals(calls).at(-1)?.command).toBe("action_junk"));
  });

  test("do nothing after moving", async () => {
    let done = (_: unknown) => {};
    const calls = serve({
      folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
      messages: { 10: mail },
      archive: () => new Promise((resolve) => (done = resolve)),
    });
    render(<App client={client()} />);
    fireEvent.click(await screen.findByText("One"));
    await screen.findByText("Text of 1");
    for (const key of ["e", "m", "!"]) {
      fireEvent.keyDown(window, { key });
    }
    await waitFor(() => expect(removals(calls)).toHaveLength(1));
    await act(async () => done(null));
    const dialog = await screen.findByRole("dialog", { name: "Move to" });
    fireEvent.click(
      answer === "Cancel"
        ? within(dialog).getByRole("button", { name: "Cancel" })
        : await within(dialog).findByRole("option", { name: "Work" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await screen.findByText(answer === "Cancel" ? "Text of 2" : "Text of 3");
    expect(removals(calls).map(({ command }) => command)).toEqual(
      answer === "Cancel" ? ["action_archive"] : ["action_archive", "action_move"],
    );
  });
});

test("the folder to move to can be found by typing", async () => {
  const calls = serve({
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(11, "Work"),
      folder(12, "Work/Travel"),
      folder(13, "Deleted", { role: "trash" }),
      folder(14, "Locked", { selectable: false }),
    ],
    messages: { 10: mail },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "m" });
  const dialog = await screen.findByRole("dialog", { name: "Move to" });
  const options = () =>
    within(dialog)
      .getAllByRole("option")
      .map((option) => option.textContent);
  expect(options()).toEqual(["Trash", "Work", "Work / Travel"]);
  const box = within(dialog).getByRole("combobox");
  fireEvent.change(box, { target: { value: "WORK" } });
  expect(options()).toEqual(["Work", "Work / Travel"]);
  fireEvent.keyDown(box, { key: "ArrowDown" });
  fireEvent.keyDown(box, { key: "Enter" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  const targets = { kind: "conversations", ids: [7], mailbox: inbox10 };
  expect(removals(calls)).toEqual([
    { command: "action_move", args: { targets, folderId: 12 } },
  ]);
});

test("one message of a conversation can be deleted alone", async () => {
  let all = [message(1, "Newest"), message(2, "Middle"), message(3, "Oldest")];
  const calls = serve({ messages: { 10: [all[0] as MessageRow] }, conversation: () => all });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Newest"));
  await screen.findByRole("list", { name: "Conversation" });
  fireEvent.keyDown(window, { key: "n" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  chooseInCard("Delete only this message");
  const targets = { kind: "messages", ids: [2], mailbox: inbox10 };
  await waitFor(() =>
    expect(removals(calls)).toEqual([
      { command: "action_delete", args: { targets, forGood: false } },
    ]),
  );
  all = all.filter(({ id }) => id !== 2);
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [2] }),
  );
  expect(await screen.findByText("Text of 3")).toBeTruthy();

  // The key is for the row in the list.
  fireEvent.keyDown(window, { key: "Delete" });
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  expect(removals(calls)[1]?.args).toMatchObject({ targets: { kind: "conversations" } });
});

type RemovalCase = {
  /** How the names of the buttons start. */
  prefix?: string;
  /** What the buttons and the keys act on. */
  buttons: Targets;
  keys: Targets;
  /** What the items of the menu act on, if there are any. */
  menu?: Targets;
  hasKeyNames?: boolean;
  isTrash?: boolean;
  /** Prepares what is shown. The message with the ID 2 is read then. */
  open: () => Promise<Call[]>;
};
const whole: Targets = { kind: "conversations", ids: [7], mailbox: inbox10 };
const alone = (id: number, mailbox: MailboxName | null = inbox10): Targets => ({
  kind: "messages",
  ids: [id],
  mailbox,
});
const thread = [1, 2, 3].map((id) => message(id, `Part ${id}`, { threadId: 7, threadSize: 3 }));
const PREFIX = "Whole conversation: ";
const removalFolders = (role: FolderView["role"]) => [
  folder(10, "Shown", { role }),
  folder(11, "Target"),
];
async function openThread(role: FolderView["role"], shown = thread): Promise<Call[]> {
  const calls = serve({
    folders: removalFolders(role),
    messages: { 10: [shown[0] as MessageRow] },
    conversation: () => shown,
  });
  render(<App client={client()} />);
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  await screen.findByText("Text of 1");
  if (shown.length > 1) {
    fireEvent.keyDown(window, { key: "n" });
    await screen.findByText("Text of 2");
  }
  return calls;
}

const removalCases: [string, RemovalCase][] = [
  [
    "a conversation",
    {
      prefix: PREFIX,
      buttons: whole,
      keys: whole,
      menu: alone(2),
      open: () => openThread("inbox"),
    },
  ],
  [
    "a conversation in the trash",
    {
      prefix: PREFIX,
      buttons: whole,
      keys: whole,
      menu: alone(2),
      isTrash: true,
      open: () => openThread("trash"),
    },
  ],
  [
    "a conversation of one message",
    {
      buttons: whole,
      keys: whole,
      open: () => openThread("inbox", [{ ...(thread[0] as MessageRow), threadSize: 1 }]),
    },
  ],
  [
    "a conversation of one message in the trash",
    {
      buttons: whole,
      keys: whole,
      isTrash: true,
      open: () => openThread("trash", [{ ...(thread[0] as MessageRow), threadSize: 1 }]),
    },
  ],
  ...([false, true] as const).map((isTrash): [string, RemovalCase] => [
    `a message without its conversation${isTrash ? " in the trash" : ""}`,
    {
      buttons: alone(2),
      keys: alone(2),
      isTrash,
      open: async () => {
        updateSettings({ conversations: false });
        const calls = serve({
          folders: removalFolders(isTrash ? "trash" : "inbox"),
          messages: { 10: thread },
          conversation: () => thread,
        });
        render(<App client={client()} />);
        fireEvent.click(await screen.findByText("Part 2"));
        await screen.findByText("Text of 2");
        return calls;
      },
    },
  ]),
  ...([false, true] as const).map((isTrash): [string, RemovalCase] => [
    `a found message${isTrash ? ", with the trash open" : ""}`,
    {
      buttons: alone(2, null),
      keys: alone(2, null),
      open: () => openFound("Part 2", isTrash),
    },
  ]),
  [
    "another message of the conversation of a found one",
    {
      buttons: alone(2, null),
      keys: alone(1, null),
      hasKeyNames: false,
      open: async () => {
        const calls = await openFound("Part 1", false);
        fireEvent.keyDown(window, { key: "n" });
        await screen.findByText("Text of 2");
        return calls;
      },
    },
  ],
];
async function openFound(subject: string, isTrash: boolean): Promise<Call[]> {
  const calls = serve({
    folders: removalFolders(isTrash ? "trash" : "inbox"),
    messages: { 10: [] },
    conversation: () => thread,
    search: () => thread,
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("part");
  fireEvent.click(await screen.findByText(subject));
  await screen.findByRole("list", { name: "Conversation" });
  await screen.findByText(`Text of ${subject.slice(-1)}`);
  return calls;
}

// Which messages are removed. A wrong answer here deletes mail that the user wants to keep.
describe.each(removalCases)("what is removed while reading %s", (_, wanted) => {
  const { prefix = "", isTrash = false, hasKeyNames = true, menu } = wanted;
  const names = {
    archive: "Archive",
    move: "Move to…",
    junk: "Mark as junk",
    delete: isTrash ? "Delete forever" : "Delete",
  };
  const single = {
    archive: "Archive only this message",
    move: "Move only this message to…",
    junk: "Mark only this message as junk",
    delete: isTrash ? "Delete only this message forever" : "Delete only this message",
  };
  const keyOf = { archive: "e", move: "m", junk: "!", delete: "Delete" };
  const shownKeys = { archive: "E", move: "M", junk: "!", delete: "Del" };

  describe.each(["archive", "move", "junk", "delete"] as const)("%s", (removal) => {
    const check = async (calls: Call[], targets: Targets) => {
      if (removal === "move") {
        const dialog = await screen.findByRole("dialog", { name: "Move to" });
        fireEvent.click(await within(dialog).findByRole("option", { name: "Target" }));
      }
      await waitFor(() => expect(removals(calls)).toHaveLength(1));
      expect(removals(calls)).toEqual([
        {
          command: `action_${removal}`,
          args: {
            targets,
            ...(removal === "move" && { folderId: 11 }),
            ...(removal === "junk" && { isJunk: true }),
            ...(removal === "delete" && { forGood: false }),
          },
        },
      ]);
    };

    test("with the button", async () => {
      const calls = await wanted.open();
      const button = screen.getByRole("button", { name: prefix + names[removal] });
      expect(button.getAttribute("aria-keyshortcuts")).toBe(
        hasKeyNames ? shownKeys[removal] : null,
      );
      expect(button.title).toBe(
        prefix + names[removal] + (hasKeyNames ? ` (${shownKeys[removal]})` : ""),
      );
      fireEvent.click(button);
      await check(calls, wanted.buttons);
    });

    test("with the key", async () => {
      const calls = await wanted.open();
      fireEvent.keyDown(window, { key: keyOf[removal] });
      await check(calls, wanted.keys);
    });

    test("with the menu", async () => {
      const calls = await wanted.open();
      const all = within(openCardMenu()).getAllByRole("menuitem");
      const items = all.filter((item) => item.textContent !== "Print…");
      if (!menu) {
        // A narrow bar has no room for this one. The others would be there twice.
        expect(items.map((item) => item.textContent)).toEqual([names.junk]);
        if (removal === "junk") {
          fireEvent.click(items[0] as HTMLElement);
          await check(calls, wanted.buttons);
        }
        return;
      }
      expect(items.map((item) => item.textContent)).toEqual(Object.values(single));
      fireEvent.click(items.find((item) => item.textContent === single[removal]) as HTMLElement);
      await check(calls, menu);
    });
  });
});

/** A mailbox that remembers what was archived, as Rust does. */
function withUndo(change: Mailbox = {}) {
  const steps: Undoable[] = [];
  const rows = { 10: mail };
  return serve({
    messages: rows,
    archive: (targets) => {
      const { ids } = targets as { ids: number[] };
      const gone = mail.filter((row) => ids.includes(row.threadId));
      rows[10] = rows[10].filter((row) => !gone.includes(row));
      steps.push({ id: steps.length + 5, kind: "archive", messages: gone.length });
      return undefined;
    },
    undoable: () => steps.at(-1) ?? null,
    undo: () => {
      const step = steps.pop();
      rows[10] = mail;
      return step ? { count: step.messages, messages: [2], left: 0 } : null;
    },
    ...change,
  });
}
const undoStatus = () => document.querySelector("[data-undo]") as HTMLElement;
const undos = (calls: Call[]) => calls.filter(({ command }) => command === "action_undo");

test("what was archived can be undone with a button, and is chosen again", async () => {
  const calls = withUndo();
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  // What was done before this window was opened is not offered.
  expect(undoStatus().textContent).toBe("");
  fireEvent.keyDown(window, { key: "e" });
  await within(undoStatus()).findByText("Archived: 1");
  await screen.findByText("Text of 3");
  const button = within(undoStatus()).getByRole("button", { name: "Undo" });
  button.focus();
  fireEvent.click(button);
  await within(undoStatus()).findByText("Put back: 1");
  await screen.findByText("Text of 2");
  expect(undos(calls)).toEqual([{ command: "action_undo", args: { id: null } }]);
  // The button is gone. The focus is somewhere useful.
  expect(document.activeElement).not.toBe(document.body);
});

test("Z and Ctrl+Z undo, but not in a text field, and say if there is nothing", async () => {
  const calls = withUndo();
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "e" });
  await within(undoStatus()).findByText("Archived: 1");
  const search = screen.getByRole("searchbox");
  search.focus();
  fireEvent.keyDown(search, { key: "z" });
  fireEvent.keyDown(search, { key: "z", ctrlKey: true });
  expect(undos(calls)).toHaveLength(0);
  fireEvent.keyDown(window, { key: "z", ctrlKey: true, shiftKey: true });
  expect(undos(calls)).toHaveLength(0);
  fireEvent.keyDown(window, { key: "z" });
  await within(undoStatus()).findByText("Put back: 1");
  fireEvent.keyDown(window, { key: "z", ctrlKey: true });
  await within(undoStatus()).findByText("Nothing to undo");
  // Holding the key does not go on and on.
  fireEvent.keyDown(window, { key: "z", repeat: true });
  expect(undos(calls)).toHaveLength(2);
});

test("the offer goes away after a while, but not from under the pointer", async () => {
  withUndo();
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    fireEvent.keyDown(window, { key: "e" });
    await untilThen(() => expect(undoStatus().textContent).toContain("Archived: 1"));
    const card = undoStatus().firstElementChild as HTMLElement;
    fireEvent.pointerEnter(card);
    pass(OFFER_MS * 2);
    expect(undoStatus().textContent).toContain("Archived: 1");
    fireEvent.pointerLeave(card);
    pass(OFFER_MS - 1);
    expect(undoStatus().textContent).toContain("Archived: 1");
    pass(1);
    expect(undoStatus().textContent).toBe("");
  } finally {
    vi.useRealTimers();
  }
});

test("what could only be done in part can be undone, and says what stays", async () => {
  let step: Undoable | null = null;
  withUndo({
    archive: () => {
      step = { id: 9, kind: "archive", messages: 2 };
      throw { code: "no_archive" };
    },
    undoable: () => step,
    undo: () => ({ count: 1, messages: [1], left: 1 }),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  fireEvent.keyDown(window, { key: "e" });
  await screen.findByText(/No archive folder/);
  await within(undoStatus()).findByText("Archived: 2");
  fireEvent.keyDown(window, { key: "z" });
  await within(undoStatus()).findByText("Put back: 1, not possible: 1");
  expect(screen.queryByText(/No archive folder/)).toBeNull();
});

test("what was deleted from the results of a search comes back there", async () => {
  let step: Undoable | null = null;
  serve({
    messages: { 10: [] },
    search: () => mail,
    final: () => {
      step = { id: 1, kind: "delete", messages: 1 };
      return 0;
    },
    undoable: () => step,
    undo: () => ({ count: 1, messages: [2], left: 0 }),
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("o");
  await screen.findByText("Found: 3");
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  fireEvent.keyDown(window, { key: "Delete" });
  await screen.findByText("Found: 2");
  fireEvent.keyDown(window, { key: "z" });
  await screen.findByText("Found: 3");
});

test("in the junk folder, messages are said not to be junk", async () => {
  const junk = { isJunk: true };
  const calls = serve({
    folders: [folder(10, "Spam", { role: "junk" })],
    messages: { 10: [message(1, "One", junk), message(2, "Two", junk), message(3, "Three", junk)] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  expect(screen.queryByRole("button", { name: "Mark as junk" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Not junk" }));
  await screen.findByText("Text of 2");
  // With a Chinese input method.
  fireEvent.keyDown(window, { key: "！" });
  await screen.findByText("Text of 3");
  const targets = (id: number) => ({ kind: "conversations", ids: [id], mailbox: inbox10 });
  expect(removals(calls).map(({ args }) => args)).toEqual([
    { targets: targets(1), isJunk: false },
    { targets: targets(2), isJunk: false },
  ]);
});

test("several rows can be junk, a draft cannot, and what was found is hidden then", async () => {
  const calls = serve({
    messages: { 10: [message(1, "One", { draft: true }), message(2, "Two"), message(3, "Three")] },
    search: () => [message(5, "Five", { isJunk: true }), message(6, "Six")],
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  expect(screen.queryByRole("button", { name: "Mark as junk" })).toBeNull();
  fireEvent.click(screen.getByText("Two"));
  fireEvent.click(screen.getByText("Three"), { ctrlKey: true });
  await screen.findByText("2 conversations selected");
  fireEvent.click(screen.getByRole("button", { name: "Mark as junk" }));
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  expect(removals(calls)[0]?.args).toMatchObject({ targets: { ids: [2, 3] }, isJunk: true });

  searchNow("i");
  await screen.findByText("Found: 2");
  fireEvent.click(await screen.findByText("Five"));
  await screen.findByText("Text of 5");
  fireEvent.click(screen.getByRole("button", { name: "Not junk" }));
  await screen.findByText("Found: 1");
  await screen.findByText("Text of 6");
  expect(removals(calls)[1]?.args).toMatchObject({ targets: { ids: [5] }, isJunk: false });
  expect(await screen.findByRole("button", { name: "Mark as junk" })).toBeTruthy();
});

test("the buttons say that they are for a conversation before its messages are read", async () => {
  const calls = serve({
    messages: { 10: [thread[0] as MessageRow] },
    conversation: () => new Promise<never>(() => {}) as unknown as MessageRow[],
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Part 1"));
  await screen.findByText("Text of 1");
  fireEvent.click(screen.getByRole("button", { name: `${PREFIX}Delete` }));
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  expect(removals(calls)[0]?.args).toMatchObject({ targets: whole });
});

test("the buttons stay when the next message opens, and the focus stays in the pane", async () => {
  serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  const button = screen.getByRole("button", { name: "Archive" });
  button.focus();
  fireEvent.click(button);
  await screen.findByText("Text of 2");
  expect(document.activeElement).toBe(button);

  act(() => screen.getByRole("article").focus());
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 3");
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Three" }));
});

test("the card says who has written, and the address unless there are several", async () => {
  const people = [
    { name: "Ann", email: "ann@example.com" },
    { name: null, email: "bob@example.com" },
  ];
  serve({
    messages: {
      10: [
        message(1, "One", { from: people.slice(0, 1) }),
        message(2, "Two", { from: people }),
        message(3, "Three", { from: people.slice(1) }),
      ],
    },
  });
  render(<App client={client()} />);
  await messageOptions();
  const senders = async (id: number) => {
    fireEvent.keyDown(window, { key: "j" });
    await screen.findByText(`Text of ${id}`);
    const texts = screen.getByRole("article").querySelectorAll("header p > [title]");
    return [...texts].map((element) => element.textContent);
  };
  expect(await senders(1)).toEqual(["Ann", "ann@example.com"]);
  expect(await senders(2)).toEqual(["Ann, bob@example.com"]);
  expect(await senders(3)).toEqual(["bob@example.com"]);
});

test("the card says whom a message is for, and lists everybody with their address on demand", async () => {
  const person = (name: string) => ({ name, email: `${name.toLowerCase()}@example.com` });
  const many = Array.from({ length: 60 }, (_, index) => person(`P${index + 1}`));
  const nobody = { to: [], cc: [], bcc: [] };
  serve({
    messages: {
      10: [
        message(1, "One", { to: many.slice(0, 3), toCount: 60, cc: [person("Cora")], ccCount: 1 }),
        message(2, "Two"),
      ],
    },
    opened: (id) => ({
      kind: "ready",
      text: `Text of ${id}`,
      hasHtml: false,
      remotePictures: { kind: "none" },
      attachments: [],
      recipients: id === 1 ? { to: many, cc: [person("Cora")], bcc: [person("Bea")] } : nobody,
    }),
  });
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 1");
  const card = () => within(screen.getByRole("article"));
  const line = card().getByRole("button", { name: /^(To |\(no)/ });
  expect(line.textContent).toBe("To P1, P2, P3 and 57 moreCc CoraBcc Bea");
  expect(card().queryByText(/p1@example.com/)).toBeNull();

  fireEvent.click(line);
  expect(line.getAttribute("aria-expanded")).toBe("true");
  const list = document.getElementById(line.getAttribute("aria-controls") as string) as HTMLElement;
  expect([...list.querySelectorAll("dt")].map((term) => term.textContent)).toEqual(["From", "To", "Cc", "Bcc"]);
  expect(list.textContent).toContain("Sender 1 <s1@example.com>");
  expect(list.textContent).toContain("Cora <cora@example.com>");
  expect(list.textContent).toContain("Bea <bea@example.com>");
  expect(list.textContent).toContain("P50 <p50@example.com>");
  expect(list.textContent).not.toContain("P51");
  const all = within(list).getByRole("button", { name: "Show all 60" });
  all.focus();
  fireEvent.click(all);
  expect(list.textContent).toContain("P60 <p60@example.com>");
  // The button is gone, but not the focus.
  expect(list.contains(document.activeElement)).toBe(true);
  fireEvent.click(line);
  expect(list.isConnected).toBe(false);

  // The next message starts with the line again.
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 2");
  expect(card().getByRole("button", { name: /^(To |\(no)/ }).textContent).toBe("(no recipients)");
});

test("what the user has written says whom it is for, in lists and conversations", async () => {
  const ben = { name: "Ben", email: "ben@example.com" };
  const written = { isOutgoing: true, from: [{ name: "Me", email: "a@example.com" }] };
  const sent = message(1, "One", { ...written, to: [ben], toCount: 1, threadSize: 2 });
  serve({
    messages: {
      10: [
        sent,
        message(2, "Two", { ...written, cc: [ben, { name: null, email: "c@example.com" }], ccCount: 2 }),
        message(3, "Three", { ...written, draft: true }),
        message(4, "Four", { to: [ben], toCount: 1 }),
      ],
    },
    conversation: () => [message(5, "One", { threadId: 1 }), sent],
  });
  render(<App client={client()} />);
  const people = (await messageOptions()).map((row) => row.querySelector("span.truncate")?.textContent);
  expect(people).toEqual([
    "To Ben",
    "To Ben, c@example.com",
    expect.stringContaining("(no recipients)"),
    "Sender 4",
  ]);
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText(/^Text of/);
  const strips = () =>
    [...document.querySelectorAll("[data-strip]")].map((strip) => strip.textContent);
  await waitFor(() => expect(strips()).toHaveLength(1));
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(window, { key: "n" });
  await waitFor(() => expect(strips()[0]).toMatch(/Sender 5|To Ben/));
});

test("a deleted message leaves the results of a search", async () => {
  const calls = serve({ messages: { 10: [] }, search: () => mail });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("o");
  await screen.findByText("Found: 3");
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  fireEvent.keyDown(window, { key: "Delete" });
  expect(await screen.findByText("Found: 2")).toBeTruthy();
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(removals(calls)[0]?.args).toEqual({
    targets: { kind: "messages", ids: [2], mailbox: null },
    forGood: false,
  });
});

/** What moves of a row, once there were some frames. A busy computer may draw none in a given time. */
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
  // Several. The first two are on their way out, and cannot be chosen any more.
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

test("a row says what is known about a message, also to screen readers", async () => {
  serve({
    ...twoAccounts,
    messages: {
      10: [
        message(1, "One", {
          seen: false,
          flagged: true,
          answered: true,
          draft: true,
          hasAttachments: true,
          threadSize: 4,
          preview: "How it begins",
        }),
      ],
      20: [message(2, "Two", { accountId: 2 })],
    },
  });
  render(<App client={client()} />);
  await screen.findByText("One");
  const [first, second] = await messageOptions();
  const all = ["Unread", "Draft", "Sender 1", "4 messages", "Replied", "Starred", "One", "How it begins", "a@example.com"];
  for (const text of all) {
    expect(first?.textContent).toContain(text);
  }
  expect(within(first as HTMLElement).getByLabelText("Has attachments")).toBeTruthy();
  for (const text of ["Unread", "Draft", "messages", "Replied", "Starred"]) {
    expect(second?.textContent).not.toContain(text);
  }
  // Both have the same domain, so the part before it is shown.
  expect(within(second as HTMLElement).getByTitle("b@example.com").textContent).toMatch(/^b/);
});

test("without results there is a way out", async () => {
  serve({ ...twoAccounts, search: (_, accountId) => (accountId === 2 ? mail : []) });
  render(<App client={client()} />);
  await screen.findByText("One");
  searchNow("nothing");
  expect(await screen.findByText("No results")).toBeTruthy();
  // It is only said, not shown.
  const status = screen.getByText("Found: 0");
  expect(status.closest("[role=status]")).toBeTruthy();
  expect(status.classList.contains("sr-only")).toBe(true);

  // Another account can still be chosen.
  fireEvent.change(screen.getByRole("combobox", { name: "Search in" }), { target: { value: "2" } });
  const count = await screen.findByText("Found: 3");
  expect(count.classList.contains("sr-only")).toBe(false);
  fireEvent.change(screen.getByRole("combobox", { name: "Search in" }), { target: { value: "" } });
  await screen.findByText("No results");
  const [, clear] = screen.getAllByRole("button", { name: "Clear search" });
  fireEvent.click(clear as HTMLElement);
  expect(await screen.findByText("One")).toBeTruthy();
  const box = screen.getByRole<HTMLInputElement>("searchbox");
  expect(box.value).toBe("");
  expect(document.activeElement).toBe(box);
});

test("messages of several accounts cannot be moved together", async () => {
  serve({
    ...twoAccounts,
    messages: { 10: [message(1, "One")], 20: [message(2, "Two", { accountId: 2 })] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  fireEvent.click(await screen.findByText("Two"), { ctrlKey: true });
  fireEvent.click(await screen.findByRole("button", { name: "Move to…" }));
  const dialog = await screen.findByRole("dialog", { name: "Move to" });
  expect(dialog.textContent).toContain("Cannot move messages from different accounts");
  expect(within(dialog).queryByRole("option")).toBeNull();
});

test("says so if there is no folder to archive to", async () => {
  serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  mockIPC(() => {
    throw { code: "no_archive" };
  }, events);
  fireEvent.keyDown(window, { key: "e" });
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Action failed: No archive folder",
  );
  expect(screen.getByText("Text of 1")).toBeTruthy();
});

test("what could not be done can be dismissed, and is said again the next time", async () => {
  serve({
    messages: { 10: [message(1, "One")] },
    archive: () => {
      throw { code: "no_archive" };
    },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  for (let i = 0; i < 2; i++) {
    fireEvent.keyDown(window, { key: "e" });
    await screen.findByText(/^Action failed: /);
    const dismiss = within(noticeArea()).getByRole("button", { name: "Dismiss" });
    dismiss.focus();
    fireEvent.click(dismiss);
    expect(screen.queryByText(/^Action failed: /)).toBeNull();
    // It was the last one, so the keys work in the list again.
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("listbox")));
  }
});

/** Chooses an action in the menu of a folder or an account. */
async function chooseAction(folderName: string, action: string) {
  fireEvent.click(await screen.findByRole("button", { name: `${folderName} actions` }));
  fireEvent.click(screen.getByRole("menuitem", { name: action }));
}

test("folders are created at the top and inside of others", async () => {
  let isTaken = true;
  const calls = serve({
    folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
    changeFolder: () => {
      if (isTaken) {
        throw { code: "folder_exists" };
      }
      return 12;
    },
  });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Work" });
  await chooseAction("a@example.com", "New folder for a@example.com");
  const dialog = await screen.findByRole("dialog", { name: "New folder" });
  const create = within(dialog).getByRole("button", { name: "Create" });
  expect(create).toHaveProperty("disabled", true);
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Work" } });
  fireEvent.click(create);
  expect((await within(dialog).findByRole("alert")).textContent).toContain("Folder already exists");

  isTaken = false;
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "New" } });
  fireEvent.click(create);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await chooseAction("Work", "New folder inside…");
  const inner = await screen.findByRole("dialog", { name: "New folder in “Work”" });
  fireEvent.change(within(inner).getByRole("textbox"), { target: { value: "Inner" } });
  fireEvent.click(within(inner).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const created = calls.filter(({ command }) => command === "action_create_folder");
  expect(created.map(({ args }) => args)).toEqual([
    { accountId: 1, parentId: null, name: "Work" },
    { accountId: 1, parentId: null, name: "New" },
    { accountId: 1, parentId: 11, name: "Inner" },
  ]);
});

test("a folder is renamed, and only those that can be changed offer it", async () => {
  const calls = serve({
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(11, "Work/A"),
      folder(12, "Trash", { role: "trash" }),
    ],
  });
  render(<App client={client()} />);
  await chooseAction("A", "Rename…");
  const input = await screen.findByRole("textbox", { name: "Name" });
  expect(input).toHaveProperty("value", "A");
  fireEvent.change(input, { target: { value: "B" } });
  fireEvent.submit(input);
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "action_rename_folder",
      args: { folderId: 11, name: "B" },
    }),
  );
  const itemsOf = (name: string) => {
    fireEvent.contextMenu(screen.getByRole("button", { name }));
    return screen.getAllByRole("menuitem").map((item) => item.textContent);
  };
  expect(itemsOf("Trash")).not.toContain("Rename…");
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(itemsOf("Inbox")).toEqual(["Mark all as read…", "New folder inside…"]);
  // The arrow keys and Escape belong to the menu.
  fireEvent.keyDown(screen.getByRole("menuitem", { name: "New folder inside…" }), { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
});

test("deleting a folder says what happens to its messages, and leaves it", async () => {
  const folders = [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")];
  let messages = "trash";
  const calls = serve({
    folders,
    messages: { 10: [message(1, "In inbox")], 11: [message(2, "In work")] },
    changeFolder: (command) => {
      if (command === "query_folder_deletion") {
        return { subfolders: 2, messages };
      }
      folders.pop();
      return null;
    },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Work" }));
  await screen.findByText("In work");
  await chooseAction("Work", "Delete…");
  expect(await screen.findByText("Messages move to Trash")).toBeTruthy();
  expect(screen.getByText("Subfolders also deleted: 2")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(calls.some(({ command }) => command === "action_delete_folder")).toBe(false);

  messages = "gone";
  await chooseAction("Work", "Delete…");
  fireEvent.click(await screen.findByRole("button", { name: "Delete forever" }));
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "action_delete_folder",
      args: { folderId: 11, forGood: true },
    }),
  );
  const event: Event = { kind: "changed", accounts: [], folders: [11], messages: [] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("In inbox")).toBeTruthy();
});

test("says which folder the server did not accept", async () => {
  const failure = (id: number, change: FailureView["change"]): FailureView => ({
    id,
    accountId: 1,
    change,
    messages: 0,
    code: "server_error",
  });
  serve({
    failures: () => [
      failure(1, { kind: "create_folder", name: "A" }),
      failure(2, { kind: "rename_folder", name: "A", new_name: "B" }),
      failure(3, { kind: "delete_folder", name: "A" }),
    ],
  });
  render(<App client={client()} />);
  const list = await screen.findByRole("alert", { name: "Failed changes" });
  const texts = within(list).getAllByRole("listitem").map((item) => item.textContent);
  expect(texts[0]).toContain("a@example.com: failed to create folder “A”: ");
  expect(texts[1]).toContain("failed to rename “A” to “B”: ");
  expect(texts[2]).toContain("failed to delete folder “A”: ");
});

/** Changes the size of the window, as the user does it. */
function widen(width: number) {
  window.innerWidth = width;
  act(() => void window.dispatchEvent(new Event("resize")));
}
/** The narrow windows of these tests must not stay for the others. */
const { innerWidth: usualWidth } = window;
afterEach(() => {
  window.innerWidth = usualWidth;
});
const drawer = () => screen.queryByRole("dialog", { name: "Accounts and folders" });
const foldersButton = () => screen.getByRole("button", { name: /^Accounts and folders/ });
const openDrawer = () => {
  fireEvent.click(foldersButton());
  return drawer() as HTMLElement;
};

test("a window that starts narrow opens the inbox, and its icons say what the pane says", async () => {
  widen(820);
  const calls = serve({
    ...twoAccounts,
    accounts: [account("up_to_date"), account("login_required", "login_refused", 2)],
  });
  render(<App client={client()} />);
  expect(await messageOptions()).toHaveLength(4);
  expect(drawer()).toBeNull();
  expect(screen.queryByRole("separator", { name: "Resize folder pane" })).toBeNull();
  const inboxes = await screen.findByRole("button", { name: "All inboxes, 5 unread" });
  expect(inboxes.getAttribute("aria-current")).toBe("page");
  // Which account it is and why, for the eye and for screen readers.
  for (const text of [foldersButton().getAttribute("aria-label"), foldersButton().title]) {
    expect(text).toMatch(/b@example\.com: Sign-in required · Authentication failed/);
    expect(text).not.toContain("a@example.com");
  }
  fireEvent.click(screen.getByRole("button", { name: "New message" }));
  expect(calls.some(({ command }) => command === "action_compose")).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(await screen.findByRole("dialog", { name: "Settings" })).toBeTruthy();
});

test("with one account the icon is its inbox, and without any there is one to add it", async () => {
  widen(820);
  const mailbox: Mailbox = {
    folders: [folder(10, "INBOX", { role: "inbox", unread: 2 }), folder(11, "Work")],
    messages: { 10: [message(1, "One")], 11: [message(2, "Two")] },
  };
  serve(mailbox);
  render(<App client={client()} />);
  await screen.findByText("One");
  const inbox = screen.getByRole("button", { name: "Inbox, 2 unread" });
  fireEvent.click(within(openDrawer()).getByRole("button", { name: "Work" }));
  await screen.findByText("Two");
  // What is open is behind the other icon now, where F6 also goes.
  expect(inbox.getAttribute("aria-current")).toBeNull();
  expect(foldersButton().getAttribute("aria-current")).toBe("true");
  screen.getByRole("listbox").focus();
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement).toBe(foldersButton());
  fireEvent.click(inbox);
  await screen.findByText("One");

  mailbox.accounts = [];
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [1], folders: [], messages: [] } satisfies Event),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Add account" }));
  expect(await screen.findByRole("dialog", { name: "Add account" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "New message" })).toBeNull();
});

test("another width keeps the folder, the message, its frame and the list as they are", async () => {
  widen(1200);
  serve({
    folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
    messages: { 10: [message(1000, "Inbox")], 11: many(100) },
    opened: () => formatted,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Work" }));
  fireEvent.click(await screen.findByText("Subject 3"));
  const frame = await screen.findByTitle("Message");
  scrollList(340);
  const list = screen.getByRole("listbox");
  const field = screen.getByRole("searchbox");
  for (const width of [999, 760, 1000, 820, 1720]) {
    widen(width);
    expect(screen.getByTitle("Message")).toBe(frame);
    expect(screen.getByRole("listbox")).toBe(list);
    expect(screen.getByRole("searchbox")).toBe(field);
    expect(list.scrollTop).toBe(340);
    expect(chosen()).toEqual(["Subject 3"]);
    const isNarrow = width < 1000;
    expect(screen.queryByRole("button", { name: "Work" }) === null).toBe(isNarrow);
    expect(
      (isNarrow ? foldersButton() : screen.getByRole("button", { name: "Work" })).getAttribute(
        "aria-current",
      ),
    ).toBe(isNarrow ? "true" : "page");
  }
  // Also with the drawer.
  widen(820);
  openDrawer();
  widen(1200);
  expect(screen.getByTitle("Message")).toBe(frame);
  expect(screen.getByRole("listbox")).toBe(list);
});

test("another width keeps the search", async () => {
  widen(1200);
  serve({ messages: { 10: [message(1, "One")] }, search: () => [message(5, "Five")] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const field = searchNow("fi");
  field.focus();
  await screen.findByText("Five");
  widen(820);
  expect(screen.getByRole("searchbox")).toBe(field);
  expect(document.activeElement).toBe(field);
  expect(field).toHaveProperty("value", "fi");
  expect(screen.getByText("Five")).toBeTruthy();
});

test("the drawer closes with a folder, Escape or a click next to it, and the focus returns", async () => {
  widen(820);
  serve(twoAccounts);
  render(<App client={client()} />);
  await messageOptions();
  const list = screen.getByRole("listbox");
  const isReachable = () => list.closest("[inert]") === null;

  openDrawer();
  expect(foldersButton().getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement?.textContent).toMatch(/^All inboxes/);
  expect(drawer()?.contains(document.activeElement)).toBe(true);
  expect(isReachable()).toBe(false);
  fireEvent.click(within(drawer() as HTMLElement).getByRole("button", { name: /^Work(?! actions)/ }));
  await screen.findByText("Five");
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(foldersButton());

  openDrawer();
  expect(document.activeElement?.textContent).toMatch(/^Work/);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(foldersButton());
  expect(isReachable()).toBe(true);

  openDrawer();
  const shade = document.querySelector("[data-shade]") as Element;
  fireEvent.pointerDown(shade);
  fireEvent.click(shade);
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(foldersButton());
});

test("a menu or a dialog over the drawer closes alone", async () => {
  widen(820);
  serve({ folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")] });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Inbox" });
  const inside = within(openDrawer());
  const actions = inside.getByRole("button", { name: "Work actions" });
  const openMenu = () => {
    actions.focus();
    fireEvent.click(actions);
    return screen.getByRole("menu");
  };
  openMenu();
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(drawer()).not.toBeNull();
  expect(document.activeElement).toBe(actions);

  openMenu();
  const shade = document.querySelector("[data-shade]") as Element;
  fireEvent.pointerDown(shade);
  // Otherwise the browser would take the focus away from where the menu has returned it.
  expect(fireEvent.mouseDown(shade)).toBe(false);
  fireEvent.click(shade);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(actions);
  expect(drawer()).not.toBeNull();

  openMenu();
  fireEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
  const dialog = await screen.findByRole<HTMLDialogElement>("dialog", { name: /^Rename/ });
  fireEvent.keyDown(within(dialog).getByRole("textbox"), { key: "Escape" });
  expect(drawer()).not.toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^Rename/ })).toBeNull());
  expect(drawer()).not.toBeNull();
  // Now it is its turn.
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(drawer()).toBeNull();
});

test("keys do nothing to the messages under the drawer, and some lead out of it", async () => {
  widen(820);
  const calls = serve({
    messages: { 10: [message(1, "One"), message(2, "Two")] },
    conversation: (id) => [message(id, "One"), message(3, "Older")],
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  await screen.findByRole("button", { name: "2 messages" });
  openDrawer();
  const before = calls.length;
  for (const key of ["j", "k", "n", "p", "o", "u", "s", "e", "m", "Delete", "r", "a", "f"]) {
    fireEvent.keyDown(document.activeElement as Element, { key });
  }
  expect(calls.length).toBe(before);
  expect(screen.getByRole("option", { selected: true }).textContent).toContain("One");
  expect(document.querySelector("main [aria-expanded=true]")).toBeNull();
  expect(drawer()).not.toBeNull();
  fireEvent.keyDown(document.activeElement as Element, { key: "c" });
  fireEvent.keyDown(document.activeElement as Element, { key: "F9" });
  expect(calls.slice(before).map(({ command }) => command)).toEqual([
    "action_compose",
    "action_sync_now",
  ]);
  expect(drawer()).not.toBeNull();

  const press = (key: string, more = {}) => {
    fireEvent.keyDown(document.activeElement as Element, { key, ...more });
    expect(drawer()).toBeNull();
  };
  press("f", { ctrlKey: true });
  expect(document.activeElement).toBe(screen.getByRole("searchbox"));
  openDrawer();
  press("F6");
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  openDrawer();
  press("F6", { shiftKey: true });
  expect(document.activeElement?.closest("main")).not.toBeNull();
});

test("the focus stays with the folders when the window gets wider or narrower", async () => {
  widen(820);
  serve({ folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")] });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Inbox" });
  openDrawer();
  widen(1200);
  expect(drawer()).toBeNull();
  const inbox = screen.getByRole("button", { name: "Inbox" });
  expect(document.activeElement).toBe(inbox);
  widen(820);
  // It does not slide in by itself.
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Inbox" }));

  // A dialog that was opened from the drawer cannot give it back to where it was.
  const inside = within(openDrawer());
  const actions = inside.getByRole("button", { name: "Work actions" });
  actions.focus();
  fireEvent.click(actions);
  fireEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
  const dialog = await screen.findByRole("dialog", { name: /^Rename/ });
  widen(1200);
  expect(screen.getByRole("dialog", { name: /^Rename/ })).toBe(dialog);
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Inbox" })),
  );
});

test("a notification that is clicked shows its message, not the drawer", async () => {
  widen(820);
  const mailbox: Mailbox = { messages: { 10: [message(1, "One"), message(2, "Two")] } };
  serve(mailbox);
  render(<App client={client()} />);
  await messageOptions();
  openDrawer();
  mailbox.target = { accountId: 1, messageId: 2 };
  await act(() => emit(OPEN_EVENT));
  await waitFor(() => expect(drawer()).toBeNull());
  await waitFor(() =>
    expect(screen.getByRole("option", { selected: true }).textContent).toContain("Two"),
  );
});
