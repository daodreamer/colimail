// The left pane: accounts, their state and their folders.
import { useQueries, useQuery } from "@tanstack/react-query";
import {
  AlertCircle,
  Archive,
  File,
  Folder,
  Inbox,
  Mails,
  Plus,
  RefreshCw,
  Send,
  Settings,
  ShieldAlert,
  Star,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import { useCallback, useEffect, useMemo, type CSSProperties, type ReactNode } from "react";

import { actionSyncNow, queryAccounts, queryFolders } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { FolderView } from "@/bindings/FolderView";
import type { Role } from "@/bindings/Role";
import { ImapHint, mayLackImap } from "@/components/account-form";
import { Button } from "@/components/ui/button";
import { firstFolder, folderTree, type FolderNode, type Place } from "@/folders";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";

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
  onAddAccount,
  onManageAccount,
}: {
  place: Place | null;
  onSelect: (place: Place) => void;
  onAddAccount: () => void;
  onManageAccount: (accountId: number) => void;
}) {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  const hasSeveral = (accounts.data?.length ?? 0) > 1;
  useEffect(() => {
    if (place === null && hasSeveral) {
      onSelect({ kind: "inboxes" });
    }
  }, [place, hasSeveral, onSelect]);
  const folderId = place?.kind === "folder" ? place.folder.id : null;
  const onSelectFolder = useCallback(
    (folder: FolderView) => onSelect({ kind: "folder", folder }),
    [onSelect],
  );
  return (
    <nav aria-label={t("accounts.label")} className="relative flex-1 overflow-y-auto px-2 py-2">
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
          folderId={folderId}
          // The only account opens its inbox when nothing is chosen yet.
          openFirst={place === null && !hasSeveral}
          onSelectFolder={onSelectFolder}
          onManage={() => onManageAccount(account.id)}
        />
      ))}
      <Button
        variant={accounts.data?.length === 0 ? "default" : "ghost"}
        className="w-full justify-start px-2"
        onClick={onAddAccount}
      >
        <Plus aria-hidden />
        {t("add.title")}
      </Button>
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
  folderId,
  openFirst,
  onSelectFolder,
  onManage,
}: {
  account: AccountView;
  folderId: number | null;
  openFirst: boolean;
  onSelectFolder: (folder: FolderView) => void;
  onManage: () => void;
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
          size="icon"
          aria-label={t("accounts.syncNow", { email: account.email })}
          title={t("accounts.syncNow", { email: account.email })}
          onClick={() => void actionSyncNow(account.id).catch(() => {})}
        >
          <RefreshCw className={cn(state === "syncing" && "animate-spin")} />
        </Button>
        <Button
          variant="ghost"
          size="icon"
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
      <FolderList nodes={tree} depth={0} folderId={folderId} onSelect={onSelectFolder} />
    </section>
  );
}

function FolderList({
  nodes,
  depth,
  folderId,
  onSelect,
}: {
  nodes: FolderNode[];
  depth: number;
  folderId: number | null;
  onSelect: (folder: FolderView) => void;
}) {
  if (nodes.length === 0) {
    return null;
  }
  return (
    <ul>
      {nodes.map((node) => (
        <li key={node.key}>
          <FolderItem node={node} depth={depth} folderId={folderId} onSelect={onSelect} />
          <FolderList
            nodes={node.children}
            depth={depth + 1}
            folderId={folderId}
            onSelect={onSelect}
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
}: {
  node: FolderNode;
  depth: number;
  folderId: number | null;
  onSelect: (folder: FolderView) => void;
}) {
  const { t } = useI18n();
  const folder = node.folder;
  const role = folder?.role ?? null;
  const name = role ? t(`role.${role}`) : node.name;
  const Icon = role ? roleIcons[role] : Folder;
  // Indentation by depth, which has no fixed limit. React sets it through the DOM, which the
  // style-src of the CSP allows.
  const indent = { paddingLeft: `${0.5 + depth * 0.875}rem` };
  if (!folder?.selectable) {
    return (
      <div className="flex h-7 items-center gap-2 pr-2 text-muted-foreground" style={indent}>
        <Icon aria-hidden className="size-4 shrink-0" />
        <span className="truncate">{name}</span>
      </div>
    );
  }
  const selected = folder.id === folderId;
  // Counting unread messages in the trash or junk folder helps nobody.
  const unread = role === "trash" || role === "junk" ? 0 : folder.unread;
  return (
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
        "flex h-7 w-full items-center gap-2 rounded-md px-2 text-left outline-none",
        "hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring",
        selected && "bg-selected font-medium",
      )}
      style={style}
      onClick={onClick}
    >
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {unread > 0 && (
        <span className="text-xs font-semibold tabular-nums">
          <span aria-hidden>{unread}</span>
          <span className="sr-only">{t("folders.unread", { count: unread })}</span>
        </span>
      )}
    </button>
  );
}
