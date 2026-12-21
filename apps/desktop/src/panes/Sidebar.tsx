// The left pane: accounts, their state and their folders.
import { useQuery } from "@tanstack/react-query";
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
  ShieldAlert,
  Star,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import { useEffect, useMemo } from "react";

import { actionSyncNow, queryAccounts, queryFolders } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { FolderView } from "@/bindings/FolderView";
import type { Role } from "@/bindings/Role";
import { Button } from "@/components/ui/button";
import { firstFolder, folderTree, type FolderNode } from "@/folders";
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
  folderId,
  onSelectFolder,
  onAddAccount,
}: {
  folderId: number | null;
  onSelectFolder: (folder: FolderView) => void;
  onAddAccount: () => void;
}) {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  return (
    <nav aria-label={t("accounts.label")} className="flex-1 overflow-y-auto px-2 py-2">
      {accounts.isError && (
        <p role="alert" className="px-2 text-destructive">
          {t("accounts.loadFailed")}
        </p>
      )}
      {accounts.data?.length === 0 && (
        <p className="px-2 pb-2 text-muted-foreground">{t("accounts.empty")}</p>
      )}
      {accounts.data?.map((account, index) => (
        <AccountSection
          key={account.id}
          account={account}
          folderId={folderId}
          // The first account opens its inbox when nothing is chosen yet.
          openFirst={index === 0 && folderId === null}
          onSelectFolder={onSelectFolder}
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

function AccountSection({
  account,
  folderId,
  openFirst,
  onSelectFolder,
}: {
  account: AccountView;
  folderId: number | null;
  openFirst: boolean;
  onSelectFolder: (folder: FolderView) => void;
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
      </div>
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
  const showUnread = folder.unread > 0 && role !== "trash" && role !== "junk";
  return (
    <button
      type="button"
      aria-current={selected ? "page" : undefined}
      data-pane-focus={selected ? "" : undefined}
      title={folder.name}
      className={cn(
        "flex h-7 w-full items-center gap-2 rounded-md pr-2 text-left outline-none",
        "hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring",
        selected && "bg-selected font-medium",
      )}
      style={indent}
      onClick={() => onSelect(folder)}
    >
      <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
      <span className="min-w-0 flex-1 truncate">{name}</span>
      {showUnread && (
        <span className="text-xs font-semibold tabular-nums">
          <span aria-hidden>{folder.unread}</span>
          <span className="sr-only">{t("folders.unread", { count: folder.unread })}</span>
        </span>
      )}
    </button>
  );
}
