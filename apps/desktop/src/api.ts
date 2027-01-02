// Typed calls of the commands in `src-tauri/src/main.rs`. The types are generated from Rust.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";

import type { AccountSettings } from "./bindings/AccountSettings";
import type { AccountSetup } from "./bindings/AccountSetup";
import type { AccountView } from "./bindings/AccountView";
import type { AnswerKind } from "./bindings/AnswerKind";
import type { ApiError } from "./bindings/ApiError";
import type { ComposeStart } from "./bindings/ComposeStart";
import type { Deleted } from "./bindings/Deleted";
import type { DraftAttachment } from "@/bindings/DraftAttachment";
import type { DraftContent } from "./bindings/DraftContent";
import type { DraftState } from "./bindings/DraftState";
import type { FailureView } from "./bindings/FailureView";
import type { FolderChoice } from "./bindings/FolderChoice";
import type { FolderDeletion } from "./bindings/FolderDeletion";
import type { FolderDestinations } from "./bindings/FolderDestinations";
import type { FolderView } from "./bindings/FolderView";
import type { FontView } from "./bindings/FontView";
import type { Found } from "./bindings/Found";
import type { IncomingFile } from "@/bindings/IncomingFile";
import type { Mailbox } from "./bindings/Mailbox";
import type { Mark } from "./bindings/Mark";
import type { MailTarget } from "./bindings/MailTarget";
import type { MessageRow } from "./bindings/MessageRow";
import type { MessageSlice } from "./bindings/MessageSlice";
import type { OAuthProvider } from "./bindings/OAuthProvider";
import type { OldDraftsView } from "./bindings/OldDraftsView";
import type { Opened } from "./bindings/Opened";
import type { OutboxEntry } from "./bindings/OutboxEntry";
import type { PasswordChange } from "./bindings/PasswordChange";
import type { PasswordInput } from "./bindings/PasswordInput";
import type { Person } from "./bindings/Person";
import type { MailSound } from "./bindings/MailSound";
import type { Preferences } from "./bindings/Preferences";
import type { PromotionReasonView } from "./bindings/PromotionReasonView";
import type { PromotionsView } from "./bindings/PromotionsView";
import type { Protection } from "./bindings/Protection";
import type { Role } from "./bindings/Role";
import type { StartProblem } from "./bindings/StartProblem";
import type { Emptying } from "./bindings/Emptying";
import type { ReadAll } from "./bindings/ReadAll";
import type { SaveResult } from "@/bindings/SaveResult";
import type { SaveView } from "@/bindings/SaveView";
import type { SignatureView } from "./bindings/SignatureView";
import type { StrayDraft } from "./bindings/StrayDraft";
import type { SortingView } from "./bindings/SortingView";
import type { Targets } from "./bindings/Targets";
import type { TemplateView } from "./bindings/TemplateView";
import type { Undoable } from "./bindings/Undoable";
import type { UndoneView } from "./bindings/UndoneView";
import type { UpdateState } from "./bindings/UpdateState";
import type { UserSessionStatus } from "./bindings/UserSessionStatus";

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

/**
 * The messages at positions `offset` on, the newest at 0, and how many there are. For
 * conversations, the newest message of each.
 */
export function queryMessages(
  mailbox: Mailbox,
  conversations: boolean,
  offset: number,
  limit: number,
): Promise<MessageSlice> {
  return invoke("query_messages", { mailbox, conversations, offset, limit });
}

/** The IDs of the messages or threads at these positions, for choosing many at once. */
export function queryMessageIds(
  mailbox: Mailbox,
  conversations: boolean,
  offset: number,
  limit: number,
): Promise<number[]> {
  return invoke("query_message_ids", { mailbox, conversations, offset, limit });
}

/**
 * Those of these messages or conversations that are certainly not in the mailbox. Without a
 * mailbox, those that are in no folder.
 */
export function queryMissing(
  mailbox: Mailbox | null,
  conversations: boolean,
  ids: number[],
): Promise<number[]> {
  return invoke("query_missing", { mailbox, conversations, ids });
}

/**
 * Contacts with words that start like `text`, without those that are recipients already.
 * `accountId` is the sender.
 */
export function queryAddresses(
  text: string,
  accountId: number,
  excluded: readonly string[],
): Promise<Person[]> {
  return invoke("query_addresses", { text, accountId, excluded });
}

