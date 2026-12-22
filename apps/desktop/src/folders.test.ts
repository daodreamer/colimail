import { expect, test } from "vitest";

import type { FolderView } from "./bindings/FolderView";
import { firstFolder, folderTree, type FolderNode } from "./folders";

let nextId = 1;
function folder(name: string, change: Partial<FolderView> = {}): FolderView {
  return {
    id: nextId++,
    accountId: 1,
    name,
    path: name.split("/"),
    role: null,
    selectable: true,
    canChange: true,
    canContain: true,
    unread: 0,
    ...change,
  };
}

/** The tree as indented names, with `*` for levels that cannot be opened. */
function outline(nodes: FolderNode[], depth = 0): string[] {
  return nodes.flatMap((node) => [
    `${"  ".repeat(depth)}${node.name}${node.folder?.selectable ? "" : "*"}`,
    ...outline(node.children, depth + 1),
  ]);
}

test("folders with a role come first in a fixed order, the others by name", () => {
  const tree = folderTree(
    [
      folder("Zeta"),
      folder("Trash", { role: "trash" }),
      folder("alpha"),
      folder("Sent", { role: "sent" }),
      folder("INBOX", { role: "inbox" }),
      folder("Project 10"),
      folder("Project 9"),
    ],
    "en",
  );
  expect(outline(tree)).toEqual([
    "INBOX",
    "Sent",
    "Trash",
    "alpha",
    "Project 9",
    "Project 10",
    "Zeta",
  ]);
});

test("subfolders are nested, and folders with a role move up with theirs", () => {
  const tree = folderTree(
    [
      folder("INBOX", { role: "inbox" }),
      folder("INBOX/Work"),
      folder("[Gmail]", { selectable: false }),
      folder("[Gmail]/Sent Mail", { role: "sent" }),
      folder("[Gmail]/Important"),
      folder("[Gmail]/Starred", { role: "flagged" }),
      folder("Clients/ACME/2026"),
    ],
    "en",
  );
  expect(outline(tree)).toEqual([
    "INBOX",
    "  Work",
    "Starred",
    "Sent Mail",
    // Collation puts punctuation before letters.
    "[Gmail]*",
    "  Important",
    "Clients*",
    "  ACME*",
    "    2026",
  ]);
});

test("levels that cannot be opened and hold nothing to show are left out", () => {
  const tree = folderTree(
    [folder("[Gmail]", { selectable: false }), folder("[Gmail]/All Mail", { role: "all" })],
    "en",
  );
  expect(outline(tree)).toEqual(["All Mail"]);
});

test("the first folder to open is the inbox, or else the first that can be opened", () => {
  const inbox = folder("INBOX", { role: "inbox" });
  expect(firstFolder(folderTree([folder("Other"), inbox], "en"))).toBe(inbox);
  const nested = folder("A/B");
  expect(firstFolder(folderTree([nested], "en"))).toBe(nested);
  expect(firstFolder([])).toBeUndefined();
});
