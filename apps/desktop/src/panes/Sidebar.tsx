// The left pane: accounts, their state and their folders.
import { useQueries, useQuery } from "@tanstack/react-query";
import {
  AlertCircle,
  Archive,
  Ellipsis,
  File,
  Folder,
  FolderPlus,
  Inbox,
  Mails,
  Plus,
  RefreshCw,
  Send,
  Settings,
  ShieldAlert,
  SquarePen,
  Star,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useState,
  type CSSProperties,
  type ReactNode,
} from "react";

import { actionSyncNow, queryAccounts, queryFolders } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { FolderView } from "@/bindings/FolderView";
import type { Role } from "@/bindings/Role";
import { ImapHint, mayLackImap } from "@/components/account-form";
import { FolderDialog, type FolderQuestion } from "@/components/folder-dialogs";
import { Menu, type MenuItem, type MenuPlace } from "@/components/menu";
import { Button } from "@/components/ui/button";
import { firstFolder, folderTree, type FolderNode, type Place } from "@/folders";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";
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

export function Sidebar({
  place,
  onSelect,
  onCompose,
  onAddAccount,
  onManageAccount,
}: {
  place: Place | null;
  onSelect: (place: Place) => void;
  onCompose: () => void;
  onAddAccount: () => void;
  onManageAccount: (accountId: number) => void;
}) {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  const hasAccounts = (accounts.data?.length ?? 0) > 0;
  const hasSeveral = (accounts.data?.length ?? 0) > 1;
  useEffect(() => {
    if (place === null && hasSeveral) {
      onSelect({ kind: "inboxes" });
    }
  }, [place, hasSeveral, onSelect]);
  const selected = place?.kind === "folder" ? place.folder : null;
  const [question, setQuestion] = useState<FolderQuestion | null>(null);
  const onSelectFolder = useCallback(
    (folder: FolderView) => onSelect({ kind: "folder", folder }),
    [onSelect],
  );
  return (
    <nav aria-label={t("accounts.label")} className="relative flex-1 overflow-y-auto px-2 py-2">
      {hasAccounts && (
        <Button
          variant="ground"
          className="mb-2 h-10 w-full"
          title={`${t("compose.new")} (${composeKey()})`}
          aria-keyshortcuts="C"
          onClick={onCompose}
        >
          <SquarePen aria-hidden />
          {t("compose.new")}
        </Button>
      )}
      {accounts.isError && (
        <p role="alert" className="px-2 text-destructive">
          {t("accounts.loadFailed")}
        </p>
      )}
      {accounts.data?.length === 0 && (
        <p className="px-2 pb-2 text-muted-foreground">{t("accounts.empty")}</p>
      )}
      {accounts.data && hasSeveral && (
        <AllInboxes
          accounts={accounts.data}
          selected={place?.kind === "inboxes"}
          onSelect={() => onSelect({ kind: "inboxes" })}
        />
      )}
      {accounts.data?.map((account) => (
        <AccountSection
          key={account.id}
          account={account}
          selected={selected}
          // The only account opens its inbox when nothing is chosen yet.
          openFirst={place === null && !hasSeveral}
          onSelectFolder={onSelectFolder}
          onManage={() => onManageAccount(account.id)}
          onAsk={setQuestion}
        />
      ))}
      <Button
        variant={accounts.data?.length === 0 ? "ground" : "ghost"}
        className="w-full justify-start"
        onClick={onAddAccount}
      >
        <Plus aria-hidden />
        {t("add.title")}
      </Button>
      {question && <FolderDialog question={question} onClose={() => setQuestion(null)} />}
    </nav>
  );
}

/** The inboxes of all accounts as one. */
function AllInboxes({
  accounts,
  selected,
  onSelect,
}: {
  accounts: readonly AccountView[];
  selected: boolean;
  onSelect: () => void;
}) {
  const { t } = useI18n();
  // The same queries as those of the accounts below.
  const folders = useQueries({
    queries: accounts.map(({ id }) => ({
      queryKey: keys.folders(id),
      queryFn: () => queryFolders(id),
    })),
  });
  const inboxes = folders.flatMap(({ data }) => data ?? []).filter((item) => item.role === "inbox");
  return (
    <div className="mb-3">
      <Item
        icon={Inbox}
        selected={selected}
        unread={inboxes.reduce((sum, inbox) => sum + inbox.unread, 0)}
        onClick={onSelect}
      >
        {t("accounts.allInboxes")}
      </Item>
    </div>
  );
}