/** Does not suggest an address until the user writes to it again. */
export function actionHideAddress(address: string): Promise<void> {
  return invoke("action_hide_address", { address });
}

/** The IDs of the messages that contain every part of `query`, the newest first. */
export function querySearch(query: string, accountId: number | null): Promise<Found> {
  return invoke("query_search", { query, accountId });
}

/** The rows of these messages that `query` found, up to 500, without those that are gone. */
export function queryRows(ids: readonly number[], query: string): Promise<MessageRow[]> {
  return invoke("query_rows", { ids, query });
}

/** Where a text has what `query` searches for, from and to, counted like in strings. */
export function queryTextMatches(text: string, query: string): Promise<[number, number][]> {
  return invoke("query_text_matches", { text, query });
}

/**
 * Marks what `query` searches for in the frame of this message and in no other, until it is empty.
 * Wait for the answer before the next one.
 */
export function actionMarkMatches(messageId: number, query: string): Promise<void> {
  return invoke("action_mark_matches", { messageId, query });
}

/** All messages of a conversation, the newest first, whatever folder they are in. */
export function queryConversation(messageId: number): Promise<MessageRow[]> {
  return invoke("query_conversation", { messageId });
}

/** Starts the download in the background if the message is not here yet. */
export function queryMessage(messageId: number): Promise<Opened> {
  return invoke("query_message", { messageId });
}

/**
 * Asks the sender to take the user off the mailing list. Only for messages whose `unsubscribe` is
 * `one_click`, and only after the user has confirmed it. Does not wait for the server: the state in
 * `queryMessage` changes, and the event `unsubscribe_ended` says when.
 */
export function actionUnsubscribe(messageId: number): Promise<void> {
  return invoke("action_unsubscribe", { messageId });
}

/**
 * Marks messages as read or starred, or as not. Does not wait for the server. If it refuses,
 * the change is undone and listed by `queryFailures`.
 */
export function actionMark(targets: Targets, mark: Mark, value: boolean): Promise<void> {
  return invoke("action_mark", { targets, mark, value });
}

/**
 * What marking everything in a mailbox as read would do. `actionReadAll` applies to exactly
 * these messages, until this is asked again.
 */
export function queryReadAll(mailbox: Mailbox): Promise<ReadAll> {
  return invoke("query_read_all", { mailbox });
}

/** Marks the messages as read that `queryReadAll` has counted. Does not wait, like `actionMark`. */
export function actionReadAll(id: number): Promise<void> {
  return invoke("action_read_all", { id });
}

/**
 * What emptying the trash or a junk folder would do. `actionEmpty` applies to exactly these
 * messages, until this or `queryReadAll` is asked again.
 */
export function queryEmpty(folder: number): Promise<Emptying> {
  return invoke("query_empty", { folder });
}

/** Deletes the messages for good that `queryEmpty` has counted. Does not wait, like `actionMark`. */
export function actionEmpty(id: number): Promise<void> {
  return invoke("action_empty", { id });
}

/** Moves messages to a folder of their account. Does not wait for the server. */
export function actionMove(targets: Targets, folderId: number): Promise<void> {
  return invoke("action_move", { targets, folderId });
}

/** Moves messages to the archive of their account. */
export function actionArchive(targets: Targets): Promise<void> {
  return invoke("action_archive", { targets });
}

/** Moves messages to the junk folder of their account, or from there to its inbox. */
export function actionJunk(targets: Targets, isJunk: boolean): Promise<void> {
  return invoke("action_junk", { targets, isJunk });
}

/**
 * Moves messages to the trash. If some would be gone for good, nothing happens and the answer
 * is `confirm`. Only set `forGood` after the user has agreed.
 */
export function actionDelete(targets: Targets, forGood: boolean): Promise<Deleted> {
  return invoke("action_delete", { targets, forGood });
}

/** All zero if promotions are not kept apart. */
export function queryPromotions(): Promise<PromotionsView> {
  return invoke("query_promotions");
}

/** `null` if the message is not among the promotions, whether these are kept apart or not. */
export function queryPromotionReason(id: number): Promise<PromotionReasonView | null> {
  return invoke("query_promotion_reason", { id });
}

/**
 * Puts messages among the promotions, or back in the inbox, with their whole conversations. What
 * else their senders want to sell follows, but nothing that may be something else.
 */
export function actionSort(targets: Targets, isPromotion: boolean): Promise<SortingView> {
  return invoke("action_sort", { targets, isPromotion });
}

