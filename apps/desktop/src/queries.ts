// What the interface reads, and when it reads it again. Rust only says what changed, and the
// queries that show it are refreshed.
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { QueryClient } from "@tanstack/react-query";

import type { ApiError } from "./bindings/ApiError";
import type { Event } from "./bindings/Event";
import type { FolderView } from "./bindings/FolderView";
import type { Mailbox } from "./bindings/Mailbox";

/** The name of the event in `src-tauri/src/main.rs`. */
export const MAIL_EVENT = "mail";

/** Searching again takes longer than reading a list, so it happens at most this often. */
export const SEARCH_AGAIN_MS = 1000;

const mailboxKey = (mailbox: Mailbox) => (mailbox.kind === "folder" ? mailbox.id : mailbox.kind);

export const keys = {
  accounts: ["accounts"] as const,
  failures: ["failures"] as const,
  /** Attachments that are being saved together, or were not saved. */
  saves: ["saves"] as const,
  accountSettings: (accountId: number) => ["account-settings", accountId] as const,
  folders: (accountId: number) => ["folders", accountId] as const,
  /** Where a folder can be moved. */
  folderDestinations: (folderId: number) => ["folder-destinations", folderId] as const,
  /** How many promotions there are. */
  promotions: ["promotions"] as const,
  promotionReason: (messageId: number) => ["promotion-reason", messageId] as const,
  folderChoices: (accountId: number) => ["folder-choices", accountId] as const,
  /** All pages of a mailbox, for invalidation. */
  messages: (mailbox: Mailbox) => ["messages", mailboxKey(mailbox)] as const,
  messagePage: (mailbox: Mailbox, conversations: boolean, page: number) =>
    ["messages", mailboxKey(mailbox), conversations ? "conversations" : "messages", page] as const,
  /** For `useVersion`. */
  messagesVersion: (mailbox: Mailbox, conversations: boolean) =>
    ["messages", mailboxKey(mailbox), conversations ? "conversations" : "messages", "version"] as const,
  /** The conversation of a message. */
  conversation: (messageId: number) => ["conversation", messageId] as const,
  search: (query: string, accountId: number | null) => ["search", query, accountId] as const,
  /** Pages of the rows of what a search found. */
  searchRows: (search: string, page?: number) =>
    page === undefined
      ? (["search-rows", search] as const)
      : (["search-rows", search, page] as const),
  searchVersion: (search: string) => ["search-rows", search, "version"] as const,
  message: (messageId: number) => ["message", messageId] as const,
  /** Whether the server has what a window for writing shows. */
  draftState: ["draft-state"] as const,
  strayDrafts: ["stray-drafts"] as const,
  outbox: ["outbox"] as const,
  /** How this computer shows the time. */
  clock: ["clock"] as const,
  quitting: ["quitting"] as const,
  /** The files of version 1. */
  oldDrafts: ["old-drafts"] as const,
  /** New versions of the application. */
  update: ["update"] as const,
  preferences: ["preferences"] as const,
  /** Those of this computer. */
  fonts: ["fonts"] as const,
  trustedSenders: ["trusted-senders"] as const,
  signatures: ["signatures"] as const,
  templates: ["templates"] as const,
  /** Whether there is a master password, and whether it is needed. */
  protection: ["protection"] as const,
  autostart: ["autostart"] as const,
  /** Who is signed in to Colimail itself. */
  userSession: ["user-session"] as const,
  downloadError: (messageId: number) => ["download-error", messageId] as const,
  /** Why its pictures on other servers could not be loaded. */
  pictureError: (messageId: number) => ["picture-error", messageId] as const,
};

