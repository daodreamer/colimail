import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { Editor } from "@tiptap/react";
import { afterEach, expect, test, vi } from "vitest";

import type { AccountSettings as Settings } from "@/bindings/AccountSettings";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import type { FolderChoice } from "@/bindings/FolderChoice";
import type { FolderView } from "@/bindings/FolderView";
import type { SignatureView } from "@/bindings/SignatureView";

import { AccountSettings } from "./account-settings";

afterEach(() => {
  folders = [];
  choices = [];
  signatures = [];
  cleanup();
  clearMocks();
});

const account: AccountView = {
  id: 3,
  email: "a@gmx.de",
  displayName: null,
  provider: "gmx",
  status: { state: "login_required", code: null },
};
const password: Settings = {
  kind: "password",
  displayName: "Me",
  loginName: null,
  imap: { host: "imap.gmx.net", port: 993, tls: "implicit" },
  smtp: { host: "smtp.gmx.net", port: 587, tls: "starttls" },
};

const folder = (id: number, name: string, role: FolderView["role"] = null): FolderView => ({
  id,
  accountId: 3,
  name,
  path: name.split("/"),
  role,
  selectable: true,
  canChange: role === null,
  canContain: role === null,
  unread: 0,
});
/** What the mocked commands return about folders. */
let folders: FolderView[] = [];
let choices: FolderChoice[] = [];
let signatures: SignatureView[] = [];

/** Opens the dialog. Actions get `answers`, one after the other. */
function open(
  settings: Settings | ApiError,
  answers: (ApiError | null)[] = [],
  shown: AccountView = account,
) {
  const calls: { command: string; args: unknown }[] = [];
  mockIPC((command, args) => {
    if (command === "query_account_settings") {
      if ("code" in settings) {
        throw settings;
      }
      return settings;
    }
    if (command === "query_folders") {
      return folders;
    }
    if (command === "query_folder_choices") {
      return choices;
    }
    if (command === "query_signatures") {
      return signatures;
    }
    if (command === "query_fonts" || command === "query_preferences") {
      return command === "query_fonts" ? [] : { composeFont: "Arial", composeSize: 14 };
    }
    calls.push({ command, args });
    const answer = answers.shift();
    if (answer) {
      throw answer;
    }
    return null;
  });
  const onClose = vi.fn();
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <AccountSettings account={shown} onClose={onClose} />
    </QueryClientProvider>,
  );
  return { calls, onClose };
}

const field = (label: string, index = 0) =>
  screen.getAllByLabelText(label)[index] as HTMLInputElement;

