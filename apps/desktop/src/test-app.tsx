// What the tests of the whole window have in common. Importing it also prepares and cleans up
// every test of the file.
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, configure, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, vi } from "vitest";

import type { AccountView } from "./bindings/AccountView";
import type { Event } from "./bindings/Event";
import type { FailureView } from "./bindings/FailureView";
import type { FolderDestinations } from "./bindings/FolderDestinations";
import type { FolderView } from "./bindings/FolderView";
import type { Mailbox as MailboxName } from "./bindings/Mailbox";
import type { MailTarget } from "./bindings/MailTarget";
import type { MessageRow } from "./bindings/MessageRow";
import type { Opened } from "./bindings/Opened";
import type { OutboxEntry } from "./bindings/OutboxEntry";
import type { Preferences } from "./bindings/Preferences";
import type { PromotionReasonView } from "./bindings/PromotionReasonView";
import type { SaveView } from "./bindings/SaveView";
import type { SignatureView } from "./bindings/SignatureView";
import type { StrayDraft } from "./bindings/StrayDraft";
import type { Targets } from "./bindings/Targets";
import type { TemplateView } from "./bindings/TemplateView";
import type { Undoable } from "./bindings/Undoable";
import type { UndoneView } from "./bindings/UndoneView";
import type { UpdateState } from "./bindings/UpdateState";
import { AIM_MS } from "./panes/MessageList";
import { MAIL_EVENT } from "./queries";
import { reloadSettings } from "./settings";

// A busy computer takes several times as long.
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
  // They belong to the page, not to React, and would still be there in the next test.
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
export const events = { shouldMockEvents: true };

// Retrying would make failures take seconds.
export const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });

