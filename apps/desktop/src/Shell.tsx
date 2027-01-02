// The main window: folders, messages and the reading pane. In a narrow window, only icons are left
// of the folders, and all of them slide in from the side.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";

import { accountTags } from "./account-tags";
import {
  actionArchive,
  actionAnswer,
  actionCompose,
  actionComposeLink,
  actionPrint,
  actionDelete,
  actionEditDraft,
  actionJunk,
  actionMark,
  actionMove,
  actionMoveFolder,
  actionSort,
  actionSyncNow,
  actionUseLanguage,
  queryAccounts,
  type PrintRequest,
} from "./api";
import type { AnswerKind } from "./bindings/AnswerKind";
import type { FolderView } from "./bindings/FolderView";
import type { LinkView } from "./bindings/LinkView";
import type { Mailbox } from "./bindings/Mailbox";
import type { Mark } from "./bindings/Mark";
import type { MessageRow } from "./bindings/MessageRow";
import type { Targets } from "./bindings/Targets";
import { AccountSettings } from "./components/account-settings";
import { AddAccount } from "./components/add-account";
import { ConfirmDelete } from "./components/confirm-delete";
import { useAsked } from "./components/dialog";
import { Drawer } from "./components/drawer";
import { Failures } from "./components/failures";
import { FolderDialog, type FolderQuestion } from "./components/folder-dialogs";
import { LinkDialog, OpenLink } from "./components/link-dialog";
import { MoveDialog } from "./components/move-dialog";
import type { MenuItem } from "./components/menu";
import { ErrorNotice, Notices } from "./components/notices";
import { PromotionsNotice } from "./components/promotions-notice";
import { SearchBox } from "./components/search-box";
import { SettingsDialog } from "./components/settings-dialog";
import { SignatureDialog } from "./components/signature-settings";
import { TemplateDialog, type TemplateQuestion } from "./components/templates";
import { ShortcutHelp } from "./components/shortcut-help";
import { clampWidth, Splitter } from "./components/splitter";
import { Outbox } from "./components/outbox";
import { OldDraftsQuestion } from "./components/old-drafts";
import { QuitQuestion } from "./components/quit";
import { StrayDrafts } from "./components/stray-drafts";
import { UndoNotice, useUndo } from "./components/undo-notice";
import { UnsavedFiles } from "./components/unsaved-files";
import { UnsubscribeDialog } from "./components/unsubscribe-dialog";
import { DeleteUserDialog, SignInDialog, type UserQuestion } from "./components/user-account";
import { UpdateBar } from "./components/updates";
import { Welcome } from "./components/welcome";
import { DragArea, TopBar } from "./components/window-chrome";
import { flyAway, targetOf } from "./fly";
import { errorMessage, useI18n, type MessageKey } from "./i18n";
import { ListMemory } from "./list-memory";
import { cn } from "./lib/utils";
import { useMailTarget } from "./mail-target";
import { rowPeople } from "./message-people";
import { rowKey } from "./message-rows";
import { useDueMessages } from "./outbox";
import { usePaneDrag } from "./pane-drag";
import { MailboxMessages } from "./panes/MailboxMessages";
import type { Unsubscribing } from "./panes/MessageCard";
import type { ListHandle, ListState, RowChoice, RowDrag } from "./panes/MessageList";
import { ReadingPane, type ReaderHandle } from "./panes/ReadingPane";
import { Rail, railWidth } from "./panes/Rail";
import { ScheduledMessages } from "./panes/Scheduled";
import { SearchResults } from "./panes/SearchResults";
import { Sidebar } from "./panes/Sidebar";
import {
  canMoveInto,
  canMoveTo,
  dropName,
  mailboxOf,
  ownName,
  paneName,
  parentOf,
  type DropPlace,
  type MoveSource,
  type Place,
} from "./folders";
import {
  canArchive,
  leavesList,
  useFolderDestinations,
  useFolders,
  usePlace,
  usePromotions,
  type Removal,
} from "./place";
import { keys } from "./queries";
import { searchName, useSearch } from "./search";
import { useSignatureRequest } from "./signature-request";
import { useTemplatesRequest } from "./templates-request";
import { updateSettings, useSettings } from "./settings";
import {
  focusPane,
  movePaneFocus,
  useKeptFocus,
  useKeysFromRust,
  useShortcuts,
} from "./shortcuts";

// The minimum width of the reading pane while the others grow. All widths include the gaps.
const MIN_READER = 440;
/** Narrower than this, there is no room for the whole folder pane. */
const NARROW = 1000;
const SIDEBAR = { min: 180, max: 360 };
const LIST = { min: 240, max: 640 };
/** The width of a gap, which is that of a `Splitter`. */
const GAP = 10;

const NOTHING_CHOSEN: ListState = {
  active: undefined,
  index: undefined,
  chosen: new Set(),
  accountId: undefined,
};

/** A question about leaving a mailing list: with a request for a message, or in the browser. */
type Leaving =
  | { link: LinkView; messageId: number; sender: string }
  | { link: LinkView; messageId?: undefined };

/** What was done with messages that were removed. */
type Removed = {
  /** The folder that they were moved to, if the user has chosen it. */
  folderId?: number;
  /** Whether they are gone for good. */
  isFinal?: boolean;
  /** Whether the user has carried them there. */
  isDropped?: boolean;
};
/** Where the user has dropped messages: on this folder, or on a part of the inbox. */
type Drop = { folderId?: number };
/** What is on its way to the folder pane. */
type Dragged = { kind: "rows"; rows: RowChoice } | { kind: "folder"; folder: FolderView };
/** Who removes messages. */
type Remover = {
  /** Told about every command, which may fail. */
  track: (action: Promise<unknown>) => void;
  /** Called when the user has to answer something first. */
  onAsk: () => void;
  /** Called when it was done. */
  onRemoved: (how: Removed) => void;
};
/** A command that is removing rows from the list. */
type Running = {
  /** Their `rowKey`s. */
  keys: ReadonlySet<number>;
  /** Keys that were pressed while these rows were leaving. They are for the rows that come next. */
  waiting: Removal[];
};
/** Something about removing messages that the user has to decide. */
type Question = { targets: Targets; remover: Remover } & ({ kind: "move"; accountId: number | undefined; arePromotions: boolean } | { kind: "delete"; messages: number });

