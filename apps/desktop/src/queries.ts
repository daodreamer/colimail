// What the interface reads, and when it reads it again. Rust only says what changed (DESIGN.md
// section 8), and the queries that show it are refreshed.
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { QueryClient } from "@tanstack/react-query";

import type { ApiError } from "./bindings/ApiError";
import type { Event } from "./bindings/Event";

/** The name of the event in `src-tauri/src/main.rs`. */
export const MAIL_EVENT = "mail";

export const keys = {
  accounts: ["accounts"] as const,
  folders: (accountId: number) => ["folders", accountId] as const,
  /** All pages of a folder, for invalidation. */
  messages: (folderId: number) => ["messages", folderId] as const,
  messagePage: (folderId: number, page: number) => ["messages", folderId, page] as const,
  search: (query: string, accountId: number | null) => ["search", query, accountId] as const,
  message: (messageId: number) => ["message", messageId] as const,
  downloadError: (messageId: number) => ["download-error", messageId] as const,
};

/** Refreshes what an event concerns. */
export function applyEvent(client: QueryClient, event: Event): void {
  if (event.kind === "download_failed") {
    client.setQueryData<ApiError>(keys.downloadError(event.messageId), event.error);
    return;
  }
  if (event.accounts.length > 0) {
    void client.invalidateQueries({ queryKey: keys.accounts });
  }
  if (event.folders.length > 0) {
    // Folder lists show how many messages are unread.
    void client.invalidateQueries({ queryKey: ["folders"] });
    for (const folderId of event.folders) {
      void client.invalidateQueries({ queryKey: keys.messages(folderId) });
    }
  }
  if (event.messages === null) {
    // `null` rather than removing the query, so that a reader showing the error sees it go.
    client.setQueriesData<ApiError | null>({ queryKey: ["download-error"] }, null);
    void client.invalidateQueries({ queryKey: ["message"] });
    void client.invalidateQueries({ queryKey: ["search"] });
    return;
  }
  for (const messageId of event.messages) {
    if (client.getQueryData(keys.downloadError(messageId))) {
      client.setQueryData<ApiError | null>(keys.downloadError(messageId), null);
    }
    void client.invalidateQueries({ queryKey: keys.message(messageId) });
  }
  if (event.messages.length > 0) {
    void client.invalidateQueries({ queryKey: ["search"] });
  }
}

/** Keeps the queries of `client` current until the returned function is called. */
export function followEvents(client: QueryClient): Promise<UnlistenFn> {
  return listen<Event>(MAIL_EVENT, ({ payload }) => applyEvent(client, payload));
}
