// The left pane: accounts, their state and their folders. `place.ts` decides what is open, because
// this is not always shown.
import { useQuery } from "@tanstack/react-query";
import {
  Archive,
  CalendarClock,
  ChevronRight,
  Ellipsis,
  File,
  Folder,
  Inbox,
  Mails,
  Plus,
  RefreshCw,
  Send,
  ShieldAlert,
  SquarePen,
  Star,
  Tag,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import { Fragment, useCallback, useMemo, useRef, useState, type CSSProperties, type MouseEvent, type PointerEvent, type ReactNode } from "react";

import { isTroubled, statusText } from "@/account-status";
import { actionSyncNow, queryAccounts, queryFolders } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { FolderView } from "@/bindings/FolderView";
import type { Role } from "@/bindings/Role";
import bird from "@/assets/bird.png";
import { ImapHint, mayLackImap } from "@/components/account-form";
import { Fold } from "@/components/fold";
import type { FolderQuestion } from "@/components/folder-dialogs";
import { Menu, type MenuItem, type MenuPlace } from "@/components/menu";
import { Button } from "@/components/ui/button";
import type { UserQuestion } from "@/components/user-account";
import { UserCorner } from "@/components/user-corner";
import { DragArea } from "@/components/window-chrome";
import { dropName, folderTree, type DropPlace, type FolderNode, type Place } from "@/folders";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { useInboxes, usePromotions } from "@/place";
import { scheduledOf, useOutbox } from "@/outbox";
import { platform } from "@/platform";
import { keys } from "@/queries";
import { updateSettings, useSettings } from "@/settings";
import { composeKey } from "@/shortcuts";

const roleIcons: Record<Role, LucideIcon> = {
  inbox: Inbox,
  all: Mails,
  archive: Archive,
  drafts: File,
  flagged: Star,
  junk: ShieldAlert,
  sent: Send,
  trash: Trash2,
};

/** What the places look like while messages or a folder are dragged. */
export type DropState = {
  /** Whether it can be dropped there. */
  accepts: (place: DropPlace) => boolean;
  /** The `dropName` of the place that the pointer is on, if it accepts it. */
  over: string | null;
  /** Whether it is a folder, which comes from the pane itself. */
  isFolder: boolean;
  /** Whether the pointer is on a place that does not accept it. */
  isRefused: boolean;
  /** Accounts whose folders are shown although they are folded. */
  opened: ReadonlySet<number>;
};

/** It fills the element around it, which decides about the width. */
export function Sidebar({
  isInDrawer = false,
  place,
  onSelect,
  onCompose,
  onAddAccount,
  onManageAccount,
  onAskFolder,
  onShowSettings,
  onShowShortcuts,
  onAskUser,
  onPressFolder,
  drop = null,
}: {
  /** Then its top does not move the window. */
  isInDrawer?: boolean;
  place: Place | null;
  onSelect: (place: Place) => void;
  onCompose: () => void;
  onAddAccount: () => void;
  onManageAccount: (accountId: number) => void;
  onAskFolder: (question: FolderQuestion) => void;
  onShowSettings: () => void;
  onShowShortcuts: () => void;
  onAskUser: (question: UserQuestion) => void;
  /** The mouse was pressed on the folder with this `dropName`, which may become a drag. */
  onPressFolder?: (event: PointerEvent<HTMLElement>, name: string) => void;
  drop?: DropState | null;
}) {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  const hasAccounts = (accounts.data?.length ?? 0) > 0;
  const hasSeveral = (accounts.data?.length ?? 0) > 1;
  const { collapsedAccounts } = useSettings();
  const isOnlyFolded = !hasSeveral && accounts.data?.some(({ id }) => collapsedAccounts.includes(id));
  const selected = place?.kind === "folder" ? place.folder : null;
  const onSelectFolder = useCallback(
    (folder: FolderView) => onSelect({ kind: "folder", folder }),
    [onSelect],
  );
  const isInPromotions = place?.kind === "promotions";
  const promotions = usePromotions();
  // It stays while it is open, although the last one may have gone.
  const promotionsItem = (isInPromotions || promotions.messages > 0) && (
    <Promotions
      unread={promotions.unread}
      selected={isInPromotions}
      isFocusTarget={isInPromotions && (hasSeveral || !isOnlyFolded)}
      onSelect={() => onSelect(PROMOTIONS)}
      onAsk={onAskFolder}
      drop={drop}
    />
  );
  const isInScheduled = place?.kind === "scheduled";
  const scheduled = scheduledOf(useOutbox()).length;
  const Top = isInDrawer ? "div" : DragArea;
  return (
    <div className="flex h-full flex-col">
      <Top
        className={cn(
          "flex h-14 shrink-0 items-center gap-2.5 px-2.5 select-none",
          // On Macs, the buttons of the window come first.
          platform() === "macos" && "pl-20",
        )}
      >
        <img src={bird} alt="" width={25} height={21} draggable={false} className="h-5.25" />
        <span className="truncate font-semibold">Colimail</span>
      </Top>
      {hasAccounts && (
        <Button
          variant="ground"
          className="mb-3 h-10 w-full"
          title={`${t("compose.new")} (${composeKey()})`}
          aria-keyshortcuts="C"
          onClick={onCompose}
        >
          <SquarePen aria-hidden />
          <span className="truncate">{t("compose.new")}</span>
        </Button>
      )}
      <nav
        aria-label={t("accounts.label")}
        className={cn(
          "relative min-h-0 flex-1 overflow-y-auto",
          drop?.isFolder && (drop.isRefused ? "cursor-not-allowed" : "cursor-grabbing"),
        )}
        onPointerDown={(event) => {
          const target = event.target as Element;
          const name = target.closest<HTMLElement>("[data-fold-row]")?.dataset.drop;
          // The button for the menu only knows clicks.
          if (name && !target.closest("[aria-haspopup]")) {
            onPressFolder?.(event, name);
          }
        }}
      >
        {accounts.isError && (
          <p role="alert" className="px-3 text-destructive">
            {t("accounts.loadFailed")}
          </p>
        )}
        {accounts.data && hasSeveral && (
          <AllInboxes
            accounts={accounts.data}
            selected={place?.kind === "inboxes"}
            onSelect={() => onSelect({ kind: "inboxes" })}
            onAsk={onAskFolder}
            drop={drop}
          />
        )}
        {accounts.data && hasSeveral && promotionsItem}
        {/* They can be of any account. This also stays while it is open. */}
        {hasAccounts && (isInScheduled || scheduled > 0) && (
          <Item
            icon={CalendarClock}
            selected={isInScheduled}
            count={scheduled}
            drop={dropLook(drop, SCHEDULED)}
            onClick={() => onSelect(SCHEDULED)}
          >
            {t("scheduled.name")}
          </Item>
        )}
        {accounts.data?.map((account) => (
          <AccountSection
            key={account.id}
            account={account}
            selected={selected}
            onSelectFolder={onSelectFolder}
            onManage={() => onManageAccount(account.id)}
            onAsk={onAskFolder}
            drop={drop}
            promotions={!hasSeveral && promotionsItem}
            holdsPromotions={!hasSeveral && isInPromotions}
          />
        ))}
        <Button
          variant="ghost"
          className="mt-2 w-full justify-start px-3 -outline-offset-2"
          onClick={onAddAccount}
        >
          <Plus aria-hidden />
          <span className="truncate">{t("add.title")}</span>
        </Button>
      </nav>
      <div className="shrink-0 pt-2">
        <UserCorner
          onShowSettings={onShowSettings}
          onShowShortcuts={onShowShortcuts}
          onAskUser={onAskUser}
        />
      </div>
    </div>
  );
}

const ALL_INBOXES = { kind: "inboxes" } as const satisfies Place;
const PROMOTIONS = { kind: "promotions" } as const satisfies Place;
const SCHEDULED: Place = { kind: "scheduled" };

/** Whether a place accepts what is dragged, or is even under the pointer. Nothing without a drag. */
type DropLook = "over" | "accepts" | "refuses" | undefined;
const dropLook = (drop: DropState | null, place: DropPlace): DropLook =>
  drop
    ? drop.over === dropName(place)
      ? "over"
      : drop.accepts(place)
        ? "accepts"
        : "refuses"
    : undefined;

const DROP_LOOKS =
  "data-[drop-look=over]:bg-selected data-[drop-look=over]:outline-2 data-[drop-look=over]:outline-ring data-[drop-look=refuses]:*:opacity-45";

/** The inboxes of all accounts as one. */
function AllInboxes({
  accounts,
  selected,
  onSelect,
  onAsk,
  drop,
}: {
  accounts: readonly AccountView[];
  selected: boolean;
  onSelect: () => void;
  onAsk: (question: FolderQuestion) => void;
  drop: DropState | null;
}) {
  const { t } = useI18n();
  const unread = useInboxes(accounts).reduce((sum, inbox) => sum + inbox.unread, 0);
  const name = t("accounts.allInboxes");
  const readAll: MenuItem = {
    label: t("folder.readAll"),
    isDisabled: unread === 0,
    onChoose: () => onAsk({ kind: "read", place: ALL_INBOXES }),
  };
  return (
    <div data-drop={dropName(ALL_INBOXES)}>
      <WithActions name={name} actions={[readAll]}>
        <Item
          icon={Inbox}
          selected={selected}
          unread={unread}
          drop={dropLook(drop, ALL_INBOXES)}
          onClick={onSelect}
        >
          {name}
        </Item>
      </WithActions>
    </div>
  );
}

/** The promotions of all accounts. There is only one, wherever that is. */
function Promotions({
  unread,
  selected,
  isFocusTarget,
  onSelect,
  onAsk,
  drop,
}: {
  unread: number;
  selected: boolean;
  isFocusTarget: boolean;
  onSelect: () => void;
  onAsk: (question: FolderQuestion) => void;
  drop: DropState | null;
}) {
  const { t } = useI18n();
  const name = t("promotions.name");
  const readAll: MenuItem = {
    label: t("folder.readAll"),
    isDisabled: unread === 0,
    onChoose: () => onAsk({ kind: "read", place: PROMOTIONS }),
  };
  return (
    <div data-drop={dropName(PROMOTIONS)}>
      <WithActions name={name} actions={[readAll]}>
        <Item
          icon={Tag}
          selected={selected}
          unread={unread}
          isQuiet
          isFocusTarget={isFocusTarget}
          drop={dropLook(drop, PROMOTIONS)}
          onClick={onSelect}
        >
          {name}
        </Item>
      </WithActions>
    </div>
  );
}

function AccountSection({
  account,
  selected,
  onSelectFolder,
  onManage,
  onAsk,
  drop,
  promotions,
  holdsPromotions,
}: {
  account: AccountView;
  /** The folder that is open, which can belong to another account. */
  selected: FolderView | null;
  onSelectFolder: (folder: FolderView) => void;
  onManage: () => void;
  onAsk: (question: FolderQuestion) => void;
  drop: DropState | null;
  /** What is shown below the inbox, if these are the only folders. */
  promotions: ReactNode;
  /** Whether that is open. */
  holdsPromotions: boolean;
}) {
  const { t, locale } = useI18n();
  const { collapsedAccounts } = useSettings();
  const isFolded = collapsedAccounts.includes(account.id) && !drop?.opened.has(account.id);
  const folders = useQuery({
    queryKey: keys.folders(account.id),
    queryFn: () => queryFolders(account.id),
  });
  const tree = useMemo(() => folderTree(folders.data ?? [], locale), [folders.data, locale]);
  const { email } = account;
  const { state } = account.status;
  const troubled = isTroubled(account);
  const status = statusText(t, account);
  const id = `account-${account.id}`;
  const actions: MenuItem[] = [
    { label: t("account.settings"), name: t("accounts.manage", { email }), onChoose: onManage },
  ];
  // Before the first sync, nothing is known about the folders of the server.
  if (tree.length > 0) {
    actions.unshift({
      label: t("folder.create"),
      name: t("folder.createFor", { email }),
      onChoose: () => onAsk({ kind: "create", accountId: account.id, parent: null }),
    });
  }
  return (
    // A layer of its own, so that the accounts below are only moved while one of them folds, and
    // not painted again for every frame.
    <section aria-labelledby={`${id}-name`} className="relative mt-2 will-change-transform contain-layout contain-paint">
      <AccountHeading
        account={account}
        id={id}
        isFolded={isFolded}
        // Otherwise nothing would show where the open folder is.
        holdsSelected={isFolded && (holdsPromotions || selected?.accountId === account.id)}
        unread={
          isFolded ? (folders.data?.find(({ role }) => role === "inbox")?.unread ?? 0) : 0
        }
        actions={actions}
        drop={drop}
      />
      <p
        id={`${id}-status`}
        className={
          troubled ? "mr-3 mb-1 ml-8.5 line-clamp-2 text-xs text-destructive" : "sr-only"
        }
        title={troubled ? status : undefined}
      >
        {status}
      </p>
      {mayLackImap(account) && <ImapHint className="mx-3 mb-2 p-3 text-xs" />}
      {state === "login_required" && (
        <Button variant="outline" size="sm" className="mb-1 ml-8.5" onClick={onManage}>
          {t("accounts.signInAgain")}
        </Button>
      )}
      {folders.isError && (
        <p role="alert" className="mr-3 ml-8.5 text-xs text-destructive">
          {t("folders.loadFailed")}
        </p>
      )}
      <Fold id={`${id}-folders`} isFolded={isFolded}>
        <FolderList
          nodes={tree}
          depth={0}
          // The heading stands for it while it is folded.
          folderId={selected?.id ?? null}
          isFolded={isFolded}
          onSelect={onSelectFolder}
          onAsk={onAsk}
          drop={drop}
          belowInbox={promotions}
        />
      </Fold>
    </section>
  );
}

/** The address, which is different for every account. The name need not be. */
function AccountHeading({
  account: { id: accountId, email, status },
  id,
  isFolded,
  holdsSelected,
  unread,
  actions,
  drop,
}: {
  account: AccountView;
  id: string;
  isFolded: boolean;
  holdsSelected: boolean;
  unread: number;
  actions: readonly MenuItem[];
  drop: DropState | null;
}) {
  const { t } = useI18n();
  // It takes a folder out of all others.
  const top = drop?.isFolder ? ({ kind: "top", accountId } as const) : null;
  const { collapsedAccounts } = useSettings();
  const { menu, onContextMenu, openBelow, close } = useMenu();
  const isSyncing = status.state === "syncing";
  const syncNow = t("accounts.syncNow", { email });
  const more = t("folder.actions", { name: email });
  const toggle = () =>
    updateSettings({
      collapsedAccounts: isFolded
        ? collapsedAccounts.filter((other) => other !== accountId)
        : [...collapsedAccounts, accountId],
    });
  return (
    <div
      data-drop={top ? dropName(top) : undefined}
      className="group/account relative"
      onContextMenu={onContextMenu}
    >
      <h2>
        <button
          type="button"
          aria-expanded={!isFolded}
          aria-controls={`${id}-folders`}
          aria-describedby={`${id}-status`}
          aria-current={holdsSelected ? "true" : undefined}
          data-pane-focus={holdsSelected ? "" : undefined}
          data-account-id={accountId}
          data-drop-look={top ? dropLook(drop, top) : undefined}
          title={email}
          className={cn(
            DROP_LOOKS,
            "flex h-8.5 w-full items-center gap-2 rounded-full px-3 text-left text-xs -outline-offset-2 select-none",
            // Room for the two buttons.
            "group-hover/account:pr-17 group-has-focus-visible/account:pr-17 group-has-[[aria-haspopup][aria-expanded=true]]/account:pr-17",
            holdsSelected ? "bg-selected font-semibold" : "text-muted-foreground hover:bg-accent",
          )}
          onClick={toggle}
        >
          <ChevronRight
            aria-hidden
            className={cn(
              "size-3.5 shrink-0 text-muted-foreground transition-[rotate] duration-200 motion-reduce:transition-none",
              !isFolded && "rotate-90",
            )}
          />
          <span id={`${id}-name`} className="min-w-0 flex-1 truncate">
            {email}
          </span>
          {unread > 0 && <span className="sr-only">{t("folders.unread", { count: unread })}</span>}
          {/* The buttons take its place. */}
          <span
            aria-hidden
            className="flex shrink-0 items-center gap-1.5 group-hover/account:hidden group-has-focus-visible/account:hidden group-has-[[aria-haspopup][aria-expanded=true]]/account:hidden"
          >
            {isSyncing && (
              <RefreshCw className="size-3 text-muted-foreground motion-safe:animate-spin" />
            )}
            {unread > 0 && <Count count={unread} />}
          </span>
        </button>
      </h2>
      <div className="absolute top-0.5 right-0.5 flex opacity-0 group-hover/account:opacity-100 group-has-focus-visible/account:opacity-100 group-has-[[aria-haspopup][aria-expanded=true]]/account:opacity-100">
        <Button
          variant="ghost"
          size="icon-sm"
          className="-outline-offset-2 hover:bg-selected"
          aria-label={syncNow}
          title={syncNow}
          onClick={() => void actionSyncNow(accountId).catch(() => {})}
        >
          <RefreshCw className={cn(isSyncing && "motion-safe:animate-spin")} />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          className="-outline-offset-2 hover:bg-selected"
          aria-label={more}
          aria-haspopup="menu"
          aria-expanded={menu !== null}
          title={more}
          onClick={openBelow}
        >
          <Ellipsis />
        </Button>
      </div>
      {menu && <Menu label={more} items={actions} place={menu} onClose={close} />}
    </div>
  );
}

function FolderList({
  nodes,
  depth,
  folderId,
  isFolded,
  onSelect,
  onAsk,
  drop,
  belowInbox,
}: {
  nodes: FolderNode[];
  depth: number;
  folderId: number | null;
  isFolded: boolean;
  onSelect: (folder: FolderView) => void;
  onAsk: (question: FolderQuestion) => void;
  drop: DropState | null;
  belowInbox?: ReactNode;
}) {
  if (nodes.length === 0) {
    return null;
  }
  return (
    <ul>
      {nodes.map((node) => (
        <Fragment key={node.key}>
          <li className="pt-px">
            {/* `Fold` moves these. They hide each other, so the background is not see-through. */}
            <div
              data-fold-row=""
              // A level without a folder has no name, and takes nothing.
              data-drop={node.folder ? dropName({ kind: "folder", folder: node.folder }) : ""}
              className="relative bg-ground"
            >
              <FolderItem
                node={node}
                depth={depth}
                folderId={folderId}
                isFolded={isFolded}
                onSelect={onSelect}
                onAsk={onAsk}
                drop={drop}
              />
            </div>
            <FolderList
              nodes={node.children}
              depth={depth + 1}
              folderId={folderId}
              isFolded={isFolded}
              onSelect={onSelect}
              onAsk={onAsk}
              drop={drop}
            />
          </li>
          {belowInbox && node.folder?.role === "inbox" && (
            <li className="pt-px">
              <div data-fold-row="" className="relative bg-ground">
                {belowInbox}
              </div>
            </li>
          )}
        </Fragment>
      ))}
    </ul>
  );
}

function FolderItem({
  node,
  depth,
  folderId,
  isFolded,
  onSelect,
  onAsk,
  drop,
}: {
  node: FolderNode;
  depth: number;
  folderId: number | null;
  isFolded: boolean;
  onSelect: (folder: FolderView) => void;
  onAsk: (question: FolderQuestion) => void;
  drop: DropState | null;
}) {
  const { t } = useI18n();
  const folder = node.folder;
  const role = folder?.role ?? null;
  const name = role ? t(`role.${role}`) : node.name;
  const Icon = role ? roleIcons[role] : Folder;
  // Indentation by depth, with a limit so that the names have room. React sets it through the DOM,
  // which the CSP allows.
  const indent = { paddingLeft: `min(${12 + depth * 22}px, 50%)` };
  const actions: MenuItem[] = [];
  if (folder?.selectable) {
    actions.push({
      label: t("folder.readAll"),
      isDisabled: folder.unread === 0,
      onChoose: () => onAsk({ kind: "read", place: { kind: "folder", folder } }),
    });
    if (role === "trash" || role === "junk") {
      actions.push({
        label: t("folder.empty"),
        isDisabled: folder.messages === 0,
        onChoose: () => onAsk({ kind: "empty", folder }),
      });
    }
  }
  // What follows is about the folder itself.
  const startsGroup = actions.length > 0;
  if (folder?.canContain) {
    const { accountId } = folder;
    actions.push({
      label: t("folder.createInside"),
      startsGroup,
      onChoose: () => onAsk({ kind: "create", accountId, parent: folder }),
    });
  }
  if (folder?.canChange) {
    actions.push(
      {
        label: t("folder.rename"),
        startsGroup: startsGroup && !folder.canContain,
        onChoose: () => onAsk({ kind: "rename", folder }),
      },
      { label: t("folder.move"), onChoose: () => onAsk({ kind: "move", folder }) },
      { label: t("folder.delete"), onChoose: () => onAsk({ kind: "delete", folder }) },
    );
  }
  if (!folder?.selectable) {
    return (
      <WithActions name={name} actions={actions}>
        <div
          data-drop-look={folder ? dropLook(drop, { kind: "folder", folder }) : drop ? "refuses" : undefined}
          className={cn(
            "flex h-8 items-center gap-2.5 rounded-full pr-3 text-muted-foreground -outline-offset-2 select-none",
            DROP_LOOKS,
          )}
          style={indent}
        >
          <Icon aria-hidden className="size-4 shrink-0" />
          <span className="truncate">{name}</span>
        </div>
      </WithActions>
    );
  }
  const selected = folder.id === folderId;
  // Counting unread messages in the trash or junk folder helps nobody.
  const unread = role === "trash" || role === "junk" ? 0 : folder.unread;
  return (
    <WithActions name={name} actions={actions}>
      <Item
        icon={Icon}
        title={folder.name}
        selected={selected}
        unread={unread}
        style={indent}
        folder={folder}
        drop={dropLook(drop, { kind: "folder", folder })}
        isFocusTarget={selected && !isFolded}
        onClick={() => onSelect(folder)}
      >
        {name}
      </Item>
    </WithActions>
  );
}

/** Where the menu of something is open, if it is. */
function useMenu() {
  const [menu, setMenu] = useState<MenuPlace | null>(null);
  const below = (element: Element) => {
    const { left, bottom } = element.getBoundingClientRect();
    return { x: left, y: bottom };
  };
  return {
    menu,
    onContextMenu: (event: MouseEvent) => {
      event.preventDefault();
      // The key for this menu has no position in some browsers.
      const isMouse = event.clientX !== 0 || event.clientY !== 0;
      setMenu(isMouse ? { x: event.clientX, y: event.clientY } : below(event.currentTarget));
    },
    openBelow: (event: MouseEvent) => setMenu(below(event.currentTarget)),
    close: () => setMenu(null),
  };
}

/**
 * Adds a menu to a folder: with a button that appears with the mouse or the focus, or by a
 * right click.
 */
function WithActions({
  name,
  actions,
  children,
}: {
  name: string;
  actions: readonly MenuItem[];
  children: ReactNode;
}) {
  const { t } = useI18n();
  const { menu, onContextMenu, openBelow, close } = useMenu();
  const row = useRef<HTMLDivElement>(null);
  if (actions.length === 0) {
    return children;
  }
  const label = t("folder.actions", { name });
  /**
   * On macOS, a click gives the focus to the whole pane instead of the button. The menu and the
   * dialogs that it opens return the focus to what had it before.
   */
  const takeFocus = () => {
    if (!row.current?.contains(document.activeElement)) {
      row.current?.querySelector("button")?.focus({ preventScroll: true });
    }
  };
  return (
    <div
      ref={row}
      className="group/folder relative"
      onContextMenu={(event) => {
        takeFocus();
        onContextMenu(event);
      }}
    >
      {children}
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={menu !== null}
        title={label}
        className="absolute top-0.5 right-0.5 size-7 -outline-offset-2 opacity-0 group-hover/folder:opacity-100 focus-visible:opacity-100 aria-expanded:opacity-100"
        onClick={(event) => {
          takeFocus();
          openBelow(event);
        }}
      >
        <Ellipsis />
      </Button>
      {menu && <Menu label={label} items={actions} place={menu} onClose={close} />}
    </div>
  );
}

function Item({
  icon: Icon,
  title,
  selected,
  unread = 0,
  count = 0,
  style,
  folder,
  isQuiet = false,
  isFocusTarget = selected,
  drop,
  onClick,
  children,
}: {
  icon: LucideIcon;
  title?: string;
  selected: boolean;
  unread?: number;
  /** How many there are, where nothing can be unread. */
  count?: number;
  style?: CSSProperties;
  /** What it opens, unless that is several. */
  folder?: FolderView;
  /** Whether what is unread there matters less. */
  isQuiet?: boolean;
  /** Whether the pane gives the focus to it. */
  isFocusTarget?: boolean;
  drop: DropLook;
  onClick: () => void;
  children: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <button
      type="button"
      aria-current={selected ? "page" : undefined}
      data-drop-look={drop}
      data-pane-focus={isFocusTarget ? "" : undefined}
      data-account-id={folder?.accountId}
      data-folder-id={folder?.id}
      data-folder-role={folder?.role ?? undefined}
      data-promotions={isQuiet ? "" : undefined}
      title={title}
      className={cn(
        // Otherwise a right click selects the name on macOS.
        "flex h-8 w-full items-center gap-2.5 rounded-full px-3 text-left -outline-offset-2 select-none",
        selected ? "bg-selected font-semibold" : "hover:bg-accent",
        DROP_LOOKS,
      )}
      style={style}
      onClick={onClick}
    >
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {unread > 0 && (
        // The button for the menu takes its place while it is visible.
        <span className="group-hover/folder:opacity-0 group-has-aria-expanded/folder:opacity-0 group-has-[[aria-haspopup]:focus-visible]/folder:opacity-0">
          <Count count={unread} isQuiet={isQuiet} />
          <span className="sr-only">{t("folders.unread", { count: unread })}</span>
        </span>
      )}
      {count > 0 && <span className="text-xs text-muted-foreground tabular-nums">{count}</span>}
    </button>
  );
}

function Count({ count, isQuiet = false }: { count: number; isQuiet?: boolean }) {
  return (
    <span
      aria-hidden
      className={cn(
        "text-xs tabular-nums",
        isQuiet ? "text-muted-foreground" : "font-semibold text-foreground",
      )}
    >
      {count}
    </span>
  );
}
