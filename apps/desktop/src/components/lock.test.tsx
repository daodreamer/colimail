import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App, Frame } from "../App";
import type { Protection } from "../bindings/Protection";
import { reloadSettings } from "../settings";
import { OPENED_EVENT } from "./lock";
import { SettingsDialog } from "./settings-dialog";

const SECRET = "correct horse";

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  vi.useRealTimers();
  cleanup();
  // The application stops listening asynchronously, which needs the mocks.
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

type Call = { command: string; args: unknown };

/** Answers as Rust does. `answer` decides what the commands that take a password do. */
function serve(
  protection: Protection,
  answer: (command: string, args: Record<string, string>) => unknown = () => null,
) {
  const calls: Call[] = [];
  mockIPC(
    (command, args) => {
      calls.push({ command, args });
      switch (command) {
        case "query_app_version":
          return "1.2.3";
        case "query_protection":
          return { ...protection };
        case "query_user_session":
          return { state: "signed_out" };
        case "query_preferences":
          return { notify: true, notifyDetails: true, checkUpdates: true, showPictures: true };
        case "query_templates":
        case "query_trusted_senders":
          return [];
        case "query_quitting":
        case "query_autostart":
          return false;
        case "query_start_problem":
        case "action_take_target":
        case "action_use_language":
        case "action_request_quit":
          return null;
        case "query_accounts":
        case "query_outbox":
        case "query_stray_drafts":
        case "query_failures":
        case "query_saves":
          return [];
      }
      if (/^action_(unlock|start_over|.*_master_password)$/.test(command)) {
        return answer(command, args as Record<string, string>);
      }
      throw new Error(`unexpected command ${command}`);
    },
    { shouldMockEvents: true },
  );
  return calls;
}

const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });

const field = (label: string) => screen.getByLabelText<HTMLInputElement>(label);

function type(label: string, value: string) {
  fireEvent.change(field(label), { target: { value } });
}

/** Neither the page nor what the queries keep has the password. */
function expectForgotten(queries: QueryClient) {
  for (const input of document.querySelectorAll("input")) {
    expect(input.value).not.toContain(SECRET);
    expect(input.getAttribute("value") ?? "").not.toContain(SECRET);
  }
  expect(document.body.innerHTML).not.toContain(SECRET);
  const kept = queries.getQueryCache().getAll().map(({ state }) => state);
  const changes = queries.getMutationCache().getAll().map(({ state }) => state);
  expect(JSON.stringify([kept, changes, { ...localStorage }])).not.toContain(SECRET);
}

test("a locked window shows nothing else, and the mail once it is unlocked", async () => {
  const protection = { locked: true, hasPassword: true, waitSeconds: 0 };
  const calls = serve(protection, (_, { password }) => {
    if (password !== SECRET) {
      throw { code: "wrong_password" };
    }
    protection.locked = false;
    return null;
  });
  const queries = client();
  render(<App client={queries} />);
  await screen.findByRole("heading", { name: "Colimail is locked" });
  expect(document.activeElement).toBe(field("Master password"));

  // There is nothing to send yet.
  fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
  expect((await screen.findByRole("alert")).textContent).toBe("Password is empty");
  type("Master password", `not ${SECRET}`);
  fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
  expect(await screen.findByText("Wrong master password")).toBeTruthy();
  expectForgotten(queries);
  expect(document.activeElement).toBe(field("Master password"));
  // Nothing asks for data that Rust cannot have.
  expect(new Set(calls.map(({ command }) => command))).toEqual(
    new Set(["query_app_version", "query_start_problem", "query_protection", "action_unlock"]),
  );

  type("Master password", SECRET);
  fireEvent.submit(field("Master password").form as HTMLFormElement);
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
  expect(screen.queryByLabelText("Master password")).toBeNull();
  expectForgotten(queries);
});

test("a window that was opened while another one unlocked follows", async () => {
  const protection = { locked: true, hasPassword: true, waitSeconds: 0 };
  serve(protection);
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Colimail is locked" });
  protection.locked = false;
  await act(() => emit(OPENED_EVENT));
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
});