const listKeyOf = (mailbox: Mailbox | null, conversations: boolean) =>
  JSON.stringify([mailbox, conversations]);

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
  const client = useQueryClient();
  useEffect(() => {
    // The tray and the notifications stay in the language that they had.
    actionUseLanguage(locale).catch(() => {});
  }, [locale]);
  const settings = useSettings();
  const viewport = useViewportWidth();
  // What fits, without changing the setting: the window may grow again.
  const sidebarMax = Math.min(SIDEBAR.max, viewport - LIST.min - MIN_READER);
  const sidebarWidth = clampWidth(settings.sidebarWidth, SIDEBAR.min, sidebarMax);
  const isNarrow = viewport < NARROW;
  const foldersWidth = isNarrow ? railWidth() : sidebarWidth;
  const listMax = Math.min(LIST.max, viewport - foldersWidth - MIN_READER);
  const listWidth = clampWidth(settings.listWidth, LIST.min, listMax);

  const [list, setList] = useState<ListState>(NOTHING_CHOSEN);
  const [memory] = useState(() => new ListMemory());
  const listHandle = useRef<ListHandle>(null);
  const readerHandle = useRef<ReaderHandle>(null);
  /** What steps back while the settings are open. */
  const frame = useRef<HTMLDivElement>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [isAdding, setAdding] = useState(false);
  const [managedId, setManagedId] = useState<number | null>(null);
  /** The account whose signature is written. */
  const [signatureId, setSignatureId] = useState<number | null>(null);
  const [userQuestion, setUserQuestion] = useState<UserQuestion | null>(null);
  useSignatureRequest(setSignatureId);
  /** How often the templates were asked for since the settings are open. */
  const [templatesRequest, setTemplatesRequest] = useState(0);
  const [templateQuestion, setTemplateQuestion] = useState<TemplateQuestion | null>(null);
  useTemplatesRequest(() => {
    setSettingsOpen(true);
    setTemplatesRequest((count) => count + 1);
  });
  useDueMessages();
  const [folderQuestion, setFolderQuestion] = useState<FolderQuestion | null>(null);

  const accountQuery = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  const accountList = accountQuery.data;
  /** Whether there is mail to show, or an error about the accounts. */
  const hasMail = accountList
    ? accountList.length > 0
    : // The first number starts again with every try, but not the second one.
      accountQuery.failureCount > 0 || accountQuery.errorUpdateCount > 0;
  const accounts = useMemo(() => accountList ?? [], [accountList]);
  // Which account a message belongs to matters only if there are several.
  const accountLabels = useMemo(() => {
    const tags = accountTags(accounts);
    const labels = accounts.flatMap(({ id, email }) => {
      const tag = tags.get(id);
      return tag ? [[id, { ...tag, email }] as const] : [];
    });
    return labels.length > 1 ? new Map(labels) : undefined;
  }, [accounts]);

  const search = useSearch();
  const searchInput = useRef<HTMLInputElement>(null);
  const { place, home, open } = usePlace(accountList, search.clear);
  const { areApart } = usePromotions();

  const [wantsDrawer, setDrawer] = useState(false);
  if (wantsDrawer && !(isNarrow && hasMail)) {
    // Otherwise it would slide in when the window is narrow again.
    setDrawer(false);
  }
  const isDrawerOpen = wantsDrawer && isNarrow && hasMail;
  const foldersButton = useRef<HTMLButtonElement>(null);
  /** What to do once the drawer is closed and the rest of the window can have the focus. */
  const afterDrawer = useRef<(() => void) | null>(null);
  const closeDrawer = (then: (() => void) | null = null) => {
    afterDrawer.current = then;
    setDrawer(false);
  };
  const wasDrawerOpen = useRef(false);
  useLayoutEffect(() => {
    if (wasDrawerOpen.current && !isDrawerOpen) {
      foldersButton.current?.focus();
      afterDrawer.current?.();
      afterDrawer.current = null;
    }
    wasDrawerOpen.current = isDrawerOpen;
  }, [isDrawerOpen]);
  // The same folder can be in the pane, in the drawer, or behind an icon.
  useKeptFocus("[data-folder-pane], [data-welcome]", (lost, isListed) => {
    // A folder that was moved is a new row at another place.
    const name = isListed && lost.closest<HTMLElement>("[data-drop]")?.dataset.drop;
    const row = name
      ? document.querySelector<HTMLElement>(`[data-folder-pane] [data-drop="${name}"] button`)
      : null;
    row?.focus();
    if (row && document.activeElement === row) {
      return;
    }
    const pane = document.querySelector<HTMLElement>(
      !hasMail
        ? "[data-welcome] [data-pane]"
        : isDrawerOpen
          ? "[data-folder-pane] [role=dialog]"
          : "[data-folder-pane] [data-pane]",
    );
    if (pane) {
      focusPane(pane);
    }
  });
  const choose = (next: Place) => {
    open(next);
    closeDrawer();
  };
  // The message to choose once its folder is shown.
  const [goal, setGoal] = useState<number | null>(null);
  const onGoalReached = useCallback(() => setGoal(null), []);
  useMailTarget((next, messageId) => {
    // Whoever clicks on a notification wants to see what is new.
    memory.drop(listKeyOf(mailboxOf(next), settings.conversations));
    choose(next);
    setGoal(messageId);
  });
  // The local database reports success as a change, and what the server refuses as a failure.
  const [markError, setMarkError] = useState<unknown>(null);
  const [editError, setEditError] = useState<unknown>(null);
  const [printError, setPrintError] = useState<unknown>(null);
  // Nothing refers to an account that was removed.
  const { setAccountId: setSearchAccount, clear: clearSearch } = search;
  useEffect(() => {
    if (!accountList) {
      return;
    }
    if (accountList.length === 0) {
      clearSearch();
      // Nothing that the user can do then would take these away.
      setMarkError(null);
      setEditError(null);
    }
    const exists = (id: number) => accountList.some((account) => account.id === id);
    if (!settings.collapsedAccounts.every(exists)) {
      updateSettings({ collapsedAccounts: settings.collapsedAccounts.filter(exists) });
    }
    if (search.accountId !== null && !exists(search.accountId)) {
      setSearchAccount(null);
    }
  }, [accountList, settings.collapsedAccounts, search.accountId, setSearchAccount, clearSearch]);
  const managed = accounts.find(({ id }) => id === managedId);
  const signing = accounts.find(({ id }) => id === signatureId);
  const mailbox = useMemo(() => place && mailboxOf(place), [place]);
  const isSearching = search.query !== "";
  const { conversations } = settings;
  const listKey = isSearching ? "search" : listKeyOf(mailbox, conversations);
  /** What the memory knows it by. */
  const listName = isSearching ? searchName(search.query, search.accountId) : listKey;
  // Another list starts with nothing chosen, until it is where it was left.
  useEffect(() => setList(NOTHING_CHOSEN), [listKey]);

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

  const undo = useUndo(({ messages }) => {
    const back = new Set(messages);
    setHidden((before) => new Set([...before].filter((id) => !back.has(id))));
    const [only] = messages;
    if (messages.length === 1 && only !== undefined && !isSearching) {
      // If it is in this list, it is what the user wants to see.
      setGoal(only);
    }
  }, setMarkError);
  const seenIn = isSearching ? null : mailbox;
  // The results of a search can be from anywhere, so the active row decides.
  const isJunk = isSearching
    ? (list.active?.isJunk ?? false)
    : place?.kind === "folder" && place.folder.role === "junk";
  const isTrash = !isSearching && place?.kind === "folder" && place.folder.role === "trash";
  const run = (action: Promise<unknown>, onDone: () => void) => {
    setMarkError(null);
    action.then(onDone, setMarkError);
  };
  // The running commands that remove rows from the list. Rows can be deleted one after the other,
  // and the next rows are only known once a command has worked. Each list keeps its own.
  const removing = useRef(new Map<string, Set<Running>>());
  const shownName = useRef(listName);
  /** Keys that were pressed are not for what comes after something else. */
  const stopWaiting = () => {
    for (const running of [...removing.current.values()].flatMap((commands) => [...commands])) {
      running.waiting = [];
    }
  };
  useLayoutEffect(() => {
    shownName.current = listName;
    stopWaiting();
    for (const [name, commands] of removing.current) {
      if (commands.size === 0) {
        removing.current.delete(name);
      }
    }
  }, [listName]);
  const commandsHere = () => {
    const commands = removing.current.get(listName) ?? new Set<Running>();
    removing.current.set(listName, commands);
    return commands;
  };
  /** Whether a row of this list is being removed, or is gone and still shown. */
  const isGoing = (id: number) =>
    [...commandsHere()].some(({ keys }) => keys.has(id)) ||
    listHandle.current?.isLeaving(id) === true;
  const sort = (isPromotion: boolean, targets: Targets, remover: Remover, how: Removed) => {
    const action = actionSort(targets, isPromotion);
    if (isPromotion) {
      // Whoever does this knows where they are.
      updateSettings({ knowsPromotions: true });
    }
    undo.offer(action, action.then(({ senders }) => senders));
    remover.track(action);
    run(action, () => remover.onRemoved(how));
  };
  const moveTo = (folderId: number, targets: Targets, remover: Remover, isDropped = false) => {
    const action = actionMove(targets, folderId);
    undo.offer(action);
    remover.track(action);
    run(action, () => remover.onRemoved({ folderId, isDropped }));
  };
  /** `drop` says where the user has dropped them. Otherwise, moving asks for the folder. */
  const remove = (
    removal: Removal,
    targets: Targets,
    accountId: number | undefined,
    remover: Remover,
    { arePromotions = false, drop }: { arePromotions?: boolean; drop?: Drop | undefined } = {},
  ) => {
    /** Whoever has to answer first does not expect more to happen afterwards. */
    const askFirst = (next: Question) => {
      next.remover.onAsk();
      stopWaiting();
      ask(next);
    };
    if (removal === "promotion" || removal === "not_promotion") {
      sort(removal === "promotion", targets, remover, { isDropped: drop !== undefined });
    } else if (removal !== "move" && removal !== "delete") {
      const action =
        removal === "archive" ? actionArchive(targets) : actionJunk(targets, removal === "junk");
      undo.offer(action);
      remover.track(action);
      run(action, () => remover.onRemoved({}));
    } else if (removal === "move" && drop?.folderId !== undefined) {
      moveTo(drop.folderId, targets, remover, true);
    } else if (removal === "move") {
      askFirst({ kind: "move", targets, accountId, arePromotions, remover });
    } else {
      setMarkError(null);
      const action = actionDelete(targets, false);
      undo.offer(action);
      remover.track(action);
      action.then((answer) => {
        if (answer.kind === "confirm") {
          askFirst({ kind: "delete", targets, messages: answer.messages, remover });
        } else {
          remover.onRemoved({});
        }
      }, setMarkError);
    }
  };
  /** Lets a card fly from the message with this `rowKey`. */
  const fly = (key: number, row: MessageRow, removal: Removal, folderId: number | undefined) => {
    const shown = readerHandle.current?.shown();
    if (!shown) {
      return;
    }
    const { accountId } = row;
    const isGmail = accounts.find(({ id }) => id === accountId)?.provider === "gmail";
    const roles = {
      delete: "trash",
      junk: "junk",
      not_junk: "inbox",
      not_promotion: "inbox",
      archive: isGmail ? "all" : "archive",
      // Its folder is known.
      move: "archive",
    } as const;
    const target = isNarrow
      ? foldersButton.current
      : targetOf(
          removal === "promotion"
            ? "promotions"
            : { accountId, ...(folderId === undefined ? { role: roles[removal] } : { folderId }) },
        );
    // The reading pane may still show the one before.
    const message = rowKey(shown.message, rowsAreConversations) === key ? shown.message : row;
    flyAway(
      shown.box,
      {
        sender: rowPeople(t, locale, message),
        subject: message.subject?.trim() || t("list.noSubject"),
      },
      target,
    );
  };
  /** Where rows of this list come from if they are moved. */
  const sourceOf = (accountId: number | undefined): MoveSource =>
    !isSearching && place?.kind === "folder"
      ? { accountId: place.folder.accountId, currentId: place.folder.id }
      : { accountId, currentId: undefined };
  /** Which part of the inbox these rows can change to, if all of them are in the other one. */
  const sortingOf = ({ keys, rows }: RowChoice): "promotion" | "not_promotion" | undefined => {
    if (!areApart) {
      return undefined;
    }
    if (!isSearching) {
      return place?.kind === "promotions"
        ? "not_promotion"
        : place?.kind === "inboxes" || (place?.kind === "folder" && place.folder.role === "inbox")
          ? "promotion"
          : undefined;
    }
    const found = rows?.filter((row) => keys.has(row.id)) ?? [];
    if (found.length === 0) {
      return undefined;
    }
    if (found.every(({ isPromotion }) => isPromotion)) {
      return "not_promotion";
    }
    const inboxes = new Set(allFolders().flatMap(({ id, role }) => (role === "inbox" ? [id] : [])));
    const isInInbox = ({ isPromotion, folders }: MessageRow) =>
      !isPromotion && folders.some((id) => inboxes.has(id));
    return found.every(isInInbox) ? "promotion" : undefined;
  };
  const accountOf = (rows: RowChoice) => sourceOf(rows.accountId).accountId;
  /**
   * Removes rows, whether they are chosen or not. `waiting` is for the rows that come after
   * them, and `drop` is for those that were dragged.
   */
  const removeRows = (
    removal: Removal,
    rows: RowChoice,
    waiting: readonly Removal[] = [],
    drop?: Drop,
  ) => {
    // What is already being removed must not be deleted again: that would ask whether to delete it
    // for good.
    const ids = [...rows.keys].filter((id) => !isGoing(id));
    if (ids.length === 0) {
      return;
    }
    const targets: Targets =
      rowsAreConversations && mailbox
        ? { kind: "conversations", ids, mailbox }
        : { kind: "messages", ids, mailbox: seenIn };
    const accountId = accountOf(rows);
    // What waits for a command that fails is forgotten together with it.
    // Sorting takes whole conversations along, whatever a row stands for.
    const isSorting = removal === "promotion" || removal === "not_promotion";
    const all = isSorting ? (listHandle.current?.withConversations(ids) ?? ids) : ids;
    const running: Running = { keys: new Set(all), waiting: [...waiting] };
    const track = (action: Promise<unknown>) => {
      const commands = commandsHere();
      const end = () => {
        commands.delete(running);
        listHandle.current?.check();
      };
      commands.add(running);
      action.then(end, end);
    };
    // This one has either just ended or not begun.
    const onAsk = () => {
      running.waiting = [];
    };
    const onRemoved = ({ folderId, isFinal, isDropped }: Removed) => {
      const to = allFolders().find(({ id }) => id === folderId);
      const leaves = leavesList(removal, isSearching ? null : place, accounts, to);
      const list = listHandle.current;
      if (shownName.current !== listName || !list) {
        // Another list is shown, which has nothing to do with this.
        if (leaves) {
          memory.forget(listName, all);
        }
        return;
      }
      const now = list.chosen();
      const [key] = ids;
      const isAlone = ids.length === 1 && now.keys.size === 1 && now.keys.has(key as number);
      if (key !== undefined && isAlone && leaves && !isSearching && !isFinal && !isDropped && rows.row) {
        fly(key, rows.row, removal, folderId);
      }
      const next = list.leave(leaves, all);
      if (next !== undefined) {
        readerHandle.current?.expect(next);
      }
      if (isSearching && leaves) {
        setHidden((before) => new Set([...before, ...ids]));
      }
      const [again, ...others] = running.waiting;
      if (again) {
        removeChosen(again, others);
      }
    };
    const arePromotions = sortingOf(rows) === "not_promotion";
    remove(removal, targets, accountId, { track, onAsk, onRemoved }, { arePromotions, drop });
  };
  const allFolders = () =>
    client
      .getQueriesData<FolderView[]>({ queryKey: ["folders"] })
      .flatMap(([, folders]) => folders ?? []);
  /**
   * What happens when rows are dropped on a place of the folder pane. Nothing if that is not
   * possible, which the pane shows as well.
   */
  const dropRowsOn = (rows: RowChoice, to: Place): (() => void) | undefined => {
    const sorting = sortingOf(rows);
    const isInbox = to.kind === "inboxes" || (to.kind === "folder" && to.folder.role === "inbox");
    if (to.kind === "folder" && !canMoveTo(to.folder, sourceOf(rows.accountId))) {
      return undefined;
    }
    if (sorting && (sorting === "promotion" ? to.kind === "promotions" : isInbox)) {
      return () => removeRows(sorting, rows, [], {});
    }
    if (to.kind !== "folder") {
      return undefined;
    }
    const { id } = to.folder;
    return () => removeRows("move", rows, [], { folderId: id });
  };
  /** Moves a folder with everything in it into another one, or with `null` out of all of them. */
  const moveFolder = async (folder: FolderView, parent: FolderView | null) => {
    setMarkError(null);
    const folders = allFolders();
    const now = folders.find(({ id }) => id === folder.id) ?? folder;
    await actionMoveFolder(folder.id, parent?.id ?? null);
    undo.offerFolder(now, parentOf(now, folders), parent);
  };
  const dropFolderOn = (folder: FolderView, to: DropPlace): (() => void) | undefined => {
    if (to.kind !== "folder" && to.kind !== "top") {
      return undefined;
    }
    if (to.kind === "top" && to.accountId !== folder.accountId) {
      return undefined;
    }
    const parent = to.kind === "folder" ? to.folder : null;
    return destinations && canMoveInto(parent, destinations)
      ? () => run(moveFolder(folder, parent), () => {})
      : undefined;
  };
  const dropOn = (item: Dragged, to: DropPlace): (() => void) | undefined =>
    item.kind === "folder"
      ? dropFolderOn(item.folder, to)
      : to.kind === "top"
        ? undefined
        : dropRowsOn(item.rows, to);
  const placeWith = (name: string): DropPlace | undefined => {
    const places: DropPlace[] = [
      { kind: "inboxes" },
      { kind: "promotions" },
      ...accounts.map(({ id }): DropPlace => ({ kind: "top", accountId: id })),
      ...allFolders().map((folder): DropPlace => ({ kind: "folder", folder })),
    ];
    return places.find((one) => dropName(one) === name);
  };
  const drag = usePaneDrag<Dragged>({
    accountOf: (item) => (item.kind === "folder" ? item.folder.accountId : accountOf(item.rows)),
    isFromPane: ({ kind }) => kind === "folder",
    dropOn: (item, name) => {
      const to = placeWith(name);
      return to && dropOn(item, to);
    },
    textOf: (item, over) => {
      if (item.kind === "folder") {
        const to = over === null ? undefined : placeWith(over);
        return {
          title: ownName(item.folder),
          detail:
            to?.kind === "folder"
              ? t("drag.into", { name: paneName(to.folder, t) })
              : to
                ? t("drag.toTop")
                : "",
        };
      }
      const { rows } = item;
      const { row } = rows;
      // Where they can be dropped all the same, they are sorted.
      const detail = accountOf(rows) === undefined && over === null ? t("move.severalAccounts") : "";
      if (rows.keys.size === 1 && row && rows.keys.has(rowKey(row, rowsAreConversations))) {
        return {
          title: rowPeople(t, locale, row),
          detail: detail || row.subject?.trim() || t("list.noSubject"),
        };
      }
      const count = rows.keys.size.toLocaleString(locale);
      return { title: t(rowsAreConversations ? "drag.conversations" : "drag.messages", { count }), detail };
    },
  });
  const { dragged, press: pressDrag, change: changeDrag, cancel: cancelDrag } = drag;
  const rowDrag: RowDrag = {
    rows: dragged?.kind === "rows" ? dragged.rows : null,
    isRefused: drag.isRefused,
    press: (event, rows) => pressDrag(event, { kind: "rows", rows }),
    lose: (gone) =>
      changeDrag((item) => {
        if (item.kind !== "rows") {
          return item;
        }
        const keys = new Set([...item.rows.keys].filter((key) => !gone.has(key)));
        return keys.size > 0 ? { kind: "rows", rows: { ...item.rows, keys } } : null;
      }),
    cancel: cancelDrag,
  };
  const carried = dragged?.kind === "folder" ? dragged.folder : null;
  const asked = useFolderDestinations(carried?.id ?? null);
  const destinations = asked.isError ? undefined : asked.data;
  const carriedAmong = useFolders(carried?.accountId ?? null).data;
  useEffect(() => {
    if (!carried || !carriedAmong) {
      return;
    }
    const now = carriedAmong.find(({ id }) => id === carried.id);
    if (now !== carried) {
      // Another program has changed it, or even deleted it.
      changeDrag(() => (now?.canChange ? { kind: "folder", folder: now } : null));
    }
  }, [carried, carriedAmong, changeDrag]);
  // The folder pane that it comes from is replaced.
  useEffect(() => cancelDrag, [isNarrow, isDrawerOpen, cancelDrag]);
  /** Removes the chosen rows, and with the `waiting` keys those that come after them. */
  const removeChosen = (removal: Removal, waiting: readonly Removal[] = [], isRepeated = false) => {
    const chosen = listHandle.current?.chosen();
    if (!chosen) {
      return;
    }
    const running = [...commandsHere()].find(({ keys }) =>
      [...chosen.keys].some((id) => keys.has(id)),
    );
    if (!running) {
      removeRows(removal, chosen, waiting);
    } else if (!isRepeated) {
      // A key that is held must not go on once it is let go.
      running.waiting.push(removal, ...waiting);
    }
  };
  const deleteRows = (rows: RowChoice) => removeRows("delete", rows);
  const removeMessage = (removal: Removal, message: MessageRow) => {
    if (!rowsAreConversations && message.id === list.active?.id && !isLost) {
      removeChosen(removal);
      return;
    }
    const targets: Targets = { kind: "messages", ids: [message.id], mailbox: seenIn };
    const remover: Remover = {
      track: () => {},
      onAsk: () => {},
      onRemoved: () => {
        if (removal === "not_promotion" && isLost && !isSearching && place?.kind !== "promotions") {
          // It is back in this list.
          setGoal(message.id);
        } else {
          readerHandle.current?.leave(message.id);
        }
      },
    };
    const arePromotions = isSearching ? message.isPromotion : place?.kind === "promotions";
    remove(removal, targets, message.accountId, remover, { arePromotions });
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

  useKeysFromRust();
  const print = (request: PrintRequest) => {
    setPrintError(null);
    actionPrint(request).catch(setPrintError);
  };
  /** With the account that has got the message with the link. */
  const composeLink = (address: string, accountId = list.active?.accountId ?? null) => {
    setEditError(null);
    actionComposeLink(address, accountId).catch(setEditError);
  };
  const leaving = useAsked<Leaving>();
  const unsubscribing: Unsubscribing = {
    leave: ({ id, accountId }, sender, { way, link }) => {
      if (way === "mail") {
        composeLink(link.address, accountId);
      } else {
        leaving.ask(way === "page" ? { link } : { link, messageId: id, sender });
      }
    },
    open: (link) => leaving.ask({ link }),
  };
  const closeLeaving = () => {
    leaving.done();
    // The button that has opened it may be gone, because the state has changed.
    const main = document.querySelector<HTMLElement>("main[data-pane]");
    if (main && document.activeElement === document.body) {
      focusPane(main);
    }
  };

  const listPane = useRef<HTMLElement>(null);
  const leaveNotices = () => {
    // It is not `enter`, which would open a message.
    const pane = listPane.current ?? document.querySelector<HTMLElement>("[data-welcome] [data-pane]");
    if (pane) {
      focusPane(pane);
      if (document.activeElement === document.body) {
        // There is no list to have the focus.
        pane.focus();
      }
    }
  };

  const edit = (messageId: number) => {
    setEditError(null);
    actionEditDraft(messageId).catch(setEditError);
  };

  /** Another program has removed the open message, so the list keys have nothing to act on. */
  const isLost = list.active !== undefined && list.chosen.size === 0;
  const answer = (messageId: number, kind: AnswerKind) => {
    setEditError(null);
    actionAnswer(messageId, kind).catch(setEditError);
  };
  const answerShown = (kind: AnswerKind) => {
    if (list.chosen.size === 1 || isLost) {
      readerHandle.current?.answer(kind);
    }
  };

  /** The actions for rows of the list, in the order of the bar above the message. */
  const menuItems = (rows: RowChoice): MenuItem[] => {
    const { row } = rows;
    const ids = [...rows.keys];
    const isAlone = ids.length === 1;
    const from = isSearching ? null : place;
    // The keys act on the open message, which can be another one of the conversation.
    const read = list.chosen.size === 1 ? readerHandle.current?.shown()?.message : undefined;
    const message =
      isAlone && read && rowKey(read, rowsAreConversations) === ids[0] ? read : isAlone ? row : undefined;
    // Several rows change to the opposite of the active one, as with the keys.
    const example = isAlone ? row : list.active;
    const mark = (which: Mark) => {
      const value = !example?.[which];
      return () => {
        if (which === "seen") {
          readerHandle.current?.decide(ids);
        }
        markRows(ids, which, value);
      };
    };
    const areJunk = isSearching && isAlone ? (row?.isJunk ?? false) : isJunk;
    const removal = (which: Removal, label: MessageKey): MenuItem => ({
      label: t(label),
      onChoose: () => removeRows(which, rows),
    });
    const answers = [
      ["reply", "answer.reply"],
      ["reply_all", "answer.replyAll"],
      ["forward", "answer.forward"],
    ] as const satisfies [AnswerKind, MessageKey][];
    // A draft is no mail that somebody has sent.
    const isDraft = isAlone && row?.draft === true;
    const sorting = isDraft ? undefined : sortingOf(rows);
    const groups: MenuItem[][] = [
      message?.draft
        ? [{ label: t("draft.edit"), onChoose: () => edit(message.id) }]
        : message
          ? answers.map(([kind, label]) => ({
              label: t(label),
              onChoose: () => answer(message.id, kind),
            }))
          : [],
      [
        { label: t(example?.seen ? "mark.unread" : "mark.read"), onChoose: mark("seen") },
        { label: t(example?.flagged ? "mark.unstar" : "mark.star"), onChoose: mark("flagged") },
      ],
      [
        ...(canArchive(from, accounts) ? [removal("archive", "remove.archive")] : []),
        // Messages of several accounts have no folder in common.
        ...(from?.kind === "folder" || rows.accountId !== undefined
          ? [removal("move", "remove.move")]
          : []),
        ...(sorting
          ? [removal(sorting, sorting === "promotion" ? "remove.promotion" : "remove.notPromotion")]
          : []),
        ...(isDraft
          ? []
          : [
              areJunk
                ? removal("not_junk", "remove.notJunk")
                : removal("junk", "remove.junk"),
            ]),
      ],
      [removal("delete", isTrash ? "remove.deleteForGood" : "remove.delete")],
    ];
    return groups
      .filter((group) => group.length > 0)
      .flatMap((group, index) =>
        group.map((item, at) => ({ ...item, startsGroup: index > 0 && at === 0 })),
      );
  };

  const anywhere = {
    compose,
    help: () => setHelpOpen(true),
    settings: () => setSettingsOpen(true),
    syncNow: () => {
      const ids =
        place?.kind === "folder" ? [place.folder.accountId] : accounts.map(({ id }) => id);
      for (const id of ids) {
        void actionSyncNow(id).catch(() => {});
      }
    },
  };
  const goToSearch = () => {
    searchInput.current?.focus();
    searchInput.current?.select();
  };
  useShortcuts(
    isDrawerOpen
      ? {
          ...anywhere,
          // These lead out of the drawer. The others are for messages under it, so they do nothing.
          nextPane: () => closeDrawer(() => movePaneFocus(1)),
          previousPane: () => closeDrawer(() => movePaneFocus(-1)),
          search: () => closeDrawer(goToSearch),
        }
      : {
          ...anywhere,
          reply: () => answerShown("reply"),
          replyAll: () => answerShown("reply_all"),
          forward: () => answerShown("forward"),
          nextPane: () => movePaneFocus(1),
          previousPane: () => movePaneFocus(-1),
          nextMessage: () => listHandle.current?.step(1),
          previousMessage: () => listHandle.current?.step(-1),
          nextInConversation: () => readerHandle.current?.step(1),
          previousInConversation: () => readerHandle.current?.step(-1),
          toggleConversation: () => readerHandle.current?.toggleDeck(),
          print: () => readerHandle.current?.print(),
          toggleRead: () => toggle("seen"),
          toggleStar: () => toggle("flagged"),
          archive: ({ repeat }) => removeChosen("archive", [], repeat),
          move: () => removeChosen("move"),
          undo: () => {
            setMarkError(null);
            undo.undo();
          },
          junk: () => removeChosen(isJunk ? "not_junk" : "junk"),
          delete: ({ repeat }) => removeChosen("delete", [], repeat),
          search: goToSearch,
        },
  );

  const sidebar = (
    <Sidebar
      isInDrawer={isNarrow}
      place={place}
      onSelect={choose}
      onCompose={compose}
      onAddAccount={() => setAdding(true)}
      onManageAccount={setManagedId}
      onAskFolder={setFolderQuestion}
      onShowSettings={() => setSettingsOpen(true)}
      onShowShortcuts={() => setHelpOpen(true)}
      onAskUser={setUserQuestion}
      onPressFolder={(event, name) => {
        const from = placeWith(name);
        if (from?.kind === "folder" && from.folder.canChange) {
          pressDrag(event, { kind: "folder", folder: from.folder });
        }
      }}
      drop={
        // Where a folder can go is only known after a moment.
        dragged && (dragged.kind === "rows" || destinations)
          ? {
              accepts: (to) => dropOn(dragged, to) !== undefined,
              over: drag.over,
              isFolder: dragged.kind === "folder",
              isRefused: drag.isRefused,
              opened: drag.opened,
            }
          : null
      }
    />
  );
  const notices = (
    <Notices onLeave={leaveNotices}>
      {/* What needs the user comes first. */}
      <Outbox
        accounts={accounts}
        // The list says it already.
        hidesMissed={place?.kind === "scheduled" && !isSearching}
      />
      <Failures accounts={accounts} />
      <UnsavedFiles />
      {editError !== null && (
        <ErrorNotice onDismiss={() => setEditError(null)}>
          {t("compose.openFailed", { reason: errorMessage(t, editError) })}
        </ErrorNotice>
      )}
      {printError !== null && (
        <ErrorNotice onDismiss={() => setPrintError(null)}>
          {t("print.failed", { reason: errorMessage(t, printError) })}
        </ErrorNotice>
      )}
      {markError !== null && (
        <ErrorNotice onDismiss={() => setMarkError(null)}>
          {t("mark.failed", { reason: errorMessage(t, markError) })}
        </ErrorNotice>
      )}
      <StrayDrafts accounts={accounts} onEdit={edit} />
      <PromotionsNotice
        isOpen={place?.kind === "promotions"}
        onShow={() => choose({ kind: "promotions" })}
      />
      <UpdateBar />
    </Notices>
  );
  return (
    <div className="h-full overflow-clip bg-ground-deep">
      {/* The dialogs are outside of it, because it moves. */}
      <div
        ref={frame}
        className="relative flex h-full flex-col bg-ground data-receded:overflow-clip data-receded:rounded-window"
      >
        {hasMail ? (
          <>
            <div className="on-ground flex min-h-0 flex-1" inert={isDrawerOpen}>
              {/* Only this changes with the width of the window. The list and the mail keep
                  their state. */}
              <div data-folder-pane="" className="flex shrink-0">
                <aside
                  data-pane=""
                  tabIndex={-1}
                  aria-label={t("accounts.label")}
                  className={cn("shrink-0 pb-2.5 -outline-offset-2", !isNarrow && "pl-2.5")}
                  style={{ width: isNarrow ? foldersWidth : sidebarWidth - GAP }}
                >
                  {isNarrow ? (
                    <Rail
                      accounts={accountList}
                      place={place}
                      home={home}
                      isExpanded={isDrawerOpen}
                      foldersButton={foldersButton}
                      onSelect={open}
                      onShowFolders={() => setDrawer(true)}
                      onCompose={compose}
                      onShowSettings={() => setSettingsOpen(true)}
                      onShowShortcuts={() => setHelpOpen(true)}
                      onAskUser={setUserQuestion}
                    />
                  ) : (
                    sidebar
                  )}
                </aside>
                {!isNarrow && (
                  <Splitter
                    label={t("splitter.sidebar")}
                    width={sidebarWidth}
                    min={SIDEBAR.min}
                    max={Math.max(SIDEBAR.min, sidebarMax)}
                    onChange={(width) => updateSettings({ sidebarWidth: width })}
                  />
                )}
              </div>
              <div className="flex min-w-0 flex-1 flex-col">
                {/* These stay in the same place in the document, so that the mail is not loaded
                    again. */}
                <div className="flex min-h-0 flex-1">
                  <div className="flex shrink-0 flex-col pb-2.5" style={{ width: listWidth }}>
                    <DragArea className="h-2.5 shrink-0" />
                    <section
                      ref={listPane}
                      data-pane=""
                      tabIndex={-1}
                      aria-label={t("list.label")}
                      className="on-card flex min-h-0 flex-1 flex-col overflow-hidden rounded-card bg-list -outline-offset-2"
                    >
                      <SearchBox
                        search={search}
                        input={searchInput}
                        onLeave={() => listHandle.current?.enter()}
                      />
                      {isSearching ? (
                        <SearchResults
                          query={search.query}
                          text={search.text}
                          accounts={accounts}
                          accountId={search.accountId}
                          onAccountId={search.setAccountId}
                          onClear={() => {
                            // The button is gone then.
                            searchInput.current?.focus();
                            search.clear();
                          }}
                          hidden={hidden}
                          accountLabels={search.accountId === null ? accountLabels : undefined}
                          handle={listHandle}
                          onChange={setList}
                          onMark={markRows}
                          onEdit={edit}
                          isTrash={isTrash}
                          onDelete={deleteRows}
                          menuItems={menuItems}
                          drag={isNarrow ? undefined : rowDrag}
                          readsConversations={conversations}
                          memory={memory}
                          isGoing={isGoing}
                        />
                      ) : place?.kind === "scheduled" ? (
                        <ScheduledMessages accounts={accounts} />
                      ) : mailbox === null ? (
                        <p className="p-4 text-muted-foreground">{t("list.noFolder")}</p>
                      ) : (
                        <MailboxMessages
                          key={listKey}
                          name={listKey}
                          memory={memory}
                          isGoing={isGoing}
                          mailbox={mailbox}
                          conversations={conversations}
                          accountLabels={mailbox.kind === "folder" ? undefined : accountLabels}
                          goal={goal}
                          onGoalReached={onGoalReached}
                          handle={listHandle}
                          onChange={setList}
                          onMark={markRows}
                          onEdit={edit}
                          isTrash={isTrash}
                          onDelete={deleteRows}
                          menuItems={menuItems}
                          drag={isNarrow ? undefined : rowDrag}
                        />
                      )}
                    </section>
                  </div>
                  <Splitter
                    label={t("splitter.list")}
                    width={listWidth}
                    min={LIST.min}
                    max={Math.max(LIST.min, listMax)}
                    onChange={(width) => updateSettings({ listWidth: width })}
                  />
                  <main
                    data-pane=""
                    tabIndex={-1}
                    aria-label={t("reader.label")}
                    // A card on its way in must not make the page scroll.
                    className="@container/reader flex min-w-0 flex-1 flex-col overflow-y-clip pr-2.5 pb-2.5 -outline-offset-2"
                  >
                    <ReadingPane
                      row={list.active}
                      isLost={isLost}
                      resumed={list.read}
                      reading={memory.reading}
                      index={list.index}
                      count={list.chosen.size}
                      rowsAreConversations={rowsAreConversations}
                      conversations={conversations}
                      handle={readerHandle}
                      onMark={markMessages}
                      onMarkChosen={(mark, value) => markRows([...list.chosen], mark, value)}
                      onRemoveChosen={(removal) => removeChosen(removal)}
                      onRemoveMessage={removeMessage}
                      onEdit={edit}
                      onAnswer={answer}
                      onPrint={print}
                      unsubscribing={unsubscribing}
                      isJunk={isJunk}
                      isTrash={isTrash}
                      // What is in the box can be ahead of the results.
                      query={isSearching && list.query === search.text.trim() ? list.query : ""}
                    />
                  </main>
                </div>
                {notices}
              </div>
            </div>
            <UndoNotice undo={undo} onLeave={leaveNotices} />
            {isNarrow && (
              // Behind everything that moves the window, or it would do so through the drawer.
              <div data-folder-pane="" className="contents">
                <Drawer isOpen={isDrawerOpen} label={t("accounts.label")} onClose={() => closeDrawer()}>
                  {sidebar}
                </Drawer>
              </div>
            )}
          </>
        ) : accountList ? (
          <div data-welcome="" className="min-h-0 flex-1">
            <Welcome
              onAddAccount={() => setAdding(true)}
              onShowSettings={() => setSettingsOpen(true)}
              onShowShortcuts={() => setHelpOpen(true)}
              onAskUser={setUserQuestion}
              notices={notices}
            />
          </div>
        ) : (
          // Neither of them for a moment, instead of one that is not right.
          <TopBar />
        )}
      </div>
      {/* Windows takes the last one in the document for what is on top, so this comes before
          everything that can be opened from it. */}
      {settingsOpen && (
        <SettingsDialog
          behind={frame}
          onAddAccount={() => setAdding(true)}
          onManageAccount={setManagedId}
          onEditSignature={setSignatureId}
          templatesRequest={templatesRequest}
          onTemplate={setTemplateQuestion}
          onClose={() => {
            setSettingsOpen(false);
            setTemplatesRequest(0);
          }}
        />
      )}
      <LinkDialog onMail={composeLink} />
      {leaving.asked &&
        (leaving.asked.messageId === undefined ? (
          <OpenLink key={leaving.key} link={leaving.asked.link} onClose={closeLeaving} />
        ) : (
          <UnsubscribeDialog
            key={leaving.key}
            messageId={leaving.asked.messageId}
            sender={leaving.asked.sender}
            site={leaving.asked.link.target}
            onClose={closeLeaving}
          />
        ))}
      <QuitQuestion />
      <OldDraftsQuestion />
      {question?.kind === "move" && (
        <MoveDialog
          key={questionKey}
          accountId={question.accountId}
          currentId={sourceOf(question.accountId).currentId}
          onChoose={(folderId) => {
            const { targets, remover, arePromotions } = question;
            // They are in this folder already, among the promotions.
            if (arePromotions && allFolders().find(({ id }) => id === folderId)?.role === "inbox") {
              sort(false, targets, remover, { folderId });
            } else {
              moveTo(folderId, targets, remover);
            }
          }}
          onClose={done}
        />
      )}
      {question?.kind === "delete" && (
        <ConfirmDelete
          key={questionKey}
          messages={question.messages}
          onConfirm={() => {
            const action = actionDelete(question.targets, true);
            undo.offer(action);
            question.remover.track(action);
            run(action, () => question.remover.onRemoved({ isFinal: true }));
          }}
          onClose={done}
        />
      )}
      {folderQuestion && (
        <FolderDialog
          question={folderQuestion}
          onEmptied={({ id }) => {
            if (seenIn?.kind === "folder" && seenIn.id === id) {
              listHandle.current?.clear();
            }
          }}
          onMove={moveFolder}
          onClose={() => setFolderQuestion(null)}
        />
      )}
      {isAdding && <AddAccount onClose={() => setAdding(false)} />}
      {managed && (
        <AccountSettings
          key={managed.id}
          account={managed}
          onEditSignature={setSignatureId}
          onClose={() => setManagedId(null)}
        />
      )}
      {signing && (
        <SignatureDialog key={signing.id} account={signing} onClose={() => setSignatureId(null)} />
      )}
      {templateQuestion && (
        <TemplateDialog question={templateQuestion} onClose={() => setTemplateQuestion(null)} />
      )}
      {userQuestion?.kind === "sign-in" && <SignInDialog onClose={() => setUserQuestion(null)} />}
      {userQuestion?.kind === "delete" && (
        <DeleteUserDialog email={userQuestion.email} onClose={() => setUserQuestion(null)} />
      )}
      {helpOpen && <ShortcutHelp onClose={() => setHelpOpen(false)} />}
    </div>
  );
}
