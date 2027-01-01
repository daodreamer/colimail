import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";

import { I18nProvider } from "@/i18n";

import { AccountDialog, BrowserLogin } from "./account-form";

afterEach(() => {
  cleanup();
  clearMocks();
});

type Props = Partial<Parameters<typeof BrowserLogin<void>>[0]> & { language?: "en" | "zh" };

/** Opens the dialog. Returns the addresses that were opened in the browser, which can `refuse`. */
function open({ language = "en", ...props }: Props = {}, refuse = false) {
  const opened: unknown[] = [];
  const cancelled = vi.fn();
  mockIPC((command, args) => {
    if (command === "action_open_link") {
      opened.push((args as { address: string }).address);
      if (refuse) {
        throw { code: "file_failed" };
      }
    } else if (command === "action_cancel_attempt") {
      cancelled();
    }
    return null;
  });
  render(
    <I18nProvider language={language}>
      <AccountDialog title="Account" onClose={() => {}}>
        {() => (
          <BrowserLogin
            provider="gmail"
            signIn={() => new Promise<void>(() => {})}
            onDone={() => {}}
            leave={{ label: "Leave", onClick: () => {} }}
            {...props}
          />
        )}
      </AccountDialog>
    </I18nProvider>,
  );
  return { opened, cancelled };
}

test("the button of each provider says what it gives access to, with the privacy policy", async () => {
  for (const provider of ["gmail", "outlook"] as const) {
    for (const [language, signIn, access, policy, page] of [
      [
        "en",
        /^Sign in with/,
        "Access: email address and all mail, to read, send, organize and delete. Stored only on this computer.",
        "Privacy policy",
        "https://colimail.net/privacy/",
      ],
      [
        "zh",
        /^用 .+ 登录$/,
        "授权内容：邮箱地址和全部邮件，用于收发、整理和删除。仅保存在本机。",
        "隐私政策",
        "https://colimail.net/cn/privacy/",
      ],
    ] as const) {
      const { opened } = open({ provider, language });
      const button = screen.getByRole("button", { name: signIn, description: access });
      // Both stay in view, whatever else the dialog has.
      const actions = button.closest("[data-actions]");
      expect(actions?.contains(screen.getByText(access))).toBe(true);
      const link = screen.getByRole("button", { name: policy });
      expect(actions?.contains(link)).toBe(true);
      expect(link.tabIndex).toBe(0);
      fireEvent.click(link);
      await waitFor(() => expect(opened).toEqual([page]));
      cleanup();
    }
  }
});

test("the privacy policy does not disturb a login, which still says what it is for", async () => {
  const { opened, cancelled } = open();
  fireEvent.click(screen.getByRole("button", { name: "Sign in with Google" }));
  await screen.findByText("Waiting for browser sign-in…");
  fireEvent.click(screen.getByRole("button", { name: "Privacy policy" }));
  await waitFor(() => expect(opened).toHaveLength(1));
  screen.getByText("Waiting for browser sign-in…");
  screen.getByRole("button", { name: "Reopen browser", description: /^Access: / });
  expect(cancelled).not.toHaveBeenCalled();
});

test("says if the privacy policy cannot be opened, until something else is tried", async () => {
  open({}, true);
  fireEvent.click(screen.getByRole("button", { name: "Privacy policy" }));
  await screen.findByRole("alert");
  fireEvent.click(screen.getByRole("button", { name: "Sign in with Google" }));
  await screen.findByText("Waiting for browser sign-in…");
  expect(screen.queryByRole("alert")).toBeNull();
});
