// The main window: folders, messages and the reading pane side by side.
import { useQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import {
  actionArchive,
  actionAnswer,
  actionCompose,
  actionDelete,
  actionEditDraft,
  actionMark,
  actionMove,
  actionSyncNow,
  actionUseLanguage,
  queryAccounts,
} from "./api";
import type { AnswerKind } from "./bindings/AnswerKind";
import type { Mailbox } from "./bindings/Mailbox";
import type { Mark } from "./bindings/Mark";
import type { MessageRow } from "./bindings/MessageRow";
import type { Targets } from "./bindings/Targets";
import { AccountSettings } from "./components/account-settings";
import { AddAccount } from "./components/add-account";
import { ConfirmDelete } from "./components/confirm-delete";
import { useAsked } from "./components/dialog";
import { Failures } from "./components/failures";
import { LinkDialog } from "./components/link-dialog";
import { MoveDialog } from "./components/move-dialog";
import { SearchBox } from "./components/search-box";
import { SettingsBar } from "./components/settings-bar";
import { SettingsDialog } from "./components/settings-dialog";
import { ShortcutHelp } from "./components/shortcut-help";
import { clampWidth, Splitter } from "./components/splitter";
import { Outbox } from "./components/outbox";
import { QuitQuestion } from "./components/quit";
import { StrayDrafts } from "./components/stray-drafts";
import { UpdateBar } from "./components/updates";
import { TopBar } from "./components/window-chrome";
import type { Place } from "./folders";
import { errorMessage, useI18n } from "./i18n";
import { useMailTarget } from "./mail-target";
import { MailboxMessages } from "./panes/MailboxMessages";
import type { ListHandle, ListState } from "./panes/MessageList";
import { ReadingPane, type ReaderHandle, type Removal } from "./panes/ReadingPane";
import { SearchResults } from "./panes/SearchResults";
import { Sidebar } from "./panes/Sidebar";
import { keys } from "./queries";
import { useSearch } from "./search";
import { updateSettings, useSettings } from "./settings";
import { movePaneFocus, useShortcuts } from "./shortcuts";

// The reading pane keeps at least this much room when the other two grow.
const MIN_READER = 320;
const SIDEBAR = { min: 160, max: 480 };
const LIST = { min: 240, max: 800 };

const NOTHING_CHOSEN: ListState = { active: undefined, chosen: new Set(), accountId: undefined };

/** Something about removing messages that the user has to decide. */
type Question = {
  targets: Targets;
  /** Called once the messages are gone from where they were. */
  onRemoved: () => void;
} & ({ kind: "move"; accountId: number | undefined } | { kind: "delete"; messages: number });

function useViewportWidth(): number {
  const [width, setWidth] = useState(() => window.innerWidth);
  useEffect(() => {
    const update = () => setWidth(window.innerWidth);
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, []);
  return width;
}

export function Shell() {
  const { t, locale } = useI18n();
  useEffect(() => {
    // The tray and the notifications stay in the language that they had.
    actionUseLanguage(locale).catch(() => {});
  }, [locale]);
  const settings = useSettings();
  const viewport = useViewportWidth();
  // What fits now, without changing the setting: the window may grow again.
  const sidebarMax = Math.min(SIDEBAR.max, viewport - LIST.min - MIN_READER);
  const sidebarWidth = clampWidth(settings.sidebarWidth, SIDEBAR.min, sidebarMax);
  const listMax = Math.min(LIST.max, viewport - sidebarWidth - MIN_READER);
  const listWidth = clampWidth(settings.listWidth, LIST.min, listMax);

  const [place, setPlace] = useState<Place | null>(null);
  const [list, setList] = useState<ListState>(NOTHING_CHOSEN);
  const listHandle = useRef<ListHandle>(null);
  const readerHandle = useRef<ReaderHandle>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [isAdding, setAdding] = useState(false);
  const [managedId, setManagedId] = useState<number | null>(null);

  const accountList = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts }).data;
  const accounts = useMemo(() => accountList ?? [], [accountList]);
  // Which account a message belongs to matters only if there are several.
  const accountNames = useMemo(
    () =>
      accounts.length > 1
        ? new Map(accounts.map((account) => [account.id, account.email]))
        : undefined,
    [accounts],
  );

  const search = useSearch();
  const searchInput = useRef<HTMLInputElement>(null);
  const clearSearch = search.clear;
  const open = useCallback(
    (next: Place) => {
      setPlace(next);
      clearSearch();
    },
    [clearSearch],
  );
  // The message to choose once its folder is shown.
  const [goal, setGoal] = useState<number | null>(null);
  const onGoalReached = useCallback(() => setGoal(null), []);
  useMailTarget((next, messageId) => {
    open(next);
    setGoal(messageId);
  });
  // What belonged to an account that was removed cannot stay open.
  const setSearchAccount = search.setAccountId;
  useEffect(() => {
    if (!accountList) {
      return;
    }
    const exists = (id: number) => accountList.some((account) => account.id === id);
    setPlace((current) => {
      const isGone =
        current?.kind === "folder"
          ? !exists(current.folder.accountId)
          : current !== null && accountList.length < 2;
      return isGone ? null : current;
    });
    if (search.accountId !== null && !exists(search.accountId)) {
      setSearchAccount(null);
    }
  }, [accountList, search.accountId, setSearchAccount]);
  const managed = accounts.find(({ id }) => id === managedId);
  const mailbox = useMemo<Mailbox | null>(
    () => (place?.kind === "folder" ? { kind: "folder", id: place.folder.id } : place),
    [place],
  );
  const isSearching = search.query !== "";
  const { conversations } = settings;
  const listKey = isSearching ? "search" : JSON.stringify([mailbox, conversations]);
  // Another list starts with nothing chosen.
  useEffect(() => setList(NOTHING_CHOSEN), [listKey]);

  // The local database reports success as a change, and what the server refuses as a failure.
  const [markError, setMarkError] = useState<unknown>(null);
  const [editError, setEditError] = useState<unknown>(null);
  const { asked: question, key: questionKey, ask, done } = useAsked<Question>();
  // Messages that were deleted from the results of this search.
  const [hidden, setHidden] = useState<ReadonlySet<number>>(new Set());
  useEffect(() => setHidden(new Set()), [search.query, search.accountId]);
  const markTargets = useCallback((targets: Targets, mark: Mark, value: boolean) => {
    setMarkError(null);
    actionMark(targets, mark, value).catch(setMarkError);
  }, []);
  const markMessages = useCallback(
    (ids: readonly number[], mark: Mark, value: boolean) =>
      markTargets({ kind: "messages", ids: [...ids], mailbox: null }, mark, value),
    [markTargets],
  );
  // A search finds messages.
  const rowsAreConversations = conversations && !isSearching;
  const markRows = useCallback(
    (keys: readonly number[], mark: Mark, value: boolean) => {
      if (rowsAreConversations && mailbox) {
        markTargets({ kind: "conversations", ids: [...keys], mailbox }, mark, value);
      } else {
        markMessages(keys, mark, value);
      }
    },
    [rowsAreConversations, mailbox, markTargets, markMessages],
  );

  const seenIn = isSearching ? null : mailbox;
  const run = (action: Promise<unknown>, onDone: () => void) => {
    setMarkError(null);
    action.then(onDone, setMarkError);
  };
  const remove = (
    removal: Removal,
    targets: Targets,
    accountId: number | undefined,
    onRemoved: () => void,
  ) => {
    if (removal === "archive") {
      run(actionArchive(targets), onRemoved);
    } else if (removal === "move") {
      ask({ kind: "move", targets, accountId, onRemoved });
    } else {
      setMarkError(null);
      actionDelete(targets, false).then((answer) => {
        if (answer.kind === "confirm") {
          ask({ kind: "delete", targets, messages: answer.messages, onRemoved });
        } else {
          onRemoved();
        }
      }, setMarkError);
    }
  };
  const removeRows = (removal: Removal) => {
    const ids = [...list.chosen];
    if (ids.length === 0) {
      return;
    }
    const targets: Targets =
      rowsAreConversations && mailbox
        ? { kind: "conversations", ids, mailbox }
        : { kind: "messages", ids, mailbox: seenIn };
    const accountId =
      !isSearching && place?.kind === "folder" ? place.folder.accountId : list.accountId;
    remove(removal, targets, accountId, () => {
      listHandle.current?.leave();
      if (isSearching && removal === "delete") {
        setHidden((before) => new Set([...before, ...ids]));
      }
    });
  };
  const removeMessage = (removal: Removal, message: MessageRow) => {
    if (!rowsAreConversations && message.id === list.active?.id) {
      removeRows(removal);
      return;
    }
    const targets: Targets = { kind: "messages", ids: [message.id], mailbox: seenIn };
    remove(removal, targets, message.accountId, () => {});
  };
  const toggle = (mark: Mark) => {
    if (list.active && list.chosen.size === 1) {
      readerHandle.current?.toggle(mark);
    } else if (list.chosen.size > 0) {
      markRows([...list.chosen], mark, !list.active?.[mark]);
    }
  };

  const compose = () => {
    // Without an account, there is nobody to write as.
    if (accounts.length > 0) {
      const accountId =
        place?.kind === "folder" ? place.folder.accountId : (list.accountId ?? null);
      run(actionCompose(accountId), () => {});
    }
  };

  const edit = (messageId: number) => {
    setEditError(null);
    actionEditDraft(messageId).catch(setEditError);
  };

  const answer = (messageId: number, kind: AnswerKind) => {
    setEditError(null);
    actionAnswer(messageId, kind).catch(setEditError);
  };
  const answerShown = (kind: AnswerKind) => {
    if (list.chosen.size === 1) {
      readerHandle.current?.answer(kind);
    }
  };

  useShortcuts({
    compose,
    reply: () => answerShown("reply"),
    replyAll: () => answerShown("reply_all"),
    forward: () => answerShown("forward"),
    help: () => setHelpOpen(true),
    settings: () => setSettingsOpen(true),
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
    nextMessage: () => listHandle.current?.step(1),
    previousMessage: () => listHandle.current?.step(-1),
    nextInConversation: () => readerHandle.current?.step(1),
    previousInConversation: () => readerHandle.current?.step(-1),
    toggleRead: () => toggle("seen"),
    toggleStar: () => toggle("flagged"),
    archive: () => removeRows("archive"),
    move: () => removeRows("move"),
    delete: () => removeRows("delete"),
    syncNow: () => {
      const ids =
        place?.kind === "folder" ? [place.folder.accountId] : accounts.map(({ id }) => id);
      for (const id of ids) {
        void actionSyncNow(id).catch(() => {});
      }
    },
    search: () => {
      searchInput.current?.focus();
      searchInput.current?.select();
    },
  });

  return (
    <div className="flex h-full flex-col">
      <TopBar />
      <UpdateBar />
      <Failures accounts={accounts} />
      <Outbox accounts={accounts} />
      <StrayDrafts accounts={accounts} onEdit={edit} />
      {editError !== null && (
        <p role="alert" className="border-b bg-muted px-4 py-1.5 text-sm text-destructive">
          {t("compose.openFailed", { reason: errorMessage(t, editError) })}
        </p>
      )}
      {markError !== null && (
        <p role="alert" className="border-b bg-muted px-4 py-1.5 text-sm text-destructive">
          {t("mark.failed", { reason: errorMessage(t, markError) })}
        </p>
      )}
      <div className="flex min-h-0 flex-1">
        <aside
          data-pane=""
          tabIndex={-1}
          aria-label={t("accounts.label")}
          className="on-ground flex shrink-0 flex-col bg-background -outline-offset-2"
          style={{ width: sidebarWidth }}
        >
          <Sidebar
            place={place}
            onSelect={open}
            onCompose={compose}
            onAddAccount={() => setAdding(true)}
            onManageAccount={setManagedId}
          />
          <SettingsBar
            onShowSettings={() => setSettingsOpen(true)}
            onShowShortcuts={() => setHelpOpen(true)}
          />
        </aside>
        <Splitter
          label={t("splitter.sidebar")}
          width={sidebarWidth}
          min={SIDEBAR.min}
          max={sidebarMax}
          onChange={(width) => updateSettings({ sidebarWidth: width })}
        />
        <section
          data-pane=""
          tabIndex={-1}
          aria-label={t("list.label")}
          className="on-card flex shrink-0 flex-col bg-list -outline-offset-2"
          style={{ width: listWidth }}
        >
          <SearchBox
            search={search}
            accounts={accounts}
            input={searchInput}
            onLeave={() => listHandle.current?.enter()}
          />
          {isSearching ? (
            <SearchResults
              query={search.query}
              accountId={search.accountId}
              hidden={hidden}
              accountNames={search.accountId === null ? accountNames : undefined}
              handle={listHandle}
              onChange={setList}
              onMark={markRows}
              onEdit={edit}
            />
          ) : mailbox === null ? (
            <p className="p-4 text-muted-foreground">{t("list.noFolder")}</p>
          ) : (
            <MailboxMessages
              key={listKey}
              mailbox={mailbox}
              conversations={conversations}
              accountNames={mailbox.kind === "inboxes" ? accountNames : undefined}
              goal={goal}
              onGoalReached={onGoalReached}
              handle={listHandle}
              onChange={setList}
              onMark={markRows}
              onEdit={edit}
            />
          )}
        </section>
        <Splitter
          label={t("splitter.list")}
          width={listWidth}
          min={LIST.min}
          max={listMax}
          onChange={(width) => updateSettings({ listWidth: width })}
        />
        <main
          data-pane=""
          tabIndex={-1}
          aria-label={t("reader.label")}
          className="on-card flex min-w-0 flex-1 flex-col bg-background -outline-offset-2"
        >
          <ReadingPane
            row={list.active}
            count={list.chosen.size}
            rowsAreConversations={rowsAreConversations}
            conversations={conversations}
            handle={readerHandle}
            onMark={markMessages}
            onMarkChosen={(mark, value) => markRows([...list.chosen], mark, value)}
            onRemoveChosen={removeRows}
            onRemoveMessage={removeMessage}
            onEdit={edit}
            onAnswer={answer}
            isTrash={!isSearching && place?.kind === "folder" && place.folder.role === "trash"}
          />
        </main>
      </div>
      <LinkDialog />
      <QuitQuestion />
      {question?.kind === "move" && (
        <MoveDialog
          key={questionKey}
          accountId={question.accountId}
          currentId={!isSearching && place?.kind === "folder" ? place.folder.id : undefined}
          onChoose={(folderId) => run(actionMove(question.targets, folderId), question.onRemoved)}
          onClose={done}
        />
      )}
      {question?.kind === "delete" && (
        <ConfirmDelete
          key={questionKey}
          messages={question.messages}
          onConfirm={() => run(actionDelete(question.targets, true), question.onRemoved)}
          onClose={done}
        />
      )}
      {isAdding && <AddAccount onClose={() => setAdding(false)} />}
      {managed && (
        <AccountSettings
          key={managed.id}
          account={managed}
          onClose={() => setManagedId(null)}
        />
      )}
      {settingsOpen && <SettingsDialog onClose={() => setSettingsOpen(false)} />}
      {helpOpen && <ShortcutHelp onClose={() => setHelpOpen(false)} />}
    </div>
  );
}