/** Refreshes what an event concerns. */
export function applyEvent(client: QueryClient, event: Event): void {
  if (event.kind === "download_failed") {
    client.setQueryData<ApiError>(keys.downloadError(event.messageId), event.error);
    return;
  }
  if (event.kind === "pictures_failed") {
    client.setQueryData<ApiError>(keys.pictureError(event.messageId), event.error);
    return;
  }
  if (event.kind === "unsubscribe_ended") {
    // It concerns all messages of the same list.
    void client.invalidateQueries({ queryKey: ["message"] });
    return;
  }
  void client.invalidateQueries({ queryKey: keys.draftState });
  void client.invalidateQueries({ queryKey: keys.strayDrafts });
  if (event.accounts.length > 0) {
    void client.invalidateQueries({ queryKey: keys.accounts });
    void client.invalidateQueries({ queryKey: keys.failures });
    void client.invalidateQueries({ queryKey: keys.outbox });
  }
  void client.invalidateQueries({ queryKey: ["promotion-reason"] });
  if (event.folders.length > 0) {
    // Conversations also show how many messages they have in other folders.
    void client.invalidateQueries({
      queryKey: ["messages"],
      predicate: ({ queryKey }) => queryKey[2] === "conversations",
    });
    if (concernsInbox(client, event.folders)) {
      void client.invalidateQueries({ queryKey: keys.messages({ kind: "inboxes" }) });
      void client.invalidateQueries({ queryKey: keys.messages({ kind: "promotions" }) });
      void client.invalidateQueries({ queryKey: keys.promotions });
    }
    // A complete folder says which of the messages that were found are gone.
    void client.invalidateQueries({
      queryKey: ["search-rows"],
      predicate: ({ queryKey }) => queryKey[2] === "version",
    });
    // Folder lists show how many messages are unread.
    void client.invalidateQueries({ queryKey: ["folders"] });
    void client.invalidateQueries({ queryKey: ["folder-choices"] });
    void client.invalidateQueries({ queryKey: ["folder-destinations"] });
    for (const folderId of event.folders) {
      void client.invalidateQueries({ queryKey: keys.messages({ kind: "folder", id: folderId }) });
    }
  }
  if (event.messages === null) {
    // `null` rather than removing the query, so that a reader showing the error sees it go.
    client.setQueriesData<ApiError | null>({ queryKey: ["download-error"] }, null);
    void client.invalidateQueries({ queryKey: ["message"] });
    void client.invalidateQueries({ queryKey: ["conversation"] });
    refreshSearch(client);
    return;
  }
  for (const messageId of event.messages) {
    if (client.getQueryData(keys.downloadError(messageId))) {
      client.setQueryData<ApiError | null>(keys.downloadError(messageId), null);
    }
    void client.invalidateQueries({ queryKey: keys.message(messageId) });
  }
  if (event.messages.length > 0) {
    // Any of them may have joined it.
    void client.invalidateQueries({ queryKey: ["conversation"] });
    refreshSearch(client);
  }
}

/**
 * After a change of whose pictures are shown. Hidden content is forgotten, because showing the
 * old version for a moment would load the pictures.
 */
export async function refreshPictures(client: QueryClient): Promise<void> {
  client.removeQueries({ queryKey: ["message"], type: "inactive" });
  await Promise.all([
    client.invalidateQueries({ queryKey: keys.trustedSenders }),
    client.invalidateQueries({ queryKey: ["message"] }),
  ]);
}

/** Whether an inbox changed. Folders that are not known yet may be one. */
function concernsInbox(client: QueryClient, changed: readonly number[]): boolean {
  const lists = client.getQueriesData<FolderView[]>({ queryKey: ["folders"] });
  const known = new Map(lists.flatMap(([, list]) => list ?? []).map((item) => [item.id, item.role]));
  return changed.some((id) => !known.has(id) || known.get(id) === "inbox");
}

const planned = new WeakSet<QueryClient>();

/** Reads the shown results again, and soon searches again. */
function refreshSearch(client: QueryClient): void {
  void client.invalidateQueries({ queryKey: ["search-rows"] });
  if (planned.has(client)) {
    return;
  }
  planned.add(client);
  setTimeout(() => {
    planned.delete(client);
    void client.invalidateQueries({ queryKey: ["search"] });
  }, SEARCH_AGAIN_MS);
}

/** Keeps the queries of `client` current until the returned function is called. */
export function followEvents(client: QueryClient): Promise<UnlistenFn> {
  return listen<Event>(MAIL_EVENT, ({ payload }) => applyEvent(client, payload));
}
