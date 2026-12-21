// How the folders of an account are arranged in the folder pane.
import type { FolderView } from "./bindings/FolderView";
import type { Role } from "./bindings/Role";

/** What the folder pane can open. */
export type Place = { kind: "folder"; folder: FolderView } | { kind: "inboxes" };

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
 * Builds the tree of an account's folders: folders with a role at the top, in [`ROLE_ORDER`],
 * with their subfolders, then the others by name. Levels that cannot be opened and contain
 * nothing to show are left out.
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