export function account(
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

export function folder(id: number, name: string, change: Partial<FolderView> = {}): FolderView {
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

export function message(id: number, subject: string, change: Partial<MessageRow> = {}): MessageRow {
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
    isPromotion: false,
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

export type Mailbox = {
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
  /** Answers the commands for messages that are sent later, or fails with what it throws. */
  schedule?: (command: string, args: { id: number; sendAt: number }) => void;
  update?: () => UpdateState;
  /** Answers the commands that change folders, or fails with what it throws. */
  changeFolder?: (command: string, args: Record<string, unknown>) => unknown;
  /** Folders are only allowed in the inbox, as some servers want it. */
  isInside?: boolean;
  /** What the user has just clicked in a notification. */
  target?: MailTarget;
  signatures?: SignatureView[];
  signatureRequest?: number;
  templates?: TemplateView[];
  /** A window for writing wants to show them. */
  templatesRequest?: boolean;
  /** Fails with what it throws when templates are changed. */
  changeTemplate?: (command: string) => void;
  /** What the system answers when starting with the computer is turned on or off. */
  setAutostart?: () => void;
  /** How many messages are gone for good if they are deleted now. */
  final?: (targets: Targets) => number;
  undoable?: () => Undoable | null;
  undo?: () => UndoneView | null;
  /** Called when messages are archived. The command takes as long as what it returns. */
  archive?: (targets: Targets) => Promise<unknown> | void;
  /** Answers the command to unsubscribe, or fails with what it throws. */
  unsubscribe?: (messageId: number) => void;
  /** What is removed stays in the lists, as in "All mail" at Gmail. */
  stays?: boolean;
  /** The messages of the inboxes that are promotions at first, and why they are. */
  promotions?: Record<number, PromotionReasonView>;
  /** Fails with what it throws, or says whose messages follow. By default nobody's. */
  sort?: (targets: Targets, isPromotion: boolean) => string[];
  /** Once something was removed, no list can be read, as if the computer were very busy. */
  isStuck?: boolean;
};

/** The messages of a mailbox. The inbox of an account has ten times its ID. */
export function inMailbox({ accounts = [account("up_to_date")], messages = {} }: Mailbox, asked: MailboxName): MessageRow[] {
  if (asked.kind === "folder") {
    return messages[asked.id] ?? [];
  }
  return accounts
    .flatMap(({ id }) => messages[id * 10] ?? [])
    .sort((a, b) => b.receivedAt - a.receivedAt);
}

export const PREFERENCES: Preferences = {
  notify: true,
  notifyDetails: true,
  notifySound: "wings",
  checkUpdates: true,
  showPictures: true,
  sortPromotions: true,
  composeFont: "Arial",
  composeFontKind: "sans-serif",
  composeSize: 14,
};

const isWithin = (path: readonly string[], above: readonly string[]) =>
  above.every((level, index) => path[index] === level);

/** Where a folder can be moved, by the rules of Rust. */
function destinationsOf({ folders = [], isInside }: Mailbox, id: number): FolderDestinations {
  const moved = folders.find((one) => one.id === id);
  if (!moved) {
    throw { code: "folder_not_found" };
  }
  if (!moved.canChange) {
    throw { code: "folder_protected" };
  }
  const own = folders.filter(({ accountId }) => accountId === moved.accountId);
  const inbox = own.find(({ role }) => role === "inbox");
  const name = moved.path.at(-1) as string;
  const isFree = (above: readonly string[]) =>
    !own.some(({ path }) => path.join("/") === [...above, name].join("/"));
  return {
    top: isFree(isInside && inbox ? inbox.path : []),
    topFolder: isInside && inbox ? inbox.id : null,
    folders: own
      .filter(({ canContain, path }) => canContain && !isWithin(path, moved.path) && isFree(path))
      .map((one) => one.id),
  };
}

/** Moves it with everything in it. */
function moveFolder(mailbox: Mailbox, id: number, parentId: number | null): void {
  const { top, topFolder, folders } = destinationsOf(mailbox, id);
  const all = mailbox.folders ?? [];
  const parent = all.find((one) => one.id === (parentId ?? topFolder));
  if (parentId !== null && !parent) {
    throw { code: "folder_not_found" };
  }
  if (parentId === null ? !top : !folders.includes(parentId)) {
    throw { code: "folder_exists" };
  }
  const moved = all.find((one) => one.id === id) as FolderView;
  const above = parent?.path ?? [];
  mailbox.folders = all.map((one) => {
    if (one.accountId !== moved.accountId || !isWithin(one.path, moved.path)) {
      return one;
    }
    const path = [...above, ...one.path.slice(moved.path.length - 1)];
    return { ...one, path, name: path.join("/") };
  });
}

/** Events that are still to come. */
let telling: ReturnType<typeof setTimeout>[] = [];

/** Answers the commands from a small mailbox, and records them. */
export function serve(mailbox: Mailbox = {}) {
  const calls: { command: string; args: unknown }[] = [];
  let preferences: Preferences = { ...PREFERENCES };
  let autostart = false;
  let { signatures = [] } = mailbox;
  let { templates = [] } = mailbox;
  let lastTemplate = Math.max(0, ...templates.map(({ id }) => id));
  let trusted: string[] = [];
  /** Messages that have left these folders. Rust has saved that when a command ends. */
  const gone = new Set<string>();
  const promotions = new Map(
    Object.entries(mailbox.promotions ?? {}).map(([id, reason]) => [Number(id), reason]),
  );
  /** What to restore for each command that has sorted something. */
  const sorted: (() => void)[] = [];
  const isInbox = (asked: MailboxName) =>
    asked.kind === "inboxes" || (asked.kind === "folder" && asked.id % 10 === 0);
  const inList = (asked: MailboxName) =>
    inMailbox(mailbox, asked).filter((row) => {
      const folder = asked.kind === "folder" ? asked.id : row.accountId * 10;
      const isApart = preferences.sortPromotions && promotions.has(row.id);
      return (
        !gone.has(`${folder}/${row.id}`) &&
        (asked.kind === "promotions" ? promotions.has(row.id) : !(isInbox(asked) && isApart))
      );
    });
  /** Rust tells the page a little later what has changed. */
  const tell = (folders: number[]) => {
    const event: Event = { kind: "changed", accounts: [], folders, messages: [] };
    telling.push(setTimeout(() => void emit(MAIL_EVENT, event), 100));
  };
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
    tell(folders);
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
      case "query_user_session":
        return { state: "signed_out" };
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
      case "query_templates":
        return templates;
      case "action_add_template": {
        mailbox.changeTemplate?.(command);
        const { name, html } = args as { name: string; html: string };
        lastTemplate += 1;
        templates = [...templates, { id: lastTemplate, name, html }];
        return lastTemplate;
      }
      case "action_change_template": {
        mailbox.changeTemplate?.(command);
        const { template } = args as { template: TemplateView };
        templates = templates.map((one) => (one.id === template.id ? template : one));
        return null;
      }
      case "action_delete_template":
        mailbox.changeTemplate?.(command);
        templates = templates.filter(({ id }) => id !== input.id);
        return null;
      case "action_take_templates_request": {
        const { templatesRequest = false } = mailbox;
        mailbox.templatesRequest = undefined;
        return templatesRequest;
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
      case "query_promotions": {
        const all = preferences.sortPromotions ? inList({ kind: "promotions" }) : [];
        return { messages: all.length, unread: all.filter((row) => !row.seen).length };
      }
      case "query_promotion_reason":
        return promotions.get(input.id as number) ?? null;
      case "action_sort": {
        const { targets, isPromotion } = args as { targets: Targets; isPromotion: boolean };
        const senders = mailbox.sort?.(targets, isPromotion) ?? [];
        const all = inMailbox(mailbox, { kind: "inboxes" });
        const isMeant = (row: MessageRow) =>
          targets.ids.includes(targets.kind === "conversations" ? row.threadId : row.id);
        const threads = new Set(all.filter(isMeant).map(({ threadId }) => threadId));
        const moved = all.filter(({ threadId }) => threads.has(threadId));
        const before = new Map(promotions);
        sorted.push(() => {
          promotions.clear();
          before.forEach((reason, id) => promotions.set(id, reason));
        });
        for (const { id, from } of moved) {
          if (isPromotion) {
            promotions.set(id, { reason: "chosen", sender: from[0]?.email ?? null });
          } else {
            promotions.delete(id);
          }
        }
        tell(Object.keys(mailbox.messages ?? {}).map(Number));
        return { messages: moved.length, senders };
      }
      case "action_change_preferences":
        ({ preferences } = args as { preferences: Preferences });
        tell(Object.keys(mailbox.messages ?? {}).map(Number));
        return null;
      case "query_fonts":
        return [
          { family: "Arial", chineseName: null, kind: "sans-serif", isChinese: false, stack: "Arial" },
          { family: "SimSun", chineseName: "宋体", kind: "serif", isChinese: true, stack: "SimSun" },
        ];
      case "query_trusted_senders":
        return trusted;
      case "action_shown":
        return null;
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
      case "query_clock":
        return true;
      case "action_schedule":
      case "action_send_now":
      case "action_edit_unsent":
        mailbox.schedule?.(command, args as { id: number; sendAt: number });
        return null;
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
      case "query_folder_destinations":
        return destinationsOf(mailbox, input.folderId as number);
      case "action_move_folder": {
        const { folderId, parentId } = args as { folderId: number; parentId: number | null };
        moveFolder(mailbox, folderId, parentId);
        tell([folderId]);
        return null;
      }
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
        sorted.pop()?.();
        tell(Object.keys(mailbox.messages ?? {}).map(Number));
        return mailbox.undo?.() ?? null;
      case "action_mark":
      case "action_retry_failure":
      case "action_dismiss_failure":
      case "action_sync_now":
      case "action_open_link":
      case "action_compose":
      case "action_compose_link":
      case "action_answer":
        return null;
      case "action_unsubscribe":
        mailbox.unsubscribe?.(input.messageId as number);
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
      const { ids, query } = args as { ids: number[]; query: string };
      const all = new Map((mailbox.search?.(query, null) ?? []).map((row) => [row.id, row]));
      return ids.flatMap((id) => all.get(id) ?? []);
    }
    throw new Error(`unexpected command ${command}`);
  }, events);
  return calls;
}

/** The messages shown, once there are some. */
export async function messageOptions(): Promise<HTMLElement[]> {
  return within(await screen.findByRole("listbox")).findAllByRole("option");
}

export function many(count: number, change: (index: number) => Partial<MessageRow> = () => ({})) {
  return Array.from({ length: count }, (_, index) =>
    message(index + 1, `Subject ${index + 1}`, change(index)),
  );
}

/** Scrolls the list. happy-dom has no layout, so the position is set by hand. */
export function scrollList(top: number) {
  const list = screen.getByRole("listbox");
  Object.defineProperty(list, "scrollTop", { value: top, configurable: true, writable: true });
  fireEvent.scroll(list);
}

export function chosen(): string[] {
  return within(screen.getByRole("listbox"))
    .getAllByRole("option")
    .filter((option) => option.getAttribute("aria-selected") === "true")
    .map((option) => option.textContent?.match(/Subject \d+/)?.[0] ?? "");
}

export const formatted: Opened = {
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

/** Opens the menu of the message that is read. */
export function openCardMenu(): HTMLElement {
  fireEvent.click(screen.getByRole("button", { name: "More actions" }));
  return screen.getByRole("menu");
}
export function chooseInCard(name: string): void {
  fireEvent.click(within(openCardMenu()).getByRole("menuitem", { name }));
}

export const twoAccounts: Mailbox = {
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

export function searchFor(text: string): HTMLElement {
  const box = screen.getByRole("searchbox", { name: "Search mail" });
  fireEvent.change(box, { target: { value: text } });
  return box;
}
/** Without the time that a search waits for more letters. */
export function searchNow(text: string): HTMLElement {
  const box = searchFor(text);
  fireEvent.keyDown(box, { key: "Enter" });
  return box;
}

export type Call = { command: string; args: unknown };
export const marks = (calls: Call[]) =>
  calls.filter(({ command }) => command === "action_mark").map(({ args }) => args);
export const markOf = (ids: number[], mark: string, value: boolean) => ({
  targets: { kind: "messages", ids, mailbox: null },
  mark,
  value,
});
/** From here on, timers only run with `pass`, and a little with every look of `untilThen`. */
export const stopClock = () => vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
export const pass = (ms: number) => act(() => vi.advanceTimersByTime(ms));
/** `waitFor` for a stopped clock. */
export const untilThen = (check: () => void) => vi.waitFor(check, { timeout: 10_000, interval: 10 });

export const changed: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
export const noticeArea = () => screen.getByRole("group", { name: "Notices" });

export const removals = (calls: Call[]) =>
  calls.filter(({ command }) => /^action_(move|archive|junk|delete)$/.test(command));
export const inbox10: MailboxName = { kind: "folder", id: 10 };
export const mail = [message(1, "One", { threadId: 7 }), message(2, "Two"), message(3, "Three")];

/** The row that has this subject. */
const clock = performance.now.bind(performance);
/**
 * Waits until these rows have left the list. Those below them have moved then, and for a moment the
 * mouse cannot delete them. That moment is over when this returns.
 */
export async function areGone(...subjects: string[]): Promise<void> {
  const list = within(screen.getByRole("listbox", { name: "Messages" }));
  await waitFor(() => {
    for (const subject of subjects) {
      expect(list.queryByText(subject)).toBeNull();
    }
  });
  const ahead = performance.now() - clock() + AIM_MS;
  vi.spyOn(performance, "now").mockImplementation(() => clock() + ahead);
}

export const rowWith = async (subject: string) =>
  (await within(await screen.findByRole("listbox", { name: "Messages" })).findByText(subject)).closest(
    "[role=option]",
  ) as HTMLElement;

export const whole: Targets = { kind: "conversations", ids: [7], mailbox: inbox10 };
export const alone = (id: number, mailbox: MailboxName | null = inbox10): Targets => ({
  kind: "messages",
  ids: [id],
  mailbox,
});
export const thread = [1, 2, 3].map((id) => message(id, `Part ${id}`, { threadId: 7, threadSize: 3 }));
export const PREFIX = "Whole conversation: ";