/** What `actionUndo` would undo. */
export function queryUndo(): Promise<Undoable | null> {
  return invoke("query_undo");
}

/**
 * Undoes a command that has moved messages, or the last one without an ID. Does not wait for
 * the server. `null` if there is nothing to undo.
 */
export function actionUndo(id: number | null): Promise<UndoneView | null> {
  return invoke("action_undo", { id });
}

/** Creates a folder and returns its ID. Does not wait for the server. */
export function actionCreateFolder(
  accountId: number,
  parentId: number | null,
  name: string,
): Promise<number> {
  return invoke("action_create_folder", { accountId, parentId, name });
}

/** Changes the last level of the name of a folder. */
export function actionRenameFolder(folderId: number, name: string): Promise<void> {
  return invoke("action_rename_folder", { folderId, name });
}

/** Where `actionMoveFolder` can move a folder. It is in none of these already. */
export function queryFolderDestinations(folderId: number): Promise<FolderDestinations> {
  return invoke("query_folder_destinations", { folderId });
}

/** Moves a folder with everything in it into another one, or to the top with `null`. */
export function actionMoveFolder(folderId: number, parentId: number | null): Promise<void> {
  return invoke("action_move_folder", { folderId, parentId });
}

/** What to tell the user before a folder is deleted. */
export function queryFolderDeletion(folderId: number): Promise<FolderDeletion> {
  return invoke("query_folder_deletion", { folderId });
}

/** Deletes a folder with those in it. Only set `forGood` after the user has agreed. */
export function actionDeleteFolder(folderId: number, forGood: boolean): Promise<void> {
  return invoke("action_delete_folder", { folderId, forGood });
}

/** The changes that a server did not accept and that were not dismissed yet. */
export function queryFailures(): Promise<FailureView[]> {
  return invoke("query_failures");
}

export function actionRetryFailure(id: number): Promise<void> {
  return invoke("action_retry_failure", { id });
}

export function actionDismissFailure(id: number): Promise<void> {
  return invoke("action_dismiss_failure", { id });
}

/**
 * The address of the sanitized HTML of a message. Only show it in the sandboxed `MessageFrame`:
 * elsewhere, it would count as a part of the application.
 */
export function messageAddress(
  messageId: number,
  withRemotePictures: boolean,
  version?: number,
): string {
  // Another version only makes the address another one, so that the page is loaded again.
  const query = withRemotePictures ? "?remote" : version === undefined ? "" : `?${version}`;
  return `${convertFileSrc("", "mail")}message/${messageId}${query}`;
}

/** Opens a copy of an attachment with another program. */
export function actionOpenAttachment(attachmentId: number): Promise<void> {
  return invoke("action_open_attachment", { attachmentId });
}

/** Asks where to save an attachment. Returns whether it was saved. */
export function actionSaveAttachment(attachmentId: number): Promise<boolean> {
  return invoke("action_save_attachment", { attachmentId });
}

/** Attachments that are being saved together, or were not saved. */
export function querySaves(): Promise<SaveView[]> {
  return invoke("query_saves");
}

/**
 * Asks for a folder and saves these attachments there. Ends when all are saved or have failed.
 * `null` if nothing was started.
 */
export function actionSaveAttachments(
  messageId: number,
  attachmentIds: number[],
): Promise<SaveResult | null> {
  return invoke("action_save_attachments", { messageId, attachmentIds });
}

/** Tries again what was not saved. `elsewhere` asks for another folder. */
export function actionSaveAgain(id: number, elsewhere: boolean): Promise<SaveResult | null> {
  return invoke("action_save_again", { id, elsewhere });
}

export function actionDismissSave(id: number): Promise<void> {
  return invoke("action_dismiss_save", { id });
}

/** What the browser can do for a menu. Rust accepts nothing else. */
export type MenuCommand = "cut" | "copy" | "paste" | "select_all" | "copy_image" | "save_image";
export type MenuChoice = { command: MenuCommand } | { suggestion: number };

export type MenuView = {
  /** Where it was asked for, in pixels of the window. */
  x: number;
  y: number;
  /** It is for the message in a frame, not for something of the page itself. */
  isMessage: boolean;
  /** Whether they can be used. */
  commands: [MenuCommand, boolean][];
  /** What copying the link gives. */
  link: { text: string; isMail: boolean } | null;
  /** What a word that is spelled wrong could be. */
  suggestions: string[];
};

