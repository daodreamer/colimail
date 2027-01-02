// The title bar of the pages, in every state of a window and in every dialog. The system is Windows
// unless a test says something else.
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App, Frame } from "../App";
import type { AccountView } from "../bindings/AccountView";
import type { FolderView } from "../bindings/FolderView";
import { Compose } from "../compose/Compose";
import { motion } from "../motion";
import { reloadSettings, updateSettings } from "../settings";
import { AccountSettings } from "./account-settings";
import { AddAccount } from "./add-account";
import { ConfirmDelete } from "./confirm-delete";
import { ErrorBoundary } from "./error-boundary";
import { ExportLogs } from "./export-logs";
import { FolderDialog } from "./folder-dialogs";
import { LINK_EVENT, LinkDialog } from "./link-dialog";
import { MasterPassword } from "./master-password";
import { MoveDialog } from "./move-dialog";
import { QuitQuestion } from "./quit";
import { SettingsDialog } from "./settings-dialog";
import { NewTemplate, TemplateDialog } from "./templates";
import { ShortcutHelp } from "./shortcut-help";
import { DeleteUserDialog, SignInDialog } from "./user-account";
import { DragArea } from "./window-chrome";

const WINDOWS = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/143.0 Edg/143.0";
const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15";
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 Version/18.0";
const runOn = (agent: string) =>
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(agent);

const account: AccountView = {
  id: 1,
  email: "a@example.com",
  displayName: null,
  provider: "outlook",
  status: { state: "up_to_date", code: null },
};
const folder: FolderView = {
  id: 10,
  accountId: 1,
  name: "Work",
  path: ["Work"],
  role: null,
  selectable: true,
  canChange: true,
  canContain: true,
  unread: 0,
  messages: 0,
};
const never = new Promise(() => {});

let answers: Record<string, unknown>;
let calls: { command: string; args: unknown }[];
const acts = () =>
  calls.flatMap(({ command, args }) =>
    command === "action_window" ? [(args as { act: string }).act] : [],
  );

