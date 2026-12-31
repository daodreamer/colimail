// A small mail program for tests of the whole window, which other programs can change at any time.
import { emit } from "@tauri-apps/api/event";
import { mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect } from "vitest";

import { App } from "./App";
import type { AccountView } from "./bindings/AccountView";
import type { Event } from "./bindings/Event";
import type { FolderView } from "./bindings/FolderView";
import type { Mailbox } from "./bindings/Mailbox";
import type { MailTarget } from "./bindings/MailTarget";
import type { MessageRow } from "./bindings/MessageRow";
import type { Targets } from "./bindings/Targets";
import { ROW_HEIGHT } from "./panes/ListRow";
import { READ_DELAY_MS } from "./panes/MessageCard";
import { MAIL_EVENT } from "./queries";

export const account = (id: number): AccountView => ({
  id,
  email: `${"ab"[id - 1]}@example.com`,
  displayName: null,
  provider: "other",
  status: { state: "up_to_date", code: null },
});

export const folder = (id: number, name: string, change: Partial<FolderView> = {}): FolderView => ({
  id,
  accountId: 1,
  name,
  path: [name],
  role: null,
  selectable: true,
  canChange: true,
  canContain: true,
  unread: 0,
  messages: 0,
  ...change,
});

export const message = (id: number, change: Partial<MessageRow> = {}): MessageRow => ({
  id,
  accountId: 1,
  threadId: id,
  threadSize: 1,
  receivedAt: 1_700_000_000 - id,
  subject: `Mail ${id}`,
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
});
export const many = (from: number, count: number) =>
  Array.from({ length: count }, (_, index) => message(from + index));

type Call = { command: string; args: Record<string, unknown> };