/** The menu that the browser has asked for. `null` if the request is over. */
export function queryMenu(id: number): Promise<MenuView | null> {
  return invoke("query_menu", { id });
}

/**
 * Ends the request for a menu, with the choice or `null`. The focus must be where it was before
 * the menu, because the browser acts there.
 */
export function actionAnswerMenu(id: number, choice: MenuChoice | null): Promise<void> {
  return invoke("action_answer_menu", { id, choice });
}

/** Opens a link in the browser. Only call this after the user has seen the address. */
export function actionOpenLink(address: string): Promise<void> {
  return invoke("action_open_link", { address });
}

/** How to add an account with this address. Asks no server. */
export function queryAccountSetup(email: string): Promise<AccountSetup> {
  return invoke("query_account_setup", { email });
}

/** Checks the servers, which can take a while, and returns the ID of the new account. */
export function actionAddPasswordAccount(input: PasswordInput): Promise<number> {
  return invoke("action_add_password_account", { input });
}

/** Waits until the user has signed in in the browser. Returns the ID of the account. */
export function actionAddOAuthAccount(
  provider: OAuthProvider,
  email: string | null,
): Promise<number> {
  return invoke("action_add_oauth_account", { provider, email });
}

/** The roles that folders can be chosen for. Empty if the provider does not allow it. */
export function queryFolderChoices(accountId: number): Promise<FolderChoice[]> {
  return invoke("query_folder_choices", { accountId });
}

/** Uses a folder for something, or with `null` the one that is found automatically. */
export function actionChooseFolder(
  accountId: number,
  role: Role,
  folderId: number | null,
): Promise<void> {
  return invoke("action_choose_folder", { accountId, role, folderId });
}

/** What can be changed about an account. Never includes the password. */
export function queryAccountSettings(accountId: number): Promise<AccountSettings> {
  return invoke("query_account_settings", { accountId });
}

/** Tries the servers first. If they refuse the login, nothing changes. */
export function actionChangePasswordAccount(
  accountId: number,
  input: PasswordChange,
): Promise<void> {
  return invoke("action_change_password_account", { accountId, input });
}

/** Waits until the user has signed in to the same account again in the browser. */
export function actionReauthorize(accountId: number): Promise<void> {
  return invoke("action_reauthorize", { accountId });
}

/** Changes the name that recipients see. Asks no server. */
export function actionRenameAccount(accountId: number, name: string | null): Promise<void> {
  return invoke("action_rename_account", { accountId, name });
}

/** Ends the attempt that one of the functions above waits for. It fails with `cancelled`. */
export function actionCancelAttempt(): Promise<void> {
  return invoke("action_cancel_attempt");
}

/** Deletes an account and its messages from this computer. */
export function actionRemoveAccount(accountId: number): Promise<void> {
  return invoke("action_remove_account", { accountId });
}

/** Who is signed in to Colimail itself. Asks no server. */
export function queryUserSession(): Promise<UserSessionStatus> {
  return invoke("query_user_session");
}

/** Sends a code to the address, for {@link actionSignInWithCode}. Waits for the server. */
export function actionRequestCode(email: string): Promise<void> {
  return invoke("action_request_code", { email });
}

export function actionSignInWithCode(email: string, code: string): Promise<void> {
  return invoke("action_sign_in_with_code", { email, code });
}

/** Waits until the user has signed in in the browser. */
export function actionSignInWithGoogle(): Promise<void> {
  return invoke("action_sign_in_with_google");
}

/**
 * Ends the sign-in that one of the two functions above waits for. It fails with `cancelled`, and
 * when this returns, another one can start.
 */
export function actionCancelSignIn(): Promise<void> {
  return invoke("action_cancel_sign_in");
}

export function actionSignOut(): Promise<void> {
  return invoke("action_sign_out");
}

/** Deletes the Colimail account of the user. Waits for the server. Only call it after asking. */
export function actionDeleteUser(): Promise<void> {
  return invoke("action_delete_user");
}

export function actionSyncNow(accountId: number): Promise<void> {
  return invoke("action_sync_now", { accountId });
}

/** The signatures of all accounts that have one. */
export function querySignatures(): Promise<SignatureView[]> {
  return invoke("query_signatures");
}

export function actionSetSignature(signature: SignatureView): Promise<void> {
  return invoke("action_set_signature", { signature });
}