beforeEach(() => {
  runOn(WINDOWS);
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  calls = [];
  const draft = { messageId: null, upload: "waiting", code: null, isDetached: false, size: 1, maxSize: 1e8 };
  answers = {
    query_app_version: "1.2.3",
    query_window: false,
    query_start_problem: null,
    query_protection: { locked: false, hasPassword: false, waitSeconds: 0 },
    query_accounts: [account],
    query_folders: [folder],
    query_messages: { rows: [], total: 0 },
    query_failures: [],
    query_saves: [],
    query_outbox: [],
    query_stray_drafts: [],
    query_trusted_senders: [],
    query_quitting: false,
    query_folder_deletion: { subfolders: 0, messages: "trash" },
    query_folder_choices: [],
    query_account_settings: { kind: "oauth", provider: "outlook", displayName: null },
    query_composition: { kind: "new", accountId: 1 },
    query_draft_state: draft,
    action_save_draft: draft,
  };
  mockIPC(
    (command, args) => {
      calls.push({ command, args });
      return answers[command] ?? null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });
const show = (content: React.ReactNode) => render(<Frame client={client()}>{content}</Frame>);
const button = (name: string | RegExp) => screen.getByRole("button", { name });

/** Uses all three buttons, which have to be there exactly once. */
function useButtons(around: HTMLElement = document.body): void {
  const before = acts().length;
  for (const name of ["Minimize window", "Maximize window", "Close window"]) {
    fireEvent.click(within(around).getByRole("button", { name }));
  }
  expect(acts().slice(before)).toEqual(["minimize", "toggle_maximize", "close"]);
}

test("a window can be used while it still waits for the first answers", async () => {
  answers.query_start_problem = never;
  render(<App client={client()} />);
  useButtons();
  expect(document.querySelector(".drag")).toBeTruthy();
});

test("a locked window can be closed and minimized", async () => {
  answers.query_protection = { locked: true, hasPassword: true, waitSeconds: 0 };
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Colimail is locked" });
  useButtons();
});

test("a window that cannot open the data can be closed and minimized", async () => {
  answers.query_start_problem = { code: "key_missing", dataDir: "D:\\mail" };
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Cannot open mail data" });
  useButtons();
});

test("after an error the window can be closed, and nothing there is animated", async () => {
  vi.spyOn(console, "error").mockImplementation(() => {});
  const spies = [vi.spyOn(motion, "to"), vi.spyOn(motion, "set")];
  const Broken = () => {
    throw new Error("broken");
  };
  render(
    <ErrorBoundary>
      <Frame client={client()}>
        <Broken />
      </Frame>
    </ErrorBoundary>,
  );
  await screen.findByRole("button", { name: "Reload" });
  useButtons();
  fireEvent.click(button("Export logs…"));
  useButtons(screen.getByRole("dialog"));
  fireEvent.click(button("Cancel"));
  expect(screen.queryByRole("dialog")).toBeNull();
  for (const spy of spies) {
    expect(spy).not.toHaveBeenCalled();
  }
});

test("a window for writing can be closed while it opens and while it sends", async () => {
  answers.query_composition = never;
  const { unmount } = show(<Compose />);
  useButtons();
  unmount();

  answers.query_composition = { kind: "new", accountId: 1 };
  answers.action_send_composition = never;
  show(<Compose />);
  const to = await screen.findByRole("combobox", { name: "To" });
  fireEvent.change(to, { target: { value: "b@example.com," } });
  fireEvent.click(button("Send"));
  fireEvent.click(await screen.findByRole("button", { name: "Send anyway" }));
  await waitFor(() =>
    expect(calls.some(({ command }) => command === "action_send_composition")).toBe(true),
  );
  expect(to.closest("[inert]")).toBeTruthy();
  expect(button("Close window").closest("[inert]")).toBeNull();
  useButtons();
});

const nothing = () => {};
const ignore = async () => {};
const Settings = () => (
  <SettingsDialog
    onAddAccount={nothing}
    onManageAccount={nothing}
    onEditSignature={nothing}
    onTemplate={nothing}
    onClose={nothing}
  />
);
/** Every dialog: how to open it, its name, and what has the focus at first. */
const DIALOGS: Record<string, { open: () => unknown; first: string }> = {
  "messages to delete": {
    open: () => show(<ConfirmDelete messages={2} onConfirm={nothing} onClose={nothing} />),
    first: "Cancel",
  },
  "folders to move to": {
    open: () =>
      show(<MoveDialog accountId={1} currentId={undefined} onChoose={nothing} onClose={nothing} />),
    first: "Find folder",
  },
  "messages of several accounts": {
    open: () =>
      show(
        <MoveDialog
          accountId={undefined}
          currentId={undefined}
          onChoose={nothing}
          onClose={nothing}
        />,
      ),
    first: "Cancel",
  },
  "a new folder": {
    open: () =>
      show(
        <FolderDialog question={{ kind: "create", accountId: 1, parent: null }} onMove={ignore} onClose={nothing} />,
      ),
    first: "Name",
  },
  "the name of a folder": {
    open: () => show(<FolderDialog question={{ kind: "rename", folder }} onMove={ignore} onClose={nothing} />),
    first: "Name",
  },
  "a folder to delete": {
    open: () =>
      show(<FolderDialog question={{ kind: "delete", folder }} onMove={ignore} onClose={nothing} />),
    first: "Cancel",
  },
  "a folder to move": {
    open: () =>
      show(<FolderDialog question={{ kind: "move", folder }} onMove={ignore} onClose={nothing} />),
    first: "Find folder",
  },
  "a new account": { open: () => show(<AddAccount onClose={nothing} />), first: "Email address" },
  "an account": {
    open: async () => {
      const server = { host: "mail.example", port: 993, tls: "implicit" };
      answers.query_account_settings = {
        kind: "password",
        displayName: null,
        loginName: null,
        imap: server,
        smtp: server,
      };
      show(<AccountSettings account={account} onEditSignature={nothing} onClose={nothing} />);
      await screen.findByLabelText("Password");
    },
    first: "Password",
  },
  settings: { open: () => show(<Settings />), first: "System" },
  "a new template": {
    open: () =>
      show(<TemplateDialog question={{ kind: "edit", template: null }} onClose={nothing} />),
    first: "Name",
  },
  "a template to delete": {
    open: () => {
      const template = { id: 1, name: "A", html: "" };
      show(<TemplateDialog question={{ kind: "delete", template }} onClose={nothing} />);
    },
    first: "Cancel",
  },
  "a template from a message": {
    open: () => show(<NewTemplate html="<p>A</p>" pictures={0} onClose={nothing} />),
    first: "Name",
  },
  "the sign-in of the user": {
    open: () => show(<SignInDialog onClose={nothing} />),
    first: "Sign in with Google",
  },
  "the user to delete": {
    open: () => show(<DeleteUserDialog email="a@example.com" onClose={nothing} />),
    first: "Cancel",
  },
  "the logs": {
    open: () => {
      show(<ExportLogs />);
      fireEvent.click(button("Export logs…"));
    },
    first: "Cancel",
  },
  "a master password": {
    open: async () => {
      show(<MasterPassword />);
      fireEvent.click(await screen.findByRole("button", { name: /Set/ }));
    },
    first: "New master password",
  },
  "starting over": {
    open: async () => {
      answers.query_protection = { locked: true, hasPassword: true, waitSeconds: 0 };
      render(<App client={client()} />);
      fireEvent.click(await screen.findByRole("button", { name: "Forgot password?" }));
      fireEvent.click(button(/^Delete local data/));
    },
    first: "Delete, cannot be undone",
  },
  "a link": {
    open: async () => {
      show(<LinkDialog onMail={() => {}} />);
      await act(() => emit(LINK_EVENT, { target: "x.example", address: "https://x.example/" }));
    },
    first: "Cancel",
  },
  shortcuts: { open: () => show(<ShortcutHelp onClose={nothing} />), first: "Close" },
  quitting: {
    open: () => {
      answers.query_quitting = true;
      show(<QuitQuestion />);
    },
    first: "Keep open",
  },
  "a draft to discard": {
    open: async () => {
      show(<Compose />);
      fireEvent.change(await screen.findByRole("textbox", { name: "Subject" }), {
        target: { value: "Hi" },
      });
      fireEvent.click(button("Discard message"));
    },
    first: "Continue editing",
  },
  "a message without a subject": {
    open: async () => {
      show(<Compose />);
      fireEvent.change(await screen.findByRole("combobox", { name: "To" }), {
        target: { value: "b@example.com," },
      });
      fireEvent.click(button("Send"));
    },
    first: "Continue editing",
  },
  "the address of a link": {
    open: async () => {
      show(<Compose />);
      const editor = await screen.findByRole("textbox", { name: "Message text" });
      fireEvent.keyDown(editor, { key: "k", ctrlKey: true });
    },
    first: "Address",
  },
};

test.for(Object.entries(DIALOGS))(
  "the buttons of the window work in the dialog about %s, and it has buttons that stay in view",
  async ([, { open, first }]) => {
    await open();
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getAllByRole("button", { name: "Close window" })).toHaveLength(1);
    const names = [
      ...within(dialog).queryAllByRole("button", { name: first }),
      ...within(dialog).queryAllByLabelText(first),
    ];
    expect(names).toContain(document.activeElement);
    // Windows also counts what is scrolled out of view inside of the element with the property.
    const [free, fixed] = [dialog.querySelector(".drag"), dialog.querySelector(".no-drag")];
    expect(document.activeElement?.closest(".no-drag")).toBeNull();
    expect(fixed && free?.compareDocumentPosition(fixed)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
    // Apart from what can scroll: after it, or in the bar of a sheet, which is before it.
    const fixedParts = dialog.querySelectorAll<HTMLElement>("[data-actions], [data-bar]");
    expect(fixedParts).toHaveLength(1);
    const actions = fixedParts[0] as HTMLElement;
    expect(within(actions).getAllByRole("button").length).toBeGreaterThan(0);
    const content = actions.previousElementSibling ?? actions.nextElementSibling;
    expect(content?.contains(actions)).toBe(false);
    useButtons(dialog);
    // They leave the dialog alone.
    expect(screen.getByRole("dialog")).toBe(dialog);
  },
);

test("the dialog for a master password closes without the settings, and the focus finds the new button", async () => {
  show(<Settings />);
  const set = await screen.findByRole("button", { name: "Set master password…" });
  const open = async () => {
    set.focus();
    fireEvent.click(set);
    return screen.findByRole("dialog", { name: "Set master password" });
  };
  fireEvent(await open(), new Event("cancel", { cancelable: true }));
  expect(screen.queryByRole("dialog", { name: "Set master password" })).toBeNull();
  expect(screen.getByRole("dialog", { name: "Settings" })).toBeTruthy();

  const inner = await open();
  for (const name of ["New master password", "Confirm new password"]) {
    fireEvent.change(within(inner).getByLabelText(name), { target: { value: "long enough" } });
  }
  answers.query_protection = { locked: false, hasPassword: true, waitSeconds: 0 };
  fireEvent.click(within(inner).getByRole("button", { name: "Set password" }));
  const change = await screen.findByRole("button", { name: "Change…" });
  expect(set.isConnected).toBe(false);
  await waitFor(() => expect(document.activeElement).toBe(change));
  expect(calls.filter(({ command }) => command === "action_set_master_password")).toHaveLength(1);
});

test("the button in the middle says what it does, also in a dialog that opens later", async () => {
  answers.query_window = true;
  render(<App client={client()} />);
  expect(await screen.findByRole("button", { name: "Restore window" })).toBeTruthy();
  await screen.findByRole("button", { name: "Account and settings" });
  fireEvent.keyDown(window, { key: "?" });
  expect(within(screen.getByRole("dialog")).getByRole("button", { name: "Restore window" })).toBeTruthy();

  answers.query_window = false;
  fireEvent(window, new Event("resize"));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Restore window" })).toBeNull());
  act(() => updateSettings({ language: "zh" }));
  expect(screen.getAllByRole("button", { name: "最大化窗口" })).toHaveLength(2);
});

test("the buttons do not take the focus", () => {
  show(<input aria-label="Field" />);
  const close = button("Close window");
  expect(close.tabIndex).toBe(-1);
  expect(fireEvent.mouseDown(close)).toBe(false);
});

test("on Macs, Rust moves the window, but not when something in the bar is used", () => {
  runOn(MAC);
  show(
    <DragArea data-testid="bar">
      <button type="button">Use</button>
      <span>Text</span>
    </DragArea>,
  );
  expect(screen.queryByRole("button", { name: "Close window" })).toBeNull();
  fireEvent.mouseDown(button("Use"), { detail: 1 });
  fireEvent.mouseDown(screen.getByText("Text"), { detail: 1, button: 2 });
  expect(acts()).toEqual([]);
  fireEvent.mouseDown(screen.getByText("Text"), { detail: 1 });
  expect(acts()).toEqual(["drag"]);
  fireEvent.mouseDown(screen.getByTestId("bar"), { detail: 2 });
  fireEvent.mouseUp(screen.getByTestId("bar"), { detail: 2 });
  expect(acts()).toEqual(["drag", "toggle_maximize"]);
});

test("on Macs, the window can still be moved while a dialog is open", () => {
  runOn(MAC);
  show(<ConfirmDelete messages={2} onConfirm={nothing} onClose={nothing} />);
  const dialog = screen.getByRole("dialog");
  fireEvent.mouseDown(dialog.querySelector("[data-shade] + div") as Element, { detail: 1 });
  expect(acts()).toEqual(["drag"]);
});

test("Linux keeps its title bar", async () => {
  runOn(LINUX);
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Account and settings" });
  fireEvent.keyDown(window, { key: "?" });
  expect(screen.queryByRole("button", { name: "Close window" })).toBeNull();
  expect(document.querySelector(".drag")).toBeNull();
});

test.each([
  ["Windows", WINDOWS, false],
  ["Macs", MAC, true],
])("the name is at the top left, beside the buttons if those are there: %s", async (_, agent, hasButtons) => {
  runOn(agent);
  render(<App client={client()} />);
  const bar = (await screen.findByText("Colimail")).parentElement;
  expect(bar?.querySelector("img")).not.toBeNull();
  expect(bar?.classList.contains("pl-20")).toBe(hasButtons);
});
