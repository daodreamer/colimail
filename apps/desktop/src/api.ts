// Typed calls of the commands in `src-tauri/src/main.rs`. The types are generated from Rust.
import { invoke } from "@tauri-apps/api/core";

import type { AccountView } from "./bindings/AccountView";
import type { ApiError } from "./bindings/ApiError";
import type { Cursor } from "./bindings/Cursor";
import type { FolderView } from "./bindings/FolderView";
import type { MessagePage } from "./bindings/MessagePage";
import type { MessageSlice } from "./bindings/MessageSlice";
import type { Opened } from "./bindings/Opened";

/** Returns the version of the running application, as reported by Rust. */
export function queryAppVersion(): Promise<string> {
  return invoke("query_app_version");
}

export function queryAccounts(): Promise<AccountView[]> {
  return invoke("query_accounts");
}

export function queryFolders(accountId: number): Promise<FolderView[]> {
  return invoke("query_folders", { accountId });
}

/** The messages of a folder at positions `offset` on, the newest at 0, and how many it has. */
export function queryMessages(
  folderId: number,
  offset: number,
  limit: number,
): Promise<MessageSlice> {
  return invoke("query_messages", { folderId, offset, limit });
}

/** The IDs of the messages at these positions of a folder, for choosing many at once. */
export function queryMessageIds(folderId: number, offset: number, limit: number): Promise<number[]> {
  return invoke("query_message_ids", { folderId, offset, limit });
}

export function querySearch(
  query: string,
  accountId: number | null,
  after: Cursor | null,
): Promise<MessagePage> {
  return invoke("query_search", { query, accountId, after });
}

/** Starts the download in the background if the message is not here yet. */
export function queryMessage(messageId: number): Promise<Opened> {
  return invoke("query_message", { messageId });
}

export function actionSyncNow(accountId: number): Promise<void> {
  return invoke("action_sync_now", { accountId });
}

/** The stable code of a failed command, for translation. */
export function errorCode(error: unknown): string {
  const code = (error as Partial<ApiError> | null)?.code;
  return typeof code === "string" ? code : "unknown";
}