/** Shows the main window, where the signature of the account can be written. */
export function actionEditSignature(accountId: number): Promise<void> {
  return invoke("action_edit_signature", { accountId });
}

/** The account that a window for writing has asked for. It is only returned once. */
export function actionTakeSignatureRequest(): Promise<number | null> {
  return invoke("action_take_signature_request");
}

/** The oldest one comes first. */
export function queryTemplates(): Promise<TemplateView[]> {
  return invoke("query_templates");
}

/** Returns its ID. */
export function actionAddTemplate(name: string, html: string): Promise<number> {
  return invoke("action_add_template", { name, html });
}

/** Fails with `template_gone` if it was deleted. */
export function actionChangeTemplate(template: TemplateView): Promise<void> {
  return invoke("action_change_template", { template });
}

export function actionDeleteTemplate(id: number): Promise<void> {
  return invoke("action_delete_template", { id });
}

/** Shows the main window, where the templates can be changed. */
export function actionManageTemplates(): Promise<void> {
  return invoke("action_manage_templates");
}

/** Whether a window for writing has asked for that. It is only said once. */
export function actionTakeTemplatesRequest(): Promise<boolean> {
  return invoke("action_take_templates_request");
}

/** What is printed above a message, and what of the message. */
export type PrintRequest = {
  messageId: number;
  /** Without its formats. */
  isPlain: boolean;
  /** Whether pictures on other servers are shown, which tells the sender about it. */
  hasRemote: boolean;
  title: string;
  subject: string;
  /** What each line is about, and its text. */
  lines: [label: string, text: string][];
};

/** Opens a window with the message, and asks there how to print it. */
export function actionPrint(request: PrintRequest): Promise<void> {
  return invoke("action_print", { request });
}

/** Opens a window for the message that a link of the kind `mailto:` asks for. */
export function actionComposeLink(address: string, accountId: number | null): Promise<void> {
  return invoke("action_compose_link", { address, accountId });
}

/** Opens a window for a new message, from this account by default. */
export function actionCompose(accountId: number | null): Promise<void> {
  return invoke("action_compose", { accountId });
}

/** Opens a window that answers or forwards a message. Works before the message was downloaded. */
export function actionAnswer(messageId: number, kind: AnswerKind): Promise<void> {
  return invoke("action_answer", { messageId, kind });
}

/** What the compose window that asks shows. This and the next ones only work there. */
export function queryComposition(): Promise<ComposeStart> {
  return invoke("query_composition");
}

/** Continues a draft in the window that shows it, or in a new one. */
export function actionEditDraft(messageId: number): Promise<void> {
  return invoke("action_edit_draft", { messageId });
}

/** Drafts that are in no folder, because their account has none for them. */
export function queryStrayDrafts(): Promise<StrayDraft[]> {
  return invoke("query_stray_drafts");
}

/** Saves the draft of this window. It is on the disk when this returns. */
export function actionSaveDraft(content: DraftContent): Promise<DraftState> {
  return invoke("action_save_draft", { content });
}

/**
 * Puts the message into the outbox and closes the window. Does not wait for the server. If this
 * fails, the window stays.
 */
export function actionSendComposition(content: DraftContent): Promise<void> {
  return invoke("action_send_composition", { content });
}

/** The same, but the message is sent at this time, in Unix seconds. It must be in the future. */
export function actionScheduleComposition(content: DraftContent, sendAt: number): Promise<void> {
  return invoke("action_schedule_composition", { content, sendAt });
}

/** Whether the clock of this computer has 24 hours, or `null` if the page has to know better. */
export function queryClock(): Promise<boolean | null> {
  return invoke("query_clock");
}

/** Messages that did not reach the server yet, or need the user. */
export function queryOutbox(): Promise<OutboxEntry[]> {
  return invoke("query_outbox");
}

/** Sends a message immediately. If its result was unknown, the user must have agreed. */
export function actionRetrySending(id: number): Promise<void> {
  return invoke("action_retry_sending", { id });
}

/**
 * Sends a message at another time, in Unix seconds. Only if it still waits, or has failed and cannot
 * have arrived.
 */
export function actionSchedule(id: number, sendAt: number): Promise<void> {
  return invoke("action_schedule", { id, sendAt });
}

/** The same for now, whatever its time was. */
export function actionSendNow(id: number): Promise<void> {
  return invoke("action_send_now", { id });
}

