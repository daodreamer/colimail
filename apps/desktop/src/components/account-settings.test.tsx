import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";

import type { AccountSettings as Settings } from "@/bindings/AccountSettings";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";

import { AccountSettings } from "./account-settings";

afterEach(() => {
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
  expect(field("Your name (optional)").value).toBe("Me");
  fireEvent.click(screen.getByRole("button", { name: "Test and save" }));
  expect((await screen.findByRole("alert")).textContent).toContain("The server says: No");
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
  await screen.findByText("Leave this empty to keep the current password.");
  expect(field("Password").required).toBe(false);
  fireEvent.change(field("Server", 1), { target: { value: "smtp.example.com" } });
  expect(field("Password").required).toBe(true);
  expect(screen.getByText(/has to be entered again/)).toBeTruthy();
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
  fireEvent.click(await screen.findByRole("button", { name: "Save without outgoing mail test" }));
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
  expect((await screen.findByRole("alert")).textContent).toContain("another account");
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
    expect(screen.queryByText(/check whether IMAP is turned on/) !== null).toBe(isShown);
    cleanup();
  }
});

test("the name of a Google account can be changed without signing in", async () => {
  const { calls, onClose } = open({ kind: "oauth", provider: "gmail", displayName: "Old" });
  const name = (await screen.findByLabelText("Your name (optional)")) as HTMLInputElement;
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

test("removing asks first, and says that the server keeps the messages", async () => {
  const { calls, onClose } = open(password, [{ code: "keyring_unavailable" }]);
  await screen.findByLabelText("Password");
  fireEvent.click(screen.getByRole("button", { name: "Remove account" }));
  expect(screen.getByText("Remove a@gmx.de from this computer?")).toBeTruthy();
  expect(screen.getByText(/messages on the mail server stay/)).toBeTruthy();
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

test("an account whose settings cannot be read can still be removed", async () => {
  open({ code: "store_failed" });
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Remove account" })).toBeTruthy();
});
