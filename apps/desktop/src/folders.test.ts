import { expect, test } from "vitest";

import type { FolderView } from "./bindings/FolderView";
import {
  firstFolder,
  folderNames,
  folderTree,
  mostTelling,
  namedFolders,
  type FolderNode,
} from "./folders";
import { translator, type Locale } from "./i18n";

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
    messages: 0,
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

/** What is shown for a message in the folders with these names. */
function told(folders: FolderView[], names: string[], locale: Locale = "en") {
  const known = folderNames(folders, locale, translator(locale));
  const ids = names.map((name) => folders.find((item) => item.name === name)?.id ?? -1);
  const both = [ids, [...ids].reverse()].map((order) => mostTelling(order, known));
  expect(both[0], "whatever the order").toBe(both[1]);
  return both[0]?.label;
}

test("a message at Gmail is shown in the inbox, or a label of the user, before all mail", () => {
  const folders = [
    folder("INBOX", { role: "inbox" }),
    folder("[Gmail]", { selectable: false }),
    folder("[Gmail]/All Mail", { role: "all" }),
    folder("[Gmail]/Important"),
    folder("[Gmail]/Starred", { role: "flagged" }),
    folder("[Gmail]/Sent Mail", { role: "sent" }),
    folder("[Gmail]/Spam", { role: "junk" }),
    folder("[Gmail]/Trash", { role: "trash" }),
    folder("Work"),
    folder("Clients/ACME"),
  ];
  const [all, important, starred] = ["[Gmail]/All Mail", "[Gmail]/Important", "[Gmail]/Starred"];
  const every = [all, important, starred] as string[];
  expect(told(folders, ["INBOX", "Work", ...every])).toBe("Inbox");
  expect(told(folders, ["Work", ...every])).toBe("Work");
  // The first one in the folder pane.
  expect(told(folders, ["Work", "Clients/ACME", ...every])).toBe("Clients / ACME");
  expect(told(folders, ["[Gmail]/Sent Mail", ...every])).toBe("Sent");
  expect(told(folders, ["Work", "[Gmail]/Sent Mail", ...every])).toBe("Work");
  // Neither a star nor what Gmail finds important says where it is.
  expect(told(folders, every)).toBe("All mail");
  expect(told(folders, every, "zh")).toBe("所有邮件");
  expect(told(folders, ["[Gmail]/Trash", starred as string])).toBe("Trash");
  expect(told(folders, ["[Gmail]/Spam"], "zh")).toBe("垃圾邮件");
});

test("a copy that is not deleted says more than one in the trash", () => {
  const folders = [
    folder("INBOX", { role: "inbox" }),
    folder("INBOX/Work"),
    folder("INBOX/Everything", { role: "all" }),
    folder("Archive", { role: "archive" }),
    folder("Trash", { role: "trash" }),
    folder("Junk", { role: "junk" }),
  ];
  // It is next to all mail, but this place can have messages itself, so it is an ordinary folder.
  expect(told(folders, ["INBOX/Work", "INBOX/Everything", "Trash"])).toBe("Inbox / Work");
  expect(told(folders, ["Archive", "Trash"])).toBe("Archive");
  expect(told(folders, ["Junk", "Trash"])).toBe("Junk");
  expect(told(folders, ["Trash", "INBOX/Everything"])).toBe("Trash");
});

test("folders that the folder pane does not show have no name", () => {
  const folders = [folder("Hidden", { selectable: false }), folder("Archive", { role: "archive" })];
  expect(told(folders, ["Hidden"])).toBeUndefined();
  expect(told(folders, ["Hidden", "Archive"])).toBe("Archive");
  // It is being deleted.
  expect(told(folders, ["Gone", "Archive"])).toBe("Archive");
  expect(told(folders, [])).toBeUndefined();
});

test("a folder has the name of the folder pane, and one with all levels", () => {
  const tree = folderTree(
    [folder("Clients/ACME/2026"), folder("INBOX", { role: "inbox" }), folder("INBOX/Work")],
    "zh",
  );
  const names = namedFolders(tree, translator("zh")).map(({ name, label }) => [name, label]);
  expect(names).toEqual([
    ["收件箱", "收件箱"],
    ["Work", "收件箱 / Work"],
    ["2026", "Clients / ACME / 2026"],
  ]);
});
