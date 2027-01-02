// How the folders of an account are arranged in the folder pane.
import type { FolderDestinations } from "./bindings/FolderDestinations";
import type { FolderView } from "./bindings/FolderView";
import type { Mailbox } from "./bindings/Mailbox";
import type { Role } from "./bindings/Role";
import type { Translate } from "./i18n";

/** What the folder pane can open. */
export type Place =
  | { kind: "folder"; folder: FolderView }
  | { kind: "inboxes" }
  /** The promotions of all accounts. */
  | { kind: "promotions" }
  /** Messages that are sent later, which are in no mailbox. */
  | { kind: "scheduled" };

/** What a place shows in the list, if that is mail. */
export function mailboxOf(place: Exclude<Place, { kind: "scheduled" }>): Mailbox;
export function mailboxOf(place: Place): Mailbox | null;
export function mailboxOf(place: Place): Mailbox | null {
  return place.kind === "folder"
    ? { kind: "folder", id: place.folder.id }
    : place.kind === "scheduled"
      ? null
      : place;
}

/** Where something can be dropped. Out of all folders, that is the heading of their account. */
export type DropPlace = Place | { kind: "top"; accountId: number };

/** The name of a place in the page, as `data-drop`, for what is dropped on it. */
export const dropName = (place: DropPlace): string =>
  place.kind === "folder"
    ? `folder-${place.folder.id}`
    : place.kind === "top"
      ? `top-${place.accountId}`
      : place.kind;

/** Where messages come from that are to be moved. */
export type MoveSource = {
  /** Their account, or `undefined` if there are several. */
  accountId: number | undefined;
  /** The folder that they are shown in, if it is one. */
  currentId: number | undefined;
};

/** Whether messages can be moved to this folder. */
export const canMoveTo = (folder: FolderView, { accountId, currentId }: MoveSource): boolean =>
  folder.accountId === accountId && folder.selectable && folder.id !== currentId;

/**
 * Whether a folder can be moved into another one, or out of all of them with `null`. If that is
 * the same place as the inbox, only the inbox counts.
 */
export const canMoveInto = (
  parent: Pick<FolderView, "id"> | null,
  { top, topFolder, folders }: FolderDestinations,
): boolean =>
  parent
    ? folders.includes(parent.id)
    : top && (topFolder === null || !folders.includes(topFolder));

/** The last level of the name of a folder. */
export const ownName = (folder: FolderView): string => folder.path.at(-1) ?? folder.name;

/** What the folder pane shows for a folder. */
export const paneName = (folder: FolderView, t: Translate): string =>
  folder.role ? t(`role.${folder.role}`) : ownName(folder);

/**
 * The folder that another one is in, `null` if that is none, or `undefined` if the server does not
 * list it, so that nothing can be put there.
 */
export function parentOf(
  { path, accountId }: FolderView,
  folders: readonly FolderView[],
): FolderView | null | undefined {
  const above = JSON.stringify(path.slice(0, -1));
  return path.length < 2
    ? null
    : folders.find((one) => one.accountId === accountId && JSON.stringify(one.path) === above);
}

export type FolderNode = {
  /** Unique among the account's nodes. */
  key: string;
  /** The server's name for this level. Folders with a role show the role's name instead. */
  name: string;
  /** `undefined` for a level that the server did not list on its own. */
  folder: FolderView | undefined;
  children: FolderNode[];
};

/** Folders with a role come first, in this order, wherever the server keeps them. */
export const ROLE_ORDER: readonly Role[] = [
  "inbox",
  "flagged",
  "drafts",
  "sent",
  "archive",
  "all",
  "junk",
  "trash",
];

/**
 * Builds the tree of an account's folders: those with a role at the top, in [`ROLE_ORDER`],
 * then the others by name. Levels that cannot be opened and contain nothing to show are left
 * out.
 */
