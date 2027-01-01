import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";

import type { AccountSetup } from "@/bindings/AccountSetup";
import type { AccountStatus } from "@/bindings/AccountStatus";
import type { ApiError } from "@/bindings/ApiError";

import { keys } from "@/queries";

import { AddAccount } from "./add-account";

afterEach(() => {
  cleanup();
  clearMocks();
});

const known: AccountSetup = {
  kind: "password",
  known: true,
  imap: { host: "imap.gmx.net", port: 993, tls: "implicit" },
  smtp: { host: "smtp.gmx.net", port: 587, tls: "starttls" },
};
const guessed: AccountSetup = { ...known, known: false };
const google: AccountSetup = { kind: "oauth", provider: "gmail" };
const microsoft: AccountSetup = { kind: "oauth", provider: "outlook" };

type Answer = number | ApiError | "wait";

/** Opens the dialog. Attempts to add an account get `answers`, one after the other. */
function open(setup: AccountSetup | ApiError, answers: Answer[] = []) {
  const calls: { command: string; args: unknown }[] = [];
  const pending: ((error: ApiError) => void)[] = [];
  let status: AccountStatus = { state: "starting", code: null };
  mockIPC((command, args) => {
    calls.push({ command, args });
    switch (command) {
      case "query_account_setup":
        if ("code" in setup) {
          throw setup;
        }
        return setup;
      case "action_add_password_account":
      case "action_add_oauth_account": {
        const answer = answers.shift();
        if (answer === "wait") {
          return new Promise((_, reject) => pending.push(reject));
        }
        if (typeof answer === "number") {
          return answer;
        }
        throw answer;
      }
      case "query_accounts":
        return [{ id: 7, email: "a@outlook.com", displayName: null, provider: "outlook", status }];
      case "action_reauthorize":
        return null;
      case "action_cancel_attempt":
        pending.splice(0).forEach((reject) => reject({ code: "cancelled" }));
        return null;
    }
    throw new Error(`unexpected command ${command}`);
  });
  const onClose = vi.fn();
  const client = new QueryClient();
  const view = render(
    <QueryClientProvider client={client}>
      <AddAccount onClose={onClose} />
    </QueryClientProvider>,
  );
  const sent = (command: string) =>
    calls.filter((call) => call.command === command).map((call) => call.args);
  /** What the engine reports about account 7. */
  const report = (next: AccountStatus) => {
    status = next;
    return act(() => client.invalidateQueries({ queryKey: keys.accounts }));
  };
  return { sent, onClose, report, ...view };
}

function enterAddress(address: string) {
  fireEvent.change(screen.getByLabelText("Email address"), { target: { value: address } });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
}

async function enterPassword() {
  fireEvent.change(await screen.findByLabelText("Password"), { target: { value: "secret" } });
  fireEvent.click(screen.getByRole("button", { name: "Test and add" }));
}

test("Google accounts only get a button for the browser", async () => {
  const { sent, onClose } = open(google, [7]);
  enterAddress("a@gmail.com");
  const button = await screen.findByRole("button", {
    name: "Sign in with Google",
    description: /^Access: /,
  });
  expect(document.querySelector("input")).toBeNull();
  fireEvent.click(button);
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent("action_add_oauth_account")).toEqual([{ provider: "gmail", email: "a@gmail.com" }]);
});

test("a new Microsoft account that the mail server refuses gets a hint about IMAP", async () => {
  const { sent, onClose, report } = open(microsoft, [7]);
  enterAddress("a@outlook.com");
  fireEvent.click(await screen.findByRole("button", { name: "Sign in with Microsoft" }));
  expect(await screen.findByText("Checking incoming mail…")).toBeTruthy();
  await report({ state: "login_required", code: "login_refused" });
  expect(await screen.findByText(/^Turn on IMAP/)).toBeTruthy();
  expect(onClose).not.toHaveBeenCalled();

  fireEvent.click(
    screen.getByRole("button", { name: "Sign in with Microsoft", description: /^Access: / }),
  );
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent("action_reauthorize")).toEqual([{ accountId: 7 }]);
  expect(sent("action_add_oauth_account")).toHaveLength(1);
});

test("the dialog closes when a new Microsoft account works or has another problem", async () => {
  for (const status of [
    { state: "syncing", code: null },
    { state: "retrying", code: "server_unreachable" },
    { state: "login_required", code: null },
  ] satisfies AccountStatus[]) {
    const { onClose, report, unmount } = open(microsoft, [7]);
    enterAddress("a@outlook.com");
    fireEvent.click(await screen.findByRole("button", { name: "Sign in with Microsoft" }));
    await screen.findByText("Checking incoming mail…");
    expect(onClose).not.toHaveBeenCalled();
    await report(status);
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(screen.queryByText(/IMAP/)).toBeNull();
    unmount();
  }
});

test("an invalid address is explained", async () => {
  open({ code: "invalid_address" });
  enterAddress("nonsense");
  expect((await screen.findByRole("alert")).textContent).toBe("Invalid email address");
});

