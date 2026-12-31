import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, test } from "vitest";

import { App } from "./App";
import type { FolderView } from "./bindings/FolderView";
import type { MessageRow } from "./bindings/MessageRow";
import type { Targets } from "./bindings/Targets";
import { updateSettings } from "./settings";
import {
  alone,
  type Call,
  client,
  folder,
  messageOptions,
  openCardMenu,
  PREFIX,
  removals,
  searchNow,
  serve,
  thread,
  whole,
} from "./test-app";

type RemovalCase = {
  /** How the names of the buttons start. */
  prefix?: string;
  /** What the buttons and the keys act on. */
  buttons: Targets;
  keys: Targets;
  /** What the items of the menu act on, if there are any. */
  menu?: Targets;
  hasKeyNames?: boolean;
  isTrash?: boolean;
  /** Prepares what is shown. The message with the ID 2 is read then. */
  open: () => Promise<Call[]>;
};

const removalFolders = (role: FolderView["role"]) => [
  folder(10, "Shown", { role }),
  folder(11, "Target"),
];
async function openThread(role: FolderView["role"], shown = thread): Promise<Call[]> {
  const calls = serve({
    folders: removalFolders(role),
    messages: { 10: [shown[0] as MessageRow] },
    conversation: () => shown,
  });
  render(<App client={client()} />);
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  await screen.findByText("Text of 1");
  if (shown.length > 1) {
    fireEvent.keyDown(window, { key: "n" });
    await screen.findByText("Text of 2");
  }
  return calls;
}

const removalCases: [string, RemovalCase][] = [
  [
    "a conversation",
    {
      prefix: PREFIX,
      buttons: whole,
      keys: whole,
      menu: alone(2),
      open: () => openThread("inbox"),
    },
  ],
  [
    "a conversation in the trash",
    {
      prefix: PREFIX,
      buttons: whole,
      keys: whole,
      menu: alone(2),
      isTrash: true,
      open: () => openThread("trash"),
    },
  ],
  [
    "a conversation of one message",
    {
      buttons: whole,
      keys: whole,
      open: () => openThread("inbox", [{ ...(thread[0] as MessageRow), threadSize: 1 }]),
    },
  ],
  [
    "a conversation of one message in the trash",
    {
      buttons: whole,
      keys: whole,
      isTrash: true,
      open: () => openThread("trash", [{ ...(thread[0] as MessageRow), threadSize: 1 }]),
    },
  ],
  ...([false, true] as const).map((isTrash): [string, RemovalCase] => [
    `a message without its conversation${isTrash ? " in the trash" : ""}`,
    {
      buttons: alone(2),
      keys: alone(2),
      isTrash,
      open: async () => {
        updateSettings({ conversations: false });
        const calls = serve({
          folders: removalFolders(isTrash ? "trash" : "inbox"),
          messages: { 10: thread },
          conversation: () => thread,
        });
        render(<App client={client()} />);
        fireEvent.click(await screen.findByText("Part 2"));
        await screen.findByText("Text of 2");
        return calls;
      },
    },
  ]),
  ...([false, true] as const).map((isTrash): [string, RemovalCase] => [
    `a found message${isTrash ? ", with the trash open" : ""}`,
    {
      buttons: alone(2, null),
      keys: alone(2, null),
      open: () => openFound("Part 2", isTrash),
    },
  ]),
  [
    "another message of the conversation of a found one",
    {
      buttons: alone(2, null),
      keys: alone(1, null),
      hasKeyNames: false,
      open: async () => {
        const calls = await openFound("Part 1", false);
        fireEvent.keyDown(window, { key: "n" });
        await screen.findByText("Text of 2");
        return calls;
      },
    },
  ],
];
async function openFound(subject: string, isTrash: boolean): Promise<Call[]> {
  const calls = serve({
    folders: removalFolders(isTrash ? "trash" : "inbox"),
    messages: { 10: [] },
    conversation: () => thread,
    search: () => thread,
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("part");
  fireEvent.click(await screen.findByText(subject));
  await screen.findByRole("list", { name: "Conversation" });
  await screen.findByText(`Text of ${subject.slice(-1)}`);
  return calls;
}

// Which messages are removed. A wrong answer deletes mail that the user wants to keep.
describe.each(removalCases)("what is removed while reading %s", (_, wanted) => {
  const { prefix = "", isTrash = false, hasKeyNames = true, menu } = wanted;
  const names = {
    archive: "Archive",
    move: "Move to…",
    junk: "Mark as junk",
    delete: isTrash ? "Delete forever" : "Delete",
  };
  const single = {
    archive: "Archive only this message",
    move: "Move only this message to…",
    junk: "Mark only this message as junk",
    delete: isTrash ? "Delete only this message forever" : "Delete only this message",
  };
  const keyOf = { archive: "e", move: "m", junk: "!", delete: "Delete" };
  const shownKeys = { archive: "E", move: "M", junk: "!", delete: "Del" };

  describe.each(["archive", "move", "junk", "delete"] as const)("%s", (removal) => {
    const check = async (calls: Call[], targets: Targets) => {
      if (removal === "move") {
        const dialog = await screen.findByRole("dialog", { name: "Move to" });
        fireEvent.click(await within(dialog).findByRole("option", { name: "Target" }));
      }
      await waitFor(() => expect(removals(calls)).toHaveLength(1));
      expect(removals(calls)).toEqual([
        {
          command: `action_${removal}`,
          args: {
            targets,
            ...(removal === "move" && { folderId: 11 }),
            ...(removal === "junk" && { isJunk: true }),
            ...(removal === "delete" && { forGood: false }),
          },
        },
      ]);
    };

    test("with the button", async () => {
      const calls = await wanted.open();
      const button = screen.getByRole("button", { name: prefix + names[removal] });
      expect(button.getAttribute("aria-keyshortcuts")).toBe(
        hasKeyNames ? shownKeys[removal] : null,
      );
      expect(button.title).toBe(
        prefix + names[removal] + (hasKeyNames ? ` (${shownKeys[removal]})` : ""),
      );
      fireEvent.click(button);
      await check(calls, wanted.buttons);
    });

    test("with the key", async () => {
      const calls = await wanted.open();
      fireEvent.keyDown(window, { key: keyOf[removal] });
      await check(calls, wanted.keys);
    });

    test("with the menu", async () => {
      const calls = await wanted.open();
      const all = within(openCardMenu()).getAllByRole("menuitem");
      const items = all.filter((item) => item.textContent !== "Print…");
      if (!menu) {
        // A narrow bar has no room for this one. The others would be there twice.
        expect(items.map((item) => item.textContent)).toEqual([names.junk]);
        if (removal === "junk") {
          fireEvent.click(items[0] as HTMLElement);
          await check(calls, wanted.buttons);
        }
        return;
      }
      expect(items.map((item) => item.textContent)).toEqual(Object.values(single));
      fireEvent.click(items.find((item) => item.textContent === single[removal]) as HTMLElement);
      await check(calls, menu);
    });
  });
});