export function folderTree(folders: readonly FolderView[], locale: string): FolderNode[] {
  const collator = new Intl.Collator(locale, { numeric: true, sensitivity: "base" });

  // Every folder at its place in the levels of the names.
  const root: FolderNode = { key: "", name: "", folder: undefined, children: [] };
  for (const folder of folders) {
    let node = root;
    for (const level of folder.path) {
      const key = `${node.key}/${level}`;
      let child = node.children.find((item) => item.key === key);
      if (child === undefined) {
        child = { key, name: level, folder: undefined, children: [] };
        node.children.push(child);
      }
      node = child;
    }
    node.folder = folder;
  }

  // Folders with a role move to the top, taking their subfolders along.
  const withRole: FolderNode[] = [];
  const takeRoles = (nodes: FolderNode[]): FolderNode[] =>
    nodes.filter((node) => {
      node.children = takeRoles(node.children);
      if (node.folder?.role) {
        withRole.push(node);
        return false;
      }
      return true;
    });
  const others = takeRoles(root.children);

  const rank = (node: FolderNode) => ROLE_ORDER.indexOf(node.folder?.role as Role);
  const prune = (nodes: FolderNode[]): FolderNode[] =>
    nodes
      .map((node) => ({ ...node, children: prune(node.children) }))
      .filter((node) => node.children.length > 0 || node.folder?.selectable === true)
      .sort((a, b) => collator.compare(a.name, b.name));
  return [
    ...withRole
      .map((node) => ({ ...node, children: prune(node.children) }))
      .sort((a, b) => rank(a) - rank(b) || collator.compare(a.name, b.name)),
    ...prune(others),
  ];
}

/** A folder with the names that the user knows it by. */
export type NamedFolder = {
  folder: FolderView;
  /** What the folder pane shows. */
  name: string;
  /** The same with all levels above it. */
  label: string;
};

/** The folders in the order of the folder pane, by default those that can be opened. */
export function namedFolders(
  nodes: readonly FolderNode[],
  t: Translate,
  isWanted = ({ selectable }: FolderView): boolean => selectable,
  above = "",
): NamedFolder[] {
  return nodes.flatMap((node) => {
    const name = node.folder?.role ? t(`role.${node.folder.role}`) : node.name;
    const label = `${above}${name}`;
    const own = node.folder && isWanted(node.folder) ? [{ folder: node.folder, name, label }] : [];
    return [...own, ...namedFolders(node.children, t, isWanted, `${label} / `)];
  });
}

/** Which folder says most about where a message is. `null` is one of the user. */
const TELLING: readonly (Role | "view" | null)[] = [
  "inbox",
  null,
  "drafts",
  "sent",
  "archive",
  "junk",
  "trash",
  // These repeat what is in other folders.
  "all",
  "view",
  "flagged",
];

const levelsAbove = (path: readonly string[]) => JSON.stringify(path.slice(0, -1));

/**
 * Recognizes folders that the server derives from others, like `[Gmail]/Important`: they are
 * next to the one with all mail, in a place that is no folder itself.
 */
function viewsAmong(folders: readonly FolderView[]): (folder: FolderView) => boolean {
  const all = folders.filter(({ role, path }) => role === "all" && path.length > 1);
  const places = new Set(all.map(({ path }) => levelsAbove(path)));
  for (const { path, selectable } of folders) {
    if (selectable) {
      places.delete(JSON.stringify(path));
    }
  }
  return ({ role, path }) => role === null && places.has(levelsAbove(path));
}

/** The folders of an account by their ID, for [`mostTelling`]. */
export type FolderNames = ReadonlyMap<number, NamedFolder & { rank: number }>;

export function folderNames(
  folders: readonly FolderView[],
  locale: string,
  t: Translate,
): FolderNames {
  const isView = viewsAmong(folders);
  const rank = (folder: FolderView) => TELLING.indexOf(isView(folder) ? "view" : folder.role);
  const sorted = namedFolders(folderTree(folders, locale), t)
    // Among several of the user, it is the first one in the folder pane.
    .sort((a, b) => rank(a.folder) - rank(b.folder));
  return new Map(sorted.map((named, index) => [named.folder.id, { ...named, rank: index }]));
}

/**
 * The one of these folders to show for a message. Folders that the folder pane hides are left
 * out.
 */
export function mostTelling(ids: readonly number[], names: FolderNames): NamedFolder | undefined {
  return ids
    .flatMap((id) => names.get(id) ?? [])
    .reduce<(NamedFolder & { rank: number }) | undefined>(
      (best, next) => (best && best.rank < next.rank ? best : next),
      undefined,
    );
}

/** The folder to open first: the inbox, or else the first one that can be opened. */
export function firstFolder(nodes: readonly FolderNode[]): FolderView | undefined {
  for (const node of nodes) {
    if (node.folder?.selectable) {
      return node.folder;
    }
    const inner = firstFolder(node.children);
    if (inner) {
      return inner;
    }
  }
  return undefined;
}