test("a known provider only needs the password", async () => {
  const { sent, onClose } = open(known, [7]);
  enterAddress("a@gmx.de");
  await enterPassword();
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent("action_add_password_account")).toEqual([
    {
      input: {
        email: "a@gmx.de",
        displayName: null,
        loginName: null,
        password: "secret",
        imap: { host: "imap.gmx.net", port: 993, tls: "implicit" },
        smtp: { host: "smtp.gmx.net", port: 587, tls: "starttls" },
        checkOutgoing: true,
      },
    },
  ]);
});

test("a refused login shows the reason, and keeps what was entered", async () => {
  const { onClose } = open(known, [{ code: "login_refused", serverText: "Turn on IMAP" }]);
  enterAddress("a@gmx.de");
  await enterPassword();
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain("Authentication failed");
  expect(alert.textContent).toContain("App password may be required");
  expect(alert.textContent).not.toContain("Turn on IMAP");
  expect((screen.getByLabelText("Password") as HTMLInputElement).value).toBe("secret");
  expect(screen.queryByRole("button", { name: /^Skip sending test/ })).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
});

test("an error comes into view, and the focus back to where it was", async () => {
  const seen: (string | null)[] = [];
  const scroll = vi.fn(function (this: Element) {
    seen.push(this.textContent);
  });
  Element.prototype.scrollIntoView = scroll;
  open(known, [{ code: "login_refused" }, { code: "login_refused" }]);
  enterAddress("a@gmx.de");
  for (const times of [1, 2]) {
    const password = await screen.findByLabelText("Password");
    password.focus();
    await enterPassword();
    // As browsers do with what is disabled.
    password.blur();
    await waitFor(() => expect(seen).toHaveLength(times));
    expect(seen.at(-1)).toContain("Authentication failed");
    expect(document.activeElement).toBe(password);
  }
});

test("if only sending fails, the account can be added anyway", async () => {
  const { sent, onClose } = open(known, [{ code: "outgoing_unreachable" }, 7]);
  enterAddress("a@gmx.de");
  await enterPassword();
  fireEvent.click(await screen.findByRole("button", { name: "Skip sending test and add" }));
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  const inputs = sent("action_add_password_account") as { input: { checkOutgoing: boolean } }[];
  expect(inputs.map(({ input }) => input.checkOutgoing)).toEqual([true, false]);
});

test("a server of Google entered by hand leads to the browser", async () => {
  const { sent } = open(guessed, [{ code: "oauth_required", provider: "gmail" }]);
  enterAddress("a@example.com");
  const server = (await screen.findAllByLabelText("Server"))[0] as HTMLInputElement;
  fireEvent.change(server, { target: { value: "imap.gmail.com" } });
  await enterPassword();
  expect(await screen.findByText("Google requires browser sign-in")).toBeTruthy();
  expect(screen.getByRole("button", { name: "Sign in with Google" })).toBeTruthy();
  expect(document.querySelector("input")).toBeNull();
  expect(sent("action_add_oauth_account")).toEqual([]);
});

test("unknown domains can choose the browser, and can start it again", async () => {
  const { sent, onClose, report } = open(guessed, ["wait", 7]);
  enterAddress("me@company.example");
  fireEvent.click(await screen.findByRole("button", { name: "Sign in with Microsoft" }));
  fireEvent.click(await screen.findByRole("button", { name: "Sign in with Microsoft" }));
  expect(await screen.findByText("Waiting for browser sign-in…")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Reopen browser" }));
  await screen.findByText("Checking incoming mail…");
  await report({ state: "syncing", code: null });
  await waitFor(() => expect(onClose).toHaveBeenCalled());
  expect(sent("action_add_oauth_account")).toHaveLength(2);
});

test("a test can be cancelled, and ends with the dialog", async () => {
  const { sent, unmount } = open(known, ["wait", "wait"]);
  enterAddress("a@gmx.de");
  await enterPassword();
  expect(await screen.findByText("Testing connection…")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(sent("action_cancel_attempt")).toHaveLength(1);
  // Cancelling is not an error to report.
  await waitFor(() => expect(screen.getByRole("button", { name: "Back" })).toBeTruthy());
  expect(screen.queryByRole("alert")).toBeNull();

  fireEvent.click(screen.getByRole("button", { name: "Test and add" }));
  unmount();
  expect(sent("action_cancel_attempt")).toHaveLength(2);
});

test("a test ends as soon as the dialog starts to close", async () => {
  // With animations, the form is still there for a moment.
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  const { sent, onClose, unmount } = open(known, ["wait"]);
  enterAddress("a@gmx.de");
  await enterPassword();
  await screen.findByText("Testing connection…");
  fireEvent(screen.getByRole("dialog"), new Event("cancel", { cancelable: true }));
  expect(sent("action_cancel_attempt")).toHaveLength(1);
  expect(onClose).not.toHaveBeenCalled();
  expect(screen.getByRole("dialog")).toBeTruthy();
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  unmount();
  expect(sent("action_cancel_attempt")).toHaveLength(1);
  vi.unstubAllGlobals();
});