/** A small mail program. `change` tells the page about changes. */
export function world(lists: Record<number, MessageRow[]>, conversations: Record<number, MessageRow[]> = {}) {
  const calls: Call[] = [];
  const held = new Map<string, Promise<void>>();
  const state = {
    accounts: [account(1)],
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(11, "Work"),
      folder(12, "Other"),
      folder(13, "Archive", { role: "archive" }),
    ],
    lists,
    /** The messages of each conversation, by its ID. */
    conversations,
    /** What a search finds. */
    found: (_query: string): MessageRow[] => [],
    target: null as MailTarget | null,
    undone: [] as number[],
    /** Messages are in a frame, instead of as text. */
    hasHtml: false,
    /** What is not there, but may only not have been fetched again yet. */
    unsure: new Set<number>(),
    /** What emptying a folder leaves there. */
    stays: { kept: 0, hasOlder: false },
    /** Runs right before a command is answered. */
    before: (_call: Call) => {},
  };
  /** What the user was asked last. */
  let asked = { id: 0, messages: [] as number[] };
  /** What was removed is in another folder, where a search finds it. */
  const elsewhere: MessageRow[] = [];
  const known = () =>
    [...Object.values(state.lists), ...Object.values(state.conversations), elsewhere].flat();
  const inMailbox = (mailbox: Mailbox) =>
    mailbox.kind === "folder"
      ? (state.lists[mailbox.id] ?? [])
      : state.folders.filter(({ role }) => role === "inbox").flatMap(({ id }) => state.lists[id] ?? []);
  /** Rust has saved that when a command ends. The page is only told by `change`. */
  const takeAway = ({ kind, ids, mailbox }: Targets) => {
    for (const id of mailbox?.kind === "folder" ? [mailbox.id] : Object.keys(state.lists).map(Number)) {
      const all = state.lists[id] ?? [];
      const isMeant = (row: MessageRow) => ids.includes(kind === "conversations" ? row.threadId : row.id);
      elsewhere.push(...all.filter(isMeant));
      state.lists[id] = all.filter((row) => !isMeant(row));
    }
  };
  const answer = ({ command, args }: Call): unknown => {
    const mailbox = args.mailbox as Mailbox;
    const { offset, limit, messageId, query } = args as Record<string, number>;
    switch (command) {
      case "query_app_version":
        return "1.2.3";
      case "query_accounts":
        return state.accounts;
      case "query_folders":
        return state.folders.filter(({ accountId }) => accountId === args.accountId);
      case "query_messages": {
        const all = inMailbox(mailbox);
        const from = offset as number;
        return { offset, rows: all.slice(from, from + (limit as number)), total: all.length };
      }
      case "query_message_ids":
        return inMailbox(mailbox)
          .slice(offset as number, (offset as number) + (limit as number))
          .map((row) => (args.conversations ? row.threadId : row.id));
      case "query_missing": {
        const isHere = mailbox
          ? inMailbox(mailbox).map((row) => (args.conversations ? row.threadId : row.id))
          : known().map(({ id }) => id);
        return (args.ids as number[]).filter((id) => !isHere.includes(id) && !state.unsure.has(id));
      }
      case "query_read_all": {
        const unread = inMailbox(mailbox).filter(({ seen }) => !seen);
        asked = { id: asked.id + 1, messages: unread.map(({ id }) => id) };
        return { id: asked.id, messages: unread.length };
      }
      case "action_read_all":
        if (args.id !== asked.id) {
          throw { code: "cancelled" };
        }
        for (const rows of [state.lists, state.conversations]) {
          for (const [id, list] of Object.entries(rows)) {
            rows[Number(id)] = list.map((row) =>
              asked.messages.includes(row.id) ? { ...row, seen: true } : row,
            );
          }
        }
        return null;
      case "query_empty": {
        const ids = (state.lists[args.folder as number] ?? []).map(({ id }) => id);
        asked = { id: asked.id + 1, messages: ids };
        return { id: asked.id, messages: ids.length, ...state.stays };
      }
      case "action_empty":
        if (args.id !== asked.id) {
          throw { code: "cancelled" };
        }
        for (const [id, list] of Object.entries(state.lists)) {
          state.lists[Number(id)] = list.filter((row) => !asked.messages.includes(row.id));
        }
        return null;
      case "query_position": {
        const thread = known().find(({ id }) => id === messageId)?.threadId;
        const index = inMailbox(mailbox).findIndex((row) =>
          args.conversations ? row.threadId === thread : row.id === messageId,
        );
        return index === -1 ? null : index;
      }
      case "query_conversation": {
        const row = known().find(({ id }) => id === messageId);
        return row ? (state.conversations[row.threadId] ?? [row]) : [];
      }
      case "query_message":
        return {
          kind: "ready",
          text: `Text of ${messageId}`,
          hasHtml: state.hasHtml,
          remotePictures: { kind: "none" },
          attachments: [],
          recipients: { to: [], cc: [], bcc: [] },
        };
      case "query_search":
        return { ids: state.found(String(query)).map(({ id }) => id), hasMore: false };
      case "query_rows":
        return (args.ids as number[]).flatMap((id) => known().find((row) => row.id === id) ?? []);
      case "action_take_target": {
        const { target } = state;
        state.target = null;
        return target;
      }
      case "action_undo":
        return { kind: "archive", messages: state.undone, isComplete: true, left: 0 };
      case "action_archive":
      case "action_junk":
      case "action_move":
        takeAway(args.targets as Targets);
        return null;
      case "action_delete":
        takeAway(args.targets as Targets);
        return { kind: "done" };
      case "query_protection":
        return { locked: false, hasPassword: false, waitSeconds: 0 };
      case "query_preferences":
        return { notify: true, showPictures: true, checkUpdates: true };
      case "query_update":
        return { kind: "unknown" };
      case "query_quitting":
        return false;
      case "query_outbox":
      case "query_stray_drafts":
      case "query_failures":
      case "query_saves":
      case "query_signatures":
      case "query_fonts":
      case "query_trusted_senders":
        return [];
      default:
        return null;
    }
  };
  mockConvertFileSrc("windows");
  mockIPC(
    async (command, args) => {
      const call = { command, args: (args ?? {}) as Record<string, unknown> };
      calls.push(call);
      await held.get(command);
      state.before(call);
      return answer(call);
    },
    { shouldMockEvents: true },
  );
  const of = (command: string) => calls.filter((call) => call.command === command);
  return {
    state,
    calls,
    of,
    /** The pages of a folder that were read, by their first row. */
    pages: (id: number) =>
      of("query_messages")
        .filter(({ args }) => (args.mailbox as { id?: number }).id === id && args.limit !== 1)
        .map(({ args }) => args.offset),
    /** This command does not answer until the returned function is called. */
    hold: (command: string) => {
      let release = () => {};
      held.set(command, new Promise((resolve) => (release = resolve)));
      return () =>
        act(async () => {
          held.delete(command);
          release();
        });
    },
    change: (folders: number[], messages: number[] = []) => {
      const event: Event = { kind: "changed", accounts: [], folders, messages };
      return act(() => emit(MAIL_EVENT, event));
    },
    marks: () => of("action_mark").map(({ args }) => args),
  };
}
export type World = ReturnType<typeof world>;