function AccountSection({
  account,
  selected,
  openFirst,
  onSelectFolder,
  onManage,
  onAsk,
}: {
  account: AccountView;
  /** The folder that is open, which can belong to another account. */
  selected: FolderView | null;
  openFirst: boolean;
  onSelectFolder: (folder: FolderView) => void;
  onManage: () => void;
  onAsk: (question: FolderQuestion) => void;
}) {
  const { t, locale } = useI18n();
  const folders = useQuery({
    queryKey: keys.folders(account.id),
    queryFn: () => queryFolders(account.id),
  });
  const tree = useMemo(() => folderTree(folders.data ?? [], locale), [folders.data, locale]);
  useEffect(() => {
    const first = openFirst ? firstFolder(tree) : undefined;
    if (first) {
      onSelectFolder(first);
    }
  }, [openFirst, tree, onSelectFolder]);
  // A folder that is gone cannot stay open.
  const isGone =
    selected?.accountId === account.id &&
    folders.data !== undefined &&
    !folders.data.some((folder) => folder.id === selected.id && folder.selectable);
  useEffect(() => {
    const first = isGone ? firstFolder(tree) : undefined;
    if (first) {
      onSelectFolder(first);
    }
  }, [isGone, tree, onSelectFolder]);

  const { state, code } = account.status;
  const troubled = state === "retrying" || state === "login_required" || state === "failed";
  const headingId = `account-${account.id}`;
  return (
    <section aria-labelledby={headingId} className="mb-3">
      <div className="group flex items-center gap-1 px-2 py-1">
        <div className="min-w-0 flex-1">
          <h2 id={headingId} className="truncate text-xs font-semibold" title={account.email}>
            {account.displayName ?? account.email}
          </h2>
          <p
            className={cn(
              "flex items-center gap-1 truncate text-xs",
              troubled ? "text-destructive" : "text-muted-foreground",
            )}
            title={code ? errorMessage(t, code) : undefined}
          >
            {troubled && <AlertCircle aria-hidden className="size-3 shrink-0" />}
            <span>{t(`state.${state}`)}</span>
            {code && <span className="truncate">· {errorMessage(t, code)}</span>}
          </p>
        </div>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("accounts.syncNow", { email: account.email })}
          title={t("accounts.syncNow", { email: account.email })}
          onClick={() => void actionSyncNow(account.id).catch(() => {})}
        >
          <RefreshCw className={cn(state === "syncing" && "animate-spin")} />
        </Button>
        {/* Before the first sync, nothing is known about the folders of the server. */}
        {tree.length > 0 && (
          <Button
            variant="ghost"
            size="icon-sm"
            aria-label={t("folder.createFor", { email: account.email })}
            title={t("folder.createFor", { email: account.email })}
            onClick={() => onAsk({ kind: "create", accountId: account.id, parent: null })}
          >
            <FolderPlus />
          </Button>
        )}
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("accounts.manage", { email: account.email })}
          title={t("accounts.manage", { email: account.email })}
          onClick={onManage}
        >
          <Settings />
        </Button>
      </div>
      {mayLackImap(account) && <ImapHint className="mx-2 mb-2 p-2 text-xs" />}
      {state === "login_required" && (
        <Button variant="outline" size="sm" className="mx-2 mb-1" onClick={onManage}>
          {t("accounts.signInAgain")}
        </Button>
      )}
      {folders.isError && (
        <p role="alert" className="px-2 text-xs text-destructive">
          {t("folders.loadFailed")}
        </p>
      )}
      <FolderList
        nodes={tree}
        depth={0}
        folderId={selected?.id ?? null}
        onSelect={onSelectFolder}
        onAsk={onAsk}
      />
    </section>
  );
}