test("after too many wrong passwords the window counts down", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const protection = { locked: true, hasPassword: true, waitSeconds: 0 };
  const calls = serve(protection, () => {
    protection.waitSeconds = 10;
    throw { code: "wrong_password" };
  });
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Colimail is locked" });
  const unlock = () => screen.getByRole<HTMLButtonElement>("button", { name: "Unlock" });
  type("Master password", SECRET);
  fireEvent.click(unlock());
  expect(await screen.findByText(/^Retry available in (10|9) s$/)).toBeTruthy();
  expect(unlock().disabled).toBe(true);
  // Enter does not get around it.
  type("Master password", SECRET);
  fireEvent.submit(field("Master password").form as HTMLFormElement);
  expect(calls.filter(({ command }) => command === "action_unlock")).toHaveLength(1);

  await act(() => vi.advanceTimersByTimeAsync(5000));
  expect(screen.getByText(/^Retry available in [3-5] s$/)).toBeTruthy();
  await act(() => vi.advanceTimersByTimeAsync(6000));
  expect(screen.queryByText(/Retry available/)).toBeNull();
  expect(unlock().disabled).toBe(false);
});

test("starting over needs two decisions", async () => {
  const protection = { locked: true, hasPassword: true, waitSeconds: 0 };
  const calls = serve(protection, () => {
    protection.locked = false;
    protection.hasPassword = false;
    return null;
  });
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Colimail is locked" });
  expect(screen.queryByRole("button", { name: /^Delete local data/ })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Forgot password?" }));
  fireEvent.click(screen.getByRole("button", { name: /^Delete local data/ }));
  const dialog = within(screen.getByRole("dialog"));
  const confirm = dialog.getByRole<HTMLButtonElement>("button", { name: "Delete everything" });
  expect(confirm.disabled).toBe(true);
  fireEvent.click(confirm);
  expect(calls.some(({ command }) => command === "action_start_over")).toBe(false);
  fireEvent.click(dialog.getByRole("checkbox"));
  fireEvent.click(confirm);
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
});

test("the password is set, changed and removed in the settings", async () => {
  const protection = { locked: false, hasPassword: false, waitSeconds: 0 };
  let failure: string | null = null;
  const calls = serve(protection, (command) => {
    if (failure !== null) {
      throw { code: failure };
    }
    protection.hasPassword = command !== "action_remove_master_password";
    return null;
  });
  const queries = client();
  const onClose = vi.fn();
  render(
    <Frame client={queries}>
      <SettingsDialog
        onAddAccount={onClose}
        onManageAccount={onClose}
        onEditSignature={onClose}
        onTemplate={onClose}
        onClose={onClose}
      />
    </Frame>,
  );
  const sent = () => calls.filter(({ command }) => command.endsWith("_master_password"));
  const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

  await screen.findByRole("button", { name: "Set master password…" });
  press("Set master password…");
  expect(screen.getByText("Cannot be recovered if forgotten")).toBeTruthy();
  type("New master password", "1234567");
  type("Confirm new password", "1234567");
  press("Set password");
  expect(screen.getByRole("alert").textContent).toBe("Password shorter than 8 characters");
  type("New master password", SECRET);
  type("Confirm new password", `${SECRET}!`);
  press("Set password");
  expect(screen.getByRole("alert").textContent).toBe("Passwords do not match");
  expect(sent()).toEqual([]);
  type("Confirm new password", SECRET);
  press("Set password");
  await screen.findByRole("button", { name: "Change…" });
  // The settings stay open.
  expect(onClose).not.toHaveBeenCalled();
  expectForgotten(queries);

  press("Change…");
  type("Current master password", SECRET);
  type("New master password", `new ${SECRET}`);
  type("Confirm new password", `new ${SECRET}`);
  failure = "wrong_password";
  press("Change password");
  expect(await screen.findByText("Wrong master password")).toBeTruthy();
  expectForgotten(queries);
  failure = null;
  type("Current master password", SECRET);
  type("New master password", `new ${SECRET}`);
  type("Confirm new password", `new ${SECRET}`);
  press("Change password");
  await waitFor(() => expect(screen.queryByLabelText("Current master password")).toBeNull());

  press("Remove…");
  type("Current master password", `new ${SECRET}`);
  press("Remove password");
  await screen.findByRole("button", { name: "Set master password…" });
  const change = { current: SECRET, password: `new ${SECRET}` };
  expect(sent()).toEqual([
    { command: "action_set_master_password", args: { password: SECRET } },
    { command: "action_change_master_password", args: change },
    { command: "action_change_master_password", args: change },
    { command: "action_remove_master_password", args: { current: `new ${SECRET}` } },
  ]);
});
