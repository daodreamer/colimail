import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App, Frame } from "../App";
import type { DraftContent } from "../bindings/DraftContent";
import type { StartProblem } from "../bindings/StartProblem";
import { Compose } from "../compose/Compose";
import { CLOSE_EVENT } from "../compose/closing";
import { composeRecovery } from "../compose/recovery";
import { SAVE_AGAIN_MS } from "../compose/saver";
import { placesOf } from "../page-errors";
import { keys } from "../queries";
import { reloadSettings, updateSettings } from "../settings";
import { ErrorBoundary } from "./error-boundary";

const SECRET = "Zebra invoice";

let calls: { command: string; args: unknown }[];
let problem: StartProblem | null;
let isLocked: boolean;
let save: (content: DraftContent) => unknown;
let onExport: () => unknown;
const callsOf = (command: string) =>
  calls.filter((call) => call.command === command).map((call) => call.args);
const draft = { messageId: 5, upload: "waiting", code: null, isDetached: false, size: 1, maxSize: 1e8 };

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  // React reports what the boundary has caught.
  vi.spyOn(console, "error").mockImplementation(() => {});
  calls = [];
  problem = null;
  isLocked = false;
  save = () => draft;
  onExport = () => true;
  mockIPC(
    (command, args) => {
      calls.push({ command, args });
      switch (command) {
        case "query_app_version":
          return "1.2.3";
        case "query_start_problem":
          return problem;
        case "query_protection":
          return { locked: isLocked, hasPassword: isLocked, waitSeconds: 0 };
        case "query_accounts":
          return [
            {
              id: 1,
              email: "a@example.com",
              displayName: null,
              provider: "other",
              status: { state: "up_to_date", code: null },
            },
          ];
        case "query_composition":
          return { kind: "new", accountId: 1 };
        case "query_draft_state":
          return { ...draft, messageId: null };
        case "action_save_draft":
          return save((args as { content: DraftContent }).content);
        case "action_export_logs":
          return onExport();
        case "action_start_file":
          return "file";
        case "query_quitting":
          return false;
        case "query_folders":
        case "query_outbox":
        case "query_stray_drafts":
        case "query_failures":
        case "query_saves":
          return [];
        case "query_messages":
          return { rows: [], total: 0 };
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
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

const newClient = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });

async function openCompose() {
  const client = newClient();
  render(
    <ErrorBoundary recovery={composeRecovery}>
      <Frame client={client}>
        <Compose />
      </Frame>
    </ErrorBoundary>,
  );
  await screen.findByRole("option", { name: "a@example.com" });
  const editor = screen.getByRole("textbox", { name: "Message text" });
  // The editor listens to the page.
  editor.innerHTML = `<p>${SECRET} text</p>`;
  await act(() => new Promise((resolve) => setTimeout(resolve, 20)));
  return client;
}

/** Gives the window something that it cannot show. */
const breakCompose = (client: QueryClient) =>
  act(async () => {
    client.setQueryData(keys.accounts, [null]);
  });

test("the main window says that something is wrong and can be loaded again", async () => {
  const client = newClient();
  const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
  render(<App client={client} />);
  await waitFor(() => expect(callsOf("query_accounts")).not.toHaveLength(0));
  await waitFor(() => expect(client.getQueryData(keys.accounts)).toBeDefined());
  await act(async () => {
    client.setQueryData(keys.accounts, [null]);
  });
  await screen.findByRole("heading", { name: "Application error" });
  expect(screen.getByRole("alert").textContent).toBe("Application error");
  expect(document.activeElement).toBe(button("Reload"));
  // There is nobody who could show a menu, so the browser must not ask for one.
  expect(fireEvent.contextMenu(screen.getByRole("heading"))).toBe(false);
  fireEvent.click(button("Reload"));
  expect(reload).toHaveBeenCalledOnce();
  const [report] = callsOf("action_report_page_error") as { error: { name: string } }[];
  expect(report?.error).toMatchObject({ name: "TypeError", code: null, isFatal: true });
});

test("the window for the password does not stay empty either", async () => {
  isLocked = true;
  const client = newClient();
  render(<App client={client} />);
  await screen.findByRole("heading", { name: "Colimail is locked" });
  act(() => updateSettings({ language: "zh" }));
  class Unreadable {
    get locked(): boolean {
      throw new TypeError(SECRET);
    }
  }
  await act(async () => {
    client.setQueryData(keys.protection, new Unreadable());
  });
  await screen.findByRole("heading", { name: "程序错误" });
  expect(screen.getByRole("alert").textContent).toBe("程序错误");
  expect(button("导出日志…")).toBeTruthy();
});

test("an error in an effect is caught as well", async () => {
  const { useEffect } = await import("react");
  function Broken() {
    useEffect(() => {
      throw new RangeError(SECRET);
    }, []);
    return "content";
  }
  render(
    <ErrorBoundary>
      <Broken />
    </ErrorBoundary>,
  );
  await screen.findByRole("heading", { name: "Application error" });
  expect(document.body.textContent).not.toContain(SECRET);
  expect(JSON.stringify(callsOf("action_report_page_error"))).not.toContain(SECRET);
});

test("what was written last is saved before the window can be loaded again", async () => {
  const client = await openCompose();
  let finish: (state: unknown) => void = () => {};
  save = () => new Promise((resolve) => (finish = resolve));
  fireEvent.change(screen.getByRole("textbox", { name: "Subject" }), { target: { value: SECRET } });
  await breakCompose(client);
  await screen.findByText("Saving…");
  expect(button("Reload").disabled).toBe(true);
  await waitFor(() => expect(callsOf("action_save_draft")).toHaveLength(1));
  const [saved] = callsOf("action_save_draft") as { content: DraftContent }[];
  expect(saved?.content).toMatchObject({ subject: SECRET, html: `<p>${SECRET} text</p>` });

  // Closing the window waits for that.
  await act(() => emit(CLOSE_EVENT));
  expect(callsOf("action_close_composition")).toHaveLength(0);
  await act(async () => finish(draft));
  await screen.findByText("Saved as draft");
  expect(button("Reload").disabled).toBe(false);
  await waitFor(() => expect(callsOf("action_close_composition")).toHaveLength(1));
  expect(JSON.stringify(callsOf("action_report_page_error"))).not.toContain(SECRET);
});

test("a message that cannot be saved is kept, and saved when that works again", async () => {
  const client = await openCompose();
  save = () => Promise.reject({ code: "store_failed" });
  fireEvent.change(screen.getByRole("textbox", { name: "Subject" }), { target: { value: SECRET } });
  vi.useFakeTimers({ shouldAdvanceTime: true });
  await breakCompose(client);
  await screen.findByText("Save failed, do not close the window");
  expect(button("Reload").disabled).toBe(true);
  await act(() => emit(CLOSE_EVENT));
  expect(callsOf("action_close_composition")).toHaveLength(0);

  save = () => draft;
  const before = callsOf("action_save_draft").length;
  await act(() => vi.advanceTimersByTimeAsync(SAVE_AGAIN_MS + 100));
  await screen.findByText("Saved as draft");
  const later = callsOf("action_save_draft").slice(before) as { content: DraftContent }[];
  // The editor is long gone.
  expect(later[0]?.content).toMatchObject({ subject: SECRET, html: `<p>${SECRET} text</p>` });
  expect(callsOf("action_close_composition")).toHaveLength(1);
});

test("the export says what is in it, and whether it has worked", async () => {
  problem = { code: "key_missing", dataDir: "D:\\mail" };
  render(<App client={newClient()} />);
  await screen.findByRole("heading", { name: "Cannot open mail data" });
  fireEvent.click(button("Export logs…"));
  const dialog = screen.getByRole("dialog", { name: "Export logs" });
  expect(dialog.textContent).toContain("No mail content or passwords");
  expect(callsOf("action_export_logs")).toHaveLength(0);

  // Cancelled, failed and saved.
  onExport = () => false;
  fireEvent.click(button("Save…"));
  await waitFor(() => expect(button("Save…").ariaDisabled).not.toBe("true"));
  expect(screen.queryByText("Logs saved")).toBeNull();
  onExport = () => Promise.reject({ code: "file_failed" });
  fireEvent.click(button("Save…"));
  await screen.findByText("Save failed: File access failed");
  onExport = () => true;
  fireEvent.click(button("Save…"));
  await screen.findByText("Logs saved");
  expect(screen.queryByText(/^Save failed/)).toBeNull();
});

test("data that cannot be opened is explained, and nothing else is asked for", async () => {
  problem = { code: "key_missing", dataDir: "D:\\mail" };
  render(<App client={newClient()} />);
  await screen.findByText("Data key not found in system keyring");
  expect(screen.getByText("D:\\mail")).toBeTruthy();
  expect(document.activeElement).toBe(button("Retry"));
  fireEvent.click(button("Retry"));
  expect(callsOf("action_restart")).toHaveLength(1);
  fireEvent.click(button("Quit Colimail"));
  expect(callsOf("action_request_quit")).toHaveLength(1);
  for (const command of ["query_protection", "query_accounts", "query_preferences"]) {
    expect(callsOf(command)).toHaveLength(0);
  }
});

test("only places in the scripts of the application are reported", () => {
  const origin = "http://tauri.localhost";
  const message = `x\n    at ${origin}/assets/secret.js:1:1`;
  const error = new TypeError(message);
  error.stack = [
    `TypeError: ${message}`,
    `    at Shell (${origin}/assets/main-Dx_3.js:12:345)`,
    `    at ${origin}/assets/main-Dx_3.js:6:7`,
    "    at https://example.com/other.js:1:2",
    "    at <anonymous>",
  ].join("\n");
  expect(placesOf(error, origin)).toEqual(["main-Dx_3.js:12:345", "main-Dx_3.js:6:7"]);
  error.stack = undefined;
  expect(placesOf(error, origin)).toEqual([]);
});