/** Takes a message out of the outbox and opens it in a window. */
export function actionEditUnsent(id: number): Promise<void> {
  return invoke("action_edit_unsent", { id });
}

/** The user knows that a message was sent whose result is unknown. */
export function actionConfirmSent(id: number): Promise<void> {
  return invoke("action_confirm_sent", { id });
}

/** Does without the copy of a message that was sent. */
export function actionDismissCopy(id: number): Promise<void> {
  return invoke("action_dismiss_copy", { id });
}

/** Whether the data is locked. Until it is open, commands that need it fail. */
export function queryProtection(): Promise<Protection> {
  return invoke("query_protection");
}

/** Opens the data. Takes a moment, because trying many passwords has to be slow. */
export function actionUnlock(password: string): Promise<void> {
  return invoke("action_unlock", { password });
}

/** Deletes all data. Only if the user has agreed. */
export function actionStartOver(): Promise<void> {
  return invoke("action_start_over");
}

export function actionSetMasterPassword(password: string): Promise<void> {
  return invoke("action_set_master_password", { password });
}

export function actionChangeMasterPassword(current: string, password: string): Promise<void> {
  return invoke("action_change_master_password", { current, password });
}

export function actionRemoveMasterPassword(current: string): Promise<void> {
  return invoke("action_remove_master_password", { current });
}

/** Ends the application, after what is left to do. */
export function actionRequestQuit(): Promise<void> {
  return invoke("action_request_quit");
}

/** Whether the user wanted to quit while messages were still being sent, or wait for a time soon. */
export function queryQuitting(): Promise<boolean> {
  return invoke("query_quitting");
}

export function actionStay(): Promise<void> {
  return invoke("action_stay");
}

export function actionQuit(): Promise<void> {
  return invoke("action_quit");
}

/** Drafts of version 1 that the user has not decided about. */
export function queryOldDrafts(): Promise<OldDraftsView | null> {
  return invoke("query_old_drafts");
}

/** Deletes them, or keeps the file with them where it is. */
export function actionDecideOldDrafts(keep: boolean): Promise<void> {
  return invoke("action_decide_old_drafts", { keep });
}

/** The fonts of this computer that messages can be written in. */
export function queryFonts(): Promise<FontView[]> {
  return invoke("query_fonts");
}

export function queryPreferences(): Promise<Preferences> {
  return invoke("query_preferences");
}

export function actionChangePreferences(preferences: Preferences): Promise<void> {
  return invoke("action_change_preferences", { preferences });
}

/** Once, to hear what it is like. Only Windows does something. */
export function actionPlaySound(sound: MailSound): Promise<void> {
  return invoke("action_play_sound", { sound });
}

/** The addresses of the senders whose pictures are always shown, except in the junk folder. */
export function queryTrustedSenders(): Promise<string[]> {
  return invoke("query_trusted_senders");
}

/** Records for how long the user has seen the text of a message. */
export function actionShown(
  id: number,
  milliseconds: number,
  isNext: boolean,
  wasUnread: boolean,
): Promise<void> {
  return invoke("action_shown", { id, milliseconds, isNext, wasUnread });
}

export function actionTrustSender(address: string): Promise<void> {
  return invoke("action_trust_sender", { address });
}

export function actionDistrustSender(address: string): Promise<void> {
  return invoke("action_distrust_sender", { address });
}

/** Whether the application starts with the computer. Only the system knows it. */
export function queryAutostart(): Promise<boolean> {
  return invoke("query_autostart");
}

export function actionSetAutostart(enabled: boolean): Promise<void> {
  return invoke("action_set_autostart", { enabled });
}

/** Says which language is shown, for the tray and the notifications. */
export function actionUseLanguage(language: string): Promise<void> {
  return invoke("action_use_language", { language });
}

/** What was clicked in a notification, but only once. */
export function actionTakeTarget(): Promise<MailTarget | null> {
  return invoke("action_take_target");
}

/** Where a message is in a list, or its conversation. `null` if it is gone. */
export function queryPosition(
  mailbox: Mailbox,
  conversations: boolean,
  messageId: number,
): Promise<number | null> {
  return invoke("query_position", { mailbox, conversations, messageId });
}

/** Whether the server has the draft of this window. */
export function queryDraftState(): Promise<DraftState> {
  return invoke("query_draft_state");
}

/**
 * Where the message is that a draft quotes. The same rules apply as for `messageAddress`.
 */
