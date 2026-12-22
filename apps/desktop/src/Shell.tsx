// The main window: folders, messages and the reading pane side by side.
import { useQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";

import { actionMark, actionSyncNow, queryAccounts } from "./api";
import type { Mailbox } from "./bindings/Mailbox";
import type { Mark } from "./bindings/Mark";
import type { Targets } from "./bindings/Targets";
import { AccountSettings } from "./components/account-settings";
import { AddAccount } from "./components/add-account";
import { Failures } from "./components/failures";
import { LinkDialog } from "./components/link-dialog";
import { SearchBox } from "./components/search-box";
import { SettingsBar } from "./components/settings-bar";
import { ShortcutHelp } from "./components/shortcut-help";
import { clampWidth, Splitter } from "./components/splitter";
import type { Place } from "./folders";
import { errorMessage, useI18n } from "./i18n";
import { MailboxMessages } from "./panes/MailboxMessages";
import type { ListHandle, ListState } from "./panes/MessageList";
import { ReadingPane, type ReaderHandle } from "./panes/ReadingPane";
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

const NOTHING_CHOSEN: ListState = { active: undefined, chosen: new Set() };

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
  const { t } = useI18n();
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
  const markTargets = useCallback((targets: Targets, mark: Mark, value: boolean) => {
    setMarkError(null);
    actionMark(targets, mark, value).catch(setMarkError);
  }, []);
  const markMessages = useCallback(
    (ids: readonly number[], mark: Mark, value: boolean) =>
      markTargets({ kind: "messages", ids: [...ids] }, mark, value),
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
  const toggle = (mark: Mark) => {
    if (list.active && list.chosen.size === 1) {
      readerHandle.current?.toggle(mark);
    } else if (list.chosen.size > 0) {
      markRows([...list.chosen], mark, !list.active?.[mark]);
    }
  };

  useShortcuts({
    help: () => setHelpOpen(true),
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
    nextMessage: () => listHandle.current?.step(1),
    previousMessage: () => listHandle.current?.step(-1),
    nextInConversation: () => readerHandle.current?.step(1),
    previousInConversation: () => readerHandle.current?.step(-1),
    toggleRead: () => toggle("seen"),
    toggleStar: () => toggle("flagged"),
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
      <Failures accounts={accounts} />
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
          className="flex shrink-0 flex-col bg-sidebar outline-none"
          style={{ width: sidebarWidth }}
        >
          <Sidebar
            place={place}
            onSelect={open}
            onAddAccount={() => setAdding(true)}
            onManageAccount={setManagedId}
          />
          <SettingsBar onShowShortcuts={() => setHelpOpen(true)} />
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
          className="flex shrink-0 flex-col outline-none"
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
              accountNames={search.accountId === null ? accountNames : undefined}
              handle={listHandle}
              onChange={setList}
              onMark={markRows}
            />
          ) : mailbox === null ? (
            <p className="p-4 text-muted-foreground">{t("list.noFolder")}</p>
          ) : (
            <MailboxMessages
              key={listKey}
              mailbox={mailbox}
              conversations={conversations}
              accountNames={mailbox.kind === "inboxes" ? accountNames : undefined}
              handle={listHandle}
              onChange={setList}
              onMark={markRows}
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
          className="flex min-w-0 flex-1 flex-col outline-none"
        >
          <ReadingPane
            row={list.active}
            count={list.chosen.size}
            rowsAreConversations={rowsAreConversations}
            conversations={conversations}
            handle={readerHandle}
            onMark={markMessages}
            onMarkChosen={(mark, value) => markRows([...list.chosen], mark, value)}
          />
        </main>
      </div>
      <LinkDialog />
      {isAdding && <AddAccount onClose={() => setAdding(false)} />}
      {managed && (
        <AccountSettings
          key={managed.id}
          account={managed}
          onClose={() => setManagedId(null)}
        />
      )}
      <ShortcutHelp open={helpOpen} onClose={() => setHelpOpen(false)} />
    </div>
  );
}
