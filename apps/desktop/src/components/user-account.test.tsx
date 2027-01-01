import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { I18nProvider } from "@/i18n";
import type { Language } from "@/settings";

import {
  DeleteUserDialog,
  forgetCodes,
  SignInDialog,
  USER_EVENT,
  UserAccount,
  type UserQuestion,
} from "./user-account";

// A busy computer takes several times as long.
vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

const EMAIL = "me@example.com";

/** Like Rust: who is signed in, and what the server says next. */
let user: string | null;
let calls: { command: string; args: unknown }[];
/** The answers to commands, one after the other. By default they succeed. */
let answers: Record<string, (() => unknown)[]>;
/** Ends the wait for the browser. */
let browser: { finish: () => void; fail: (code: string) => void } | null;

const refuse = (code: string) => () => {
  throw { code, serverText: null, provider: null };
};
const sent = (command: string) =>
  calls.filter((call) => call.command === command).map(({ args }) => args);
const change = (next: string | null) => {
  user = next;
  void emit(USER_EVENT);
};

beforeEach(() => {
  user = null;
  calls = [];
  answers = {};
  browser = null;
  forgetCodes();
  mockIPC(
    (command, args) => {
      if (command === "query_user_session") {
        return answers[command]?.shift()?.() ?? (user ? { state: "signed_in", email: user } : { state: "signed_out" });
      }
      calls.push({ command, args });
      const answer = answers[command]?.shift();
      if (answer) {
        return answer();
      }
      switch (command) {
        case "action_sign_in_with_code":
          change((args as { email: string }).email);
          return null;
        case "action_sign_in_with_google":
          return new Promise<null>((resolve, reject) => {
            browser = {
              finish: () => {
                browser = null;
                change(EMAIL);
                resolve(null);
              },
              fail: (code) => {
                browser = null;
                reject({ code, serverText: null, provider: null });
              },
            };
          });
        case "action_cancel_sign_in":
          browser?.fail("cancelled");
          return null;
        case "action_sign_out":
        case "action_delete_user":
          change(null);
          return null;
        default:
          return null;
      }
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  vi.useRealTimers();
  cleanup();
  // It stops listening asynchronously, which needs the mocks.
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
});

/** What the window does with the group and its dialogs. */
function Window() {
  const [question, setQuestion] = useState<UserQuestion | null>(null);
  const close = () => setQuestion(null);
  return (
    <>
      <UserAccount question={question} onAsk={setQuestion} />
      {question?.kind === "sign-in" && <SignInDialog onClose={close} />}
      {question?.kind === "delete" && <DeleteUserDialog email={question.email} onClose={close} />}
    </>
  );
}

function open(language: Language = "en") {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <I18nProvider language={language}>
        <Window />
      </I18nProvider>
    </QueryClientProvider>,
  );
}

/** The one in the dialog, if there is one. */
const button = (name: string) =>
  screen.getAllByRole<HTMLButtonElement>("button", { name }).at(-1) as HTMLButtonElement;
const press = (name: string) => fireEvent.click(button(name));
const address = () => screen.getByLabelText<HTMLInputElement>("Email address");
const code = () => screen.getByLabelText<HTMLInputElement>("6-digit code");
const put = (input: HTMLInputElement, value: string) => fireEvent.change(input, { target: { value } });
const isClosed = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

async function start() {
  fireEvent.click(await screen.findByRole("button", { name: "Sign in" }));
  await screen.findByRole("dialog", { name: "Sign in to Colimail" });
}

async function askForCode(email = EMAIL) {
  put(address(), email);
  press("Send code");
  await screen.findByText(`Sent to ${email}`);
}

test("signs in with a code, which is sent as soon as it is complete", async () => {
  open();
  await screen.findByText("Optional, all features work without it");
  await start();
  await askForCode();
  expect(sent("action_request_code")).toEqual([{ email: EMAIL }]);
  expect(document.activeElement).toBe(code());
  put(code(), "12345");
  expect(button("Sign in").disabled).toBe(true);
  expect(sent("action_sign_in_with_code")).toEqual([]);
  put(code(), "123456");
  await isClosed();
  expect(sent("action_sign_in_with_code")).toEqual([{ email: EMAIL, code: "123456" }]);
  await screen.findByText(EMAIL);
  // The button that has opened the dialog is gone.
  await waitFor(() => expect(document.activeElement).toBe(button("Sign out")));
});

test("takes a code as people paste it", async () => {
  for (const pasted of ["123 456", "123-456", " 123456\n", "Colimail code: 123456", "１２３４５６"]) {
    const { unmount } = open();
    await start();
    await askForCode();
    expect(code().maxLength).toBe(-1);
    put(code(), pasted);
    await isClosed();
    expect(sent("action_sign_in_with_code").at(-1)).toEqual({ email: EMAIL, code: "123456" });
    unmount();
    user = null;
  }
});

test("a wrong code can be replaced, and is not sent again by itself", async () => {
  answers.action_sign_in_with_code = [
    refuse("sign_in_code_rejected"),
    refuse("sign_in_unreachable"),
  ];
  open();
  await start();
  await askForCode();
  put(code(), "000000");
  expect((await screen.findByRole("alert")).textContent).toBe("Code is wrong or expired");
  expect(document.activeElement).toBe(code());
  expect([code().selectionStart, code().selectionEnd]).toEqual([0, 6]);
  put(code(), "0000001");
  expect(sent("action_sign_in_with_code")).toHaveLength(1);

  put(code(), "123456");
  await screen.findByText("Colimail service cannot be reached");
  // The code is still right.
  press("Sign in");
  await isClosed();
  expect(sent("action_sign_in_with_code")).toHaveLength(3);
});

test("what the server says about an address is explained", async () => {
  open();
  await start();
  for (const [problem, text] of [
    ["invalid_address", "Invalid email address"],
    ["sign_in_too_often", "Too many requests, try again later"],
    ["sign_in_mail_not_sent", "Code could not be sent"],
    ["sign_in_failed", "Code could not be sent"],
    ["sign_in_unreachable", "Colimail service cannot be reached"],
  ] as const) {
    answers.action_request_code = [refuse(problem)];
    put(address(), "x");
    press("Send code");
    await waitFor(() => expect(screen.getByRole("alert").textContent).toBe(text));
    expect(address().value).toBe("x");
  }
});

test("another code can be sent after a minute, also if the dialog was closed", async () => {
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
  const pass = (seconds: number) => act(() => vi.advanceTimersByTime(seconds * 1000));
  open();
  await start();
  await askForCode();
  expect(button("Resend (60 s)").disabled).toBe(true);
  pass(20);
  expect(button("Resend (40 s)").disabled).toBe(true);

  press("Cancel");
  await isClosed();
  pass(15);
  await start();
  // The code can still be entered.
  screen.getByText(`Sent to ${EMAIL}`);
  expect(button("Resend (25 s)").disabled).toBe(true);
  await waitFor(() => expect(document.activeElement).toBe(code()));
  pass(24);
  button("Resend (1 s)");
  pass(1);
  put(code(), "123");
  press("Resend");
  await screen.findByRole("button", { name: "Resend (60 s)" });
  expect(code().value).toBe("");
  expect(document.activeElement).toBe(code());
  expect(sent("action_request_code")).toHaveLength(2);

  // An hour later, no code is valid.
  press("Cancel");
  await isClosed();
  pass(3600);
  await start();
  expect(address().value).toBe("");
});

test("another address gets its code at once, and the first one is remembered", async () => {
  open();
  await start();
  await askForCode();
  press("Change email");
  expect(address().value).toBe(EMAIL);
  expect(document.activeElement).toBe(address());
  await askForCode("other@example.com");
  press("Change email");
  // The server would refuse to send another one so soon.
  put(address(), " ME@example.com");
  press("Send code");
  await screen.findByText(`Sent to ${EMAIL}`);
  expect(sent("action_request_code")).toEqual([{ email: EMAIL }, { email: "other@example.com" }]);
  put(code(), "123456");
  await isClosed();
  expect(sent("action_sign_in_with_code")).toEqual([{ email: EMAIL, code: "123456" }]);

  // A code that was used is not asked for again.
  fireEvent.click(await screen.findByRole("button", { name: "Sign out" }));
  await start();
  expect(address().value).toBe("");
});

test("waits for the browser, which can be opened again", async () => {
  open();
  await start();
  press("Sign in with Google");
  await screen.findByText("Waiting for browser sign-in…");
  await waitFor(() => expect(browser).not.toBeNull());
  press("Reopen browser");
  await waitFor(() => expect(sent("action_sign_in_with_google")).toHaveLength(2));
  await waitFor(() => expect(browser).not.toBeNull());
  // The first one was cancelled, which is no news.
  expect(screen.queryByRole("alert")).toBeNull();
  browser?.finish();
  await isClosed();
  await screen.findByText(EMAIL);
});

test("closing the dialog cancels what it waits for", async () => {
  open();
  await start();
  press("Sign in with Google");
  await waitFor(() => expect(browser).not.toBeNull());
  press("Cancel");
  await waitFor(() => expect(browser).toBeNull());
  await isClosed();
  expect(calls.at(-1)?.command).toBe("action_cancel_sign_in");

  // Also while the server checks a code.
  answers.action_sign_in_with_code = [() => new Promise(() => {})];
  await start();
  await askForCode();
  put(code(), "123456");
  await waitFor(() => expect(sent("action_sign_in_with_code")).toHaveLength(1));
  press("Cancel");
  await waitFor(() => expect(calls.at(-1)?.command).toBe("action_cancel_sign_in"));
});

test("nothing starts after the dialog was closed", async () => {
  let go = () => {};
  answers.action_cancel_sign_in = [() => new Promise<void>((resolve) => (go = resolve))];
  open();
  await start();
  press("Sign in with Google");
  await waitFor(() => expect(sent("action_cancel_sign_in")).toHaveLength(1));
  press("Cancel");
  await isClosed();
  go();
  // Whatever would follow has had its turn when another sign-in is done.
  await start();
  await askForCode();
  expect(sent("action_sign_in_with_google")).toEqual([]);
});

test("asking for a code ends the wait for the browser", async () => {
  open();
  await start();
  press("Sign in with Google");
  await waitFor(() => expect(browser).not.toBeNull());
  await askForCode();
  expect(browser).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a sign-in that was too late to be cancelled closes the dialog", async () => {
  open();
  await start();
  await askForCode();
  act(() => change(EMAIL));
  await isClosed();
  await screen.findByText(EMAIL);
});

test("another login in the browser is not disturbed", async () => {
  answers.action_sign_in_with_google = [refuse("mail_sign_in_running")];
  open();
  await start();
  press("Sign in with Google");
  await screen.findByText("Another sign-in is in progress");
  button("Sign in with Google");
});

test("the privacy policy is opened in the language of the interface", async () => {
  for (const [language, signIn, policy, page] of [
    ["en", "Sign in", "Privacy policy", "https://colimail.net/privacy/"],
    ["zh", "登录", "隐私政策", "https://colimail.net/cn/privacy/"],
  ] as const) {
    const { unmount } = open(language);
    fireEvent.click(await screen.findByRole("button", { name: signIn }));
    fireEvent.click(await screen.findByRole("button", { name: policy }));
    await waitFor(() => expect(sent("action_open_link").at(-1)).toEqual({ address: page }));
    unmount();
  }
});

test("signs out, or says why not", async () => {
  user = EMAIL;
  answers.action_sign_out = [refuse("keyring_failed")];
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Sign out" }));
  await screen.findByText("System keyring error");
  screen.getByText(EMAIL);
  press("Sign out");
  const again = await screen.findByRole("button", { name: "Sign in" });
  await waitFor(() => expect(document.activeElement).toBe(again));
  expect(screen.queryByRole("alert")).toBeNull();
});

test("deletes the account after asking", async () => {
  user = EMAIL;
  answers.action_delete_user = [refuse("sign_in_unreachable"), refuse("sign_in_failed")];
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Delete account" }));
  await screen.findByRole("dialog", { name: `Delete Colimail account ${EMAIL}?` });
  screen.getByText("Mailboxes and mail on this computer are kept");
  await waitFor(() => expect(document.activeElement).toBe(button("Cancel")));
  expect(sent("action_delete_user")).toEqual([]);
  press("Delete account");
  await screen.findByText("Colimail service cannot be reached");
  press("Delete account");
  await screen.findByText("Account could not be deleted");
  press("Delete account");
  await isClosed();
  await waitFor(() => expect(document.activeElement).toBe(button("Sign in")));
});

test("a session that the server has ended is said, and can be replaced", async () => {
  user = EMAIL;
  answers.action_delete_user = [
    () => {
      change(null);
      refuse("signed_out")();
    },
  ];
  open();
  fireEvent.click(await screen.findByRole("button", { name: "Delete account" }));
  await screen.findByRole("dialog");
  press("Delete account");
  await screen.findByText("Sign-in required");
  expect(screen.queryByRole("button", { name: "Delete account" })).toBeNull();
  press("Close");
  await isClosed();
  await start();
});

test("without the session there is only the reason", async () => {
  answers.query_user_session = [refuse("locked")];
  open();
  expect((await screen.findByRole("alert")).textContent).toBe("Colimail locked");
  expect(screen.queryByRole("button")).toBeNull();
});