export function quoteAddress(id: number): string {
  return `${convertFileSrc("", "mail")}quote/${id}`;
}

/** The HTML of the quoted message, to be pasted into the text. Never show it. */
export function queryQuote(): Promise<string> {
  return invoke("query_quote");
}

/** Sets the title of the window for writing. The title of the page must not change. */
export function actionNameWindow(title: string): Promise<void> {
  return invoke("action_name_window", { title });
}

/** Closes the window and keeps the draft as it was saved last. */
export function actionCloseComposition(): Promise<void> {
  return invoke("action_close_composition");
}

/** Closes the window and deletes the draft for good. Only after the user has agreed. */
export function actionDiscardComposition(): Promise<void> {
  return invoke("action_discard_composition");
}

/** Keeps a picture for the text of the message and returns its ID. */
export function actionAddPicture(data: Uint8Array): Promise<string> {
  return invoke("action_add_picture", data);
}

/** Asks which files to attach. Each has to be finished then, unless it has a `code`. */
export function actionPickFiles(): Promise<IncomingFile[]> {
  return invoke("action_pick_files");
}

/** Starts to give a dropped or pasted file to Rust. Returns its ID. */
export function actionStartFile(name: string, size: number): Promise<string> {
  return invoke("action_start_file", { name, size });
}

/** Sends the part of a file that starts at `offset`. The parts must be in order. */
export function actionAddFilePart(id: string, offset: number, part: Uint8Array): Promise<void> {
  return invoke("action_add_file_part", part, {
    headers: { "file-id": id, offset: String(offset) },
  });
}

/** Makes a file an attachment of the message. It is on the disk then. */
export function actionFinishFile(fileId: string): Promise<DraftAttachment> {
  return invoke("action_finish_file", { fileId });
}

export function actionCancelFile(fileId: string): Promise<void> {
  return invoke("action_cancel_file", { fileId });
}

/** Opens a copy of an attachment of this message with another program. */
export function actionOpenDraftFile(fileId: string): Promise<void> {
  return invoke("action_open_draft_file", { fileId });
}

/** Asks where to save an attachment of this message. Returns whether it was saved. */
export function actionSaveDraftFile(fileId: string): Promise<boolean> {
  return invoke("action_save_draft_file", { fileId });
}

/** Brings the main window to the front, or opens it again. */
export function actionShowMailbox(): Promise<void> {
  return invoke("action_show_mailbox");
}

/** Why the data could not be opened, or `null`. */
export function queryStartProblem(): Promise<StartProblem | null> {
  return invoke("query_start_problem");
}

/** Ends the application and starts it again. */
export function actionRestart(): Promise<void> {
  return invoke("action_restart");
}

/** What is known about a newer version. An event says when it changes. */
export function queryUpdate(): Promise<UpdateState> {
  return invoke("query_update");
}

/** Looks for a newer version. `queryUpdate` has the result, like for the next one. */
export function actionCheckUpdate(): Promise<void> {
  return invoke("action_check_update");
}

export function actionDownloadUpdate(): Promise<void> {
  return invoke("action_download_update");
}

/** Quits as `actionRequestQuit` does, and installs the update then. */
export function actionInstallUpdate(): Promise<void> {
  return invoke("action_install_update");
}

/** Asks where to save the logs. Returns whether they were saved. */
export function actionExportLogs(): Promise<boolean> {
  return invoke("action_export_logs");
}

/** An error in the page, without its message, which can quote anything. */
export type PageError = {
  name: string;
  code: string | null;
  places: string[];
  isFatal: boolean;
};

export function actionReportPageError(error: PageError): Promise<void> {
  return invoke("action_report_page_error", { error });
}

/** What the title bar of a window does. */
export type WindowAct = "minimize" | "toggle_maximize" | "close" | "drag";

/** Does something with this window. It may refuse to close, for example to save first. */
export function actionWindow(act: WindowAct): Promise<void> {
  return invoke("action_window", { act });
}

/** Whether this window is maximized. */
export function queryWindow(): Promise<boolean> {
  return invoke("query_window");
}

/** The error of a failed command. Unknown errors have the code `unknown`. */
export function apiError(error: unknown): ApiError {
  const known = error as Partial<ApiError> | null;
  return typeof known?.code === "string" ? (known as ApiError) : { code: "unknown" };
}

/** The stable code of a failed command, for translation. */
export function errorCode(error: unknown): string {
  return apiError(error).code;
}