export const show = () =>
  render(<App client={new QueryClient({ defaultOptions: { queries: { retry: false } } })} />);
export const list = () => screen.getByRole("listbox", { name: "Messages" });
export const options = () => within(list()).queryAllByRole("option");
export const chosen = () =>
  options()
    .filter((row) => row.getAttribute("aria-selected") === "true")
    .map((row) => Number(row.dataset.message));
export const open = (name: string) =>
  fireEvent.click(
    within(screen.getByRole("complementary", { name: "Accounts and folders" })).getByText(name, { exact: true }),
  );
/** Another list is another element, so it is looked for every time. */
export const comes = (id: number) => waitFor(() => within(list()).getByText(`Mail ${id}`));
export const text = (id: number) => screen.findByText(`Text of ${id}`);
export const read = async (id: number) => {
  fireEvent.click(await comes(id));
  await text(id);
};
export function scroll(top: number): void {
  list().scrollTop = top;
  fireEvent.scroll(list());
}
/** How far below the upper edge of the list a row is drawn. */
export const placeOf = (id: number) => {
  const row = options().find(({ dataset }) => dataset.message === String(id));
  const top = /translateY\((-?[\d.]+)px\)/.exec(row?.style.transform ?? "")?.[1];
  return top === undefined ? undefined : Math.round(Number(top) - list().scrollTop);
};
export const isEmpty = () => screen.queryByText("No message selected") !== null;
export const press = (key: string) => fireEvent.keyDown(window, { key });
export const searchFor = (value: string) =>
  fireEvent.change(screen.getByRole("searchbox"), { target: { value } });
/** Everything that could still happen by itself with the message that is shown. */
export const readForLong = () =>
  act(() => new Promise((resolve) => setTimeout(resolve, READ_DELAY_MS + 50)));
/** Until every command so far was answered, and what follows from that is shown. */
export async function settle({ calls }: World): Promise<void> {
  for (let seen = -1; seen !== calls.length; ) {
    seen = calls.length;
    await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
  }
}

/**
 * Every row that is in the page at any time from here on, even if invisible, and every place at
 * which the list has room for rows.
 */
export function watchRows() {
  const seen = new Set<number>();
  const tops = new Set<number>();
  const look = () => {
    const height = (list().firstElementChild as HTMLElement).style.height;
    if (height !== "" && height !== "0px") {
      tops.add(list().scrollTop);
    }
    for (const { dataset } of options()) {
      seen.add(Number(dataset.message));
    }
  };
  const observer = new MutationObserver(look);
  observer.observe(document.body, { childList: true, subtree: true, attributes: true });
  return () => {
    look();
    observer.disconnect();
    return { rows: [...seen], tops: [...tops] };
  };
}

/**
 * Folder 11 is scrolled to its row 249, of which 20 pixels are hidden, and message 1252 is
 * read.
 */
export async function leftInTheMiddle(count = 1000) {
  const mail = world({ 10: many(1, 3), 11: many(1000, count) });
  show();
  await comes(1);
  open("Work");
  await comes(1000);
  scroll(249 * ROW_HEIGHT + 20);
  await read(1252);
  expect(placeOf(1249)).toBe(-20);
  open("Inbox");
  await comes(1);
  expect(isEmpty()).toBe(true);
  mail.calls.length = 0;
  return mail;
}