function FolderList({
  nodes,
  depth,
  folderId,
  onSelect,
  onAsk,
}: {
  nodes: FolderNode[];
  depth: number;
  folderId: number | null;
  onSelect: (folder: FolderView) => void;
  onAsk: (question: FolderQuestion) => void;
}) {
  if (nodes.length === 0) {
    return null;
  }
  return (
    <ul>
      {nodes.map((node) => (
        <li key={node.key}>
          <FolderItem
            node={node}
            depth={depth}
            folderId={folderId}
            onSelect={onSelect}
            onAsk={onAsk}
          />
          <FolderList
            nodes={node.children}
            depth={depth + 1}
            folderId={folderId}
            onSelect={onSelect}
            onAsk={onAsk}
          />
        </li>
      ))}
    </ul>
  );
}

function FolderItem({
  node,
  depth,
  folderId,
  onSelect,
  onAsk,
}: {
  node: FolderNode;
  depth: number;
  folderId: number | null;
  onSelect: (folder: FolderView) => void;
  onAsk: (question: FolderQuestion) => void;
}) {
  const { t } = useI18n();
  const folder = node.folder;
  const role = folder?.role ?? null;
  const name = role ? t(`role.${role}`) : node.name;
  const Icon = role ? roleIcons[role] : Folder;
  // Indentation by depth, which has no fixed limit. React sets it through the DOM, which the
  // style-src of the CSP allows.
  const indent = { paddingLeft: `${0.5 + depth * 0.875}rem` };
  const actions: MenuItem[] = [];
  if (folder?.canContain) {
    const { accountId } = folder;
    actions.push({
      label: t("folder.createInside"),
      onChoose: () => onAsk({ kind: "create", accountId, parent: folder }),
    });
  }
  if (folder?.canChange) {
    actions.push(
      { label: t("folder.rename"), onChoose: () => onAsk({ kind: "rename", folder }) },
      { label: t("folder.delete"), onChoose: () => onAsk({ kind: "delete", folder }) },
    );
  }
  if (!folder?.selectable) {
    return (
      <WithActions name={name} actions={actions}>
        <div className="flex h-7 items-center gap-2 pr-2 text-muted-foreground" style={indent}>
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
        onClick={() => onSelect(folder)}
      >
        {name}
      </Item>
    </WithActions>
  );
}

/**
 * Adds a menu to a folder: with a button that appears with the mouse or the focus, or by a right
 * click.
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
  const [menu, setMenu] = useState<MenuPlace | null>(null);
  if (actions.length === 0) {
    return children;
  }
  const label = t("folder.actions", { name });
  return (
    <div
      className="group/folder relative"
      onContextMenu={(event) => {
        event.preventDefault();
        // The key for this menu has no position in some browsers.
        const { left, bottom } = event.currentTarget.getBoundingClientRect();
        const isMouse = event.clientX !== 0 || event.clientY !== 0;
        setMenu(isMouse ? { x: event.clientX, y: event.clientY } : { x: left, y: bottom });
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
        className="absolute top-0 right-0 size-7 -outline-offset-2 opacity-0 group-hover/folder:opacity-100 focus-visible:opacity-100 aria-expanded:opacity-100"
        onClick={(event) => {
          const { left, bottom } = event.currentTarget.getBoundingClientRect();
          setMenu({ x: left, y: bottom });
        }}
      >
        <Ellipsis />
      </Button>
      {menu && (
        <Menu label={label} items={actions} place={menu} onClose={() => setMenu(null)} />
      )}
    </div>
  );
}

function Item({
  icon: Icon,
  title,
  selected,
  unread,
  style,
  onClick,
  children,
}: {
  icon: LucideIcon;
  title?: string;
  selected: boolean;
  unread: number;
  style?: CSSProperties;
  onClick: () => void;
  children: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <button
      type="button"
      aria-current={selected ? "page" : undefined}
      data-pane-focus={selected ? "" : undefined}
      title={title}
      className={cn(
        "flex h-7 w-full items-center gap-2 rounded-full pr-3 pl-2 text-left -outline-offset-2",
        selected ? "bg-selected font-semibold" : "hover:bg-accent",
      )}
      style={style}
      onClick={onClick}
    >
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {unread > 0 && (
        // The button for the menu takes its place while it is visible.
        <span className="text-xs font-semibold tabular-nums group-hover/folder:opacity-0 group-has-aria-expanded/folder:opacity-0 group-has-[[aria-haspopup]:focus-visible]/folder:opacity-0">
          <span aria-hidden>{unread}</span>
          <span className="sr-only">{t("folders.unread", { count: unread })}</span>
        </span>
      )}
    </button>
  );
}