test("a new password is tested with the servers of the account", async () => {
  const { calls, onClose } = open(password, [{ code: "login_refused", serverText: "No" }]);
  fireEvent.change(await screen.findByLabelText("Password"), { target: { value: "new" } });
  expect(field("Sender name (optional)").value).toBe("Me");
  fireEvent.click(screen.getByRole("button", { name: "Test and save" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Authentication failed");
  expect(onClose).not.toHaveBeenCalled();

  fireEvent.click(screen.getByRole("button", { name: "Test and save" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  const { kind: _, ...settings } = password;
  expect(calls[1]).toEqual({
    command: "action_change_password_account",
    args: { accountId: 3, input: { ...settings, password: "new", checkOutgoing: true } },
  });
});

test("the password can stay, but not for another server", async () => {
  const { calls } = open(password);
  await screen.findByText("Leave empty to keep");
  expect(field("Password").required).toBe(false);
  fireEvent.change(field("Server", 1), { target: { value: "smtp.example.com" } });
  expect(field("Password").required).toBe(true);
  expect(screen.getByText("Password must be re-entered")).toBeTruthy();
  fireEvent.change(field("Server", 1), { target: { value: "smtp.gmx.net" } });
  fireEvent.change(field("Port", 1), { target: { value: "465" } });
  expect(field("Password").required).toBe(false);

  fireEvent.click(screen.getByRole("button", { name: "Test and save" }));
  await waitFor(() => expect(calls).toHaveLength(1));
  const { input } = calls[0]?.args as { input: { password: unknown; smtp: unknown } };
  expect(input.password).toBeNull();
  expect(input.smtp).toEqual({ host: "smtp.gmx.net", port: 465, tls: "starttls" });
});

test("changes can be saved if only sending fails", async () => {
  const { calls, onClose } = open(password, [{ code: "outgoing_unreachable" }]);
  await screen.findByLabelText("Password");
  fireEvent.click(screen.getByRole("button", { name: "Test and save" }));
  fireEvent.click(await screen.findByRole("button", { name: "Skip sending test and save" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  const checks = calls.map(({ args }) => (args as { input: { checkOutgoing: boolean } }).input);
  expect(checks.map(({ checkOutgoing }) => checkOutgoing)).toEqual([true, false]);
});

test("accounts of Google sign in with the browser, without a password field", async () => {
  const { calls, onClose } = open({ kind: "oauth", provider: "gmail", displayName: null }, [
    { code: "wrong_account" },
  ]);
  const button = await screen.findByRole("button", { name: "Sign in with Google" });
  expect(document.querySelector("input[type=password]")).toBeNull();
  fireEvent.click(button);
  expect((await screen.findByRole("alert")).textContent).toContain("Different account signed in");
  fireEvent.click(screen.getByRole("button", { name: "Sign in with Google" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(calls[1]).toEqual({ command: "action_reauthorize", args: { accountId: 3 } });
});

test("the hint about IMAP is only for Microsoft accounts that the mail server refused", async () => {
  const oauth = (provider: "gmail" | "outlook"): Settings => ({
    kind: "oauth",
    provider,
    displayName: null,
  });
  for (const [provider, code, isShown] of [
    ["outlook", "login_refused", true],
    ["outlook", null, false],
    ["gmail", "login_refused", false],
  ] as const) {
    open(oauth(provider), [], { ...account, provider, status: { state: "login_required", code } });
    await screen.findByRole("button", { name: /^Sign in with/ });
    expect(screen.queryByText(/^Turn on IMAP/) !== null).toBe(isShown);
    cleanup();
  }
});

test("the name of a Google account can be changed without signing in", async () => {
  const { calls, onClose } = open({ kind: "oauth", provider: "gmail", displayName: "Old" });
  const name = (await screen.findByLabelText("Sender name (optional)")) as HTMLInputElement;
  expect(name.value).toBe("Old");
  const save = screen.getByRole("button", { name: "Save name" }) as HTMLButtonElement;
  expect(save.disabled).toBe(true);
  fireEvent.change(name, { target: { value: " New " } });
  fireEvent.click(save);
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(calls).toEqual([
    { command: "action_rename_account", args: { accountId: 3, name: "New" } },
  ]);
});

test("removing asks first, and says what is lost", async () => {
  const { calls, onClose } = open(password, [{ code: "keyring_unavailable" }]);
  await screen.findByLabelText("Password");
  fireEvent.click(screen.getByRole("button", { name: "Remove account" }));
  expect(screen.getByText("Remove a@gmx.de from this computer?")).toBeTruthy();
  expect(screen.getByText("Drafts not uploaded will be deleted forever")).toBeTruthy();
  expect(document.activeElement?.textContent).toBe("Back");
  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  expect(await screen.findByLabelText("Password")).toBeTruthy();
  expect(calls).toEqual([]);

  fireEvent.click(screen.getByRole("button", { name: "Remove account" }));
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  expect(await screen.findByRole("alert")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(calls[1]).toEqual({ command: "action_remove_account", args: { accountId: 3 } });
});

test("while a message is being written, removing says which window is in the way", async () => {
  open(password, [{ code: "draft_open" }]);
  await screen.findByLabelText("Password");
  fireEvent.click(screen.getByRole("button", { name: "Remove account" }));
  fireEvent.click(screen.getByRole("button", { name: "Remove" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Message window still open");
});

test("an account whose settings cannot be read can still be removed", async () => {
  open({ code: "store_failed" });
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Remove account" })).toBeTruthy();
});

test("folders can be chosen for the archive and the trash", async () => {
  folders = [
    folder(1, "INBOX", "inbox"),
    folder(2, "Trash", "trash"),
    folder(3, "Work/Old"),
    { ...folder(4, "Closed"), selectable: false },
  ];
  choices = [
    { role: "archive", chosen: null, found: null },
    { role: "trash", chosen: null, found: 2 },
  ];
  const { calls, onClose } = open(password, [null, { code: "folder_not_found" }]);
  const archive = (await screen.findByLabelText("Archive")) as HTMLSelectElement;
  const names = (select: HTMLSelectElement) => [...select.options].map(({ text }) => text);
  // Not what is used for something else, and nothing that cannot have messages.
  expect(names(archive)).toEqual(["Automatic (not found)", "Work / Old"]);
  expect(names(field("Trash") as unknown as HTMLSelectElement)).toEqual([
    "Automatic (Trash)",
    "Trash",
    "Work / Old",
  ]);

  choices = [{ role: "archive", chosen: 3, found: null }, choices[1] as FolderChoice];
  folders = folders.map((item) => (item.id === 3 ? folder(3, "Work/Old", "archive") : item));
  fireEvent.change(archive, { target: { value: "3" } });
  await waitFor(() => expect(archive.value).toBe("3"));
  await waitFor(() =>
    expect(names(field("Trash") as unknown as HTMLSelectElement)).toHaveLength(2),
  );
  expect(archive.value).toBe("3");

  // What fails is shown, and the field shows what is true again.
  fireEvent.change(archive, { target: { value: "" } });
  expect((await screen.findByRole("alert")).textContent).toBe("Folder not found");
  await waitFor(() => expect(archive.value).toBe("3"));
  expect(calls).toEqual([
    { command: "action_choose_folder", args: { accountId: 3, role: "archive", folderId: 3 } },
    { command: "action_choose_folder", args: { accountId: 3, role: "archive", folderId: null } },
  ]);
  expect(onClose).not.toHaveBeenCalled();
});

test("the folders of Gmail cannot be chosen", async () => {
  open({ kind: "oauth", provider: "gmail", displayName: null });
  expect(await screen.findByText("Gmail special folders cannot be changed")).toBeTruthy();
  expect(screen.queryByRole("combobox")).toBeNull();
});

test("the signature is saved without a button, also when the dialog closes", async () => {
  signatures = [
    { accountId: 2, html: "<p>Other</p>", inNew: true, inAnswers: true },
    { accountId: 3, html: "<p>Me</p>", inNew: true, inAnswers: false },
  ];
  const { calls } = open(password);
  const summary = await screen.findByText("Signature");
  const details = summary.closest("details") as HTMLDetailsElement;
  details.open = true;
  fireEvent(details, new Event("toggle"));
  const text = await screen.findByRole("textbox", { name: "Text of the signature" });
  expect(text.textContent).toBe("Me");
  // It has the buttons for formatting, but pictures cannot be in it.
  expect(screen.getByRole("button", { name: "Bold" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Insert images" })).toBeNull();

  const saves = () =>
    calls.filter(({ command }) => command === "action_set_signature").map(({ args }) => args);
  const inAnswers = screen.getByLabelText<HTMLInputElement>("Use in replies and forwards");
  expect(inAnswers.checked).toBe(false);
  fireEvent.click(inAnswers);
  const wanted = { accountId: 3, html: "<p>Me</p>", inNew: true, inAnswers: true };
  await waitFor(() => expect(saves()).toEqual([{ signature: wanted }]));

  const { editor } = text as HTMLElement & { editor: Editor };
  act(() => void editor.commands.setContent("<p></p>", { emitUpdate: true }));
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(saves().at(-1)).toEqual({ signature: { ...wanted, html: "" } });
});
