import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test } from "vitest";

import { Frame } from "../App";
import type { UpdateState } from "../bindings/UpdateState";
import { reloadSettings } from "../settings";
import { StartFailed } from "./start-failed";
import { UPDATE_EVENT, UpdateBar, UpdateCheck } from "./updates";

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(async () => {
  cleanup();
  // The application stops listening asynchronously, which needs the mocks.
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

type Call = [command: string, args: unknown];

/** Answers as Rust does. The returned function changes the state. */
function serve(state: UpdateState) {
  const calls: Call[] = [];
  mockIPC(
    (command, args) => {
      switch (command) {
        case "query_app_version":
          return "2.0.0";
        case "query_update":
          return state;
        case "action_check_update":
        case "action_download_update":
        case "action_install_update":
        case "action_open_link":
          calls.push([command, args]);
          return null;
      }
      throw new Error(`unexpected command ${command}`);
    },
    { shouldMockEvents: true },
  );
  const change = (next: UpdateState) =>
    act(async () => {
      state = next;
      await emit(UPDATE_EVENT);
    });
  return { calls, change };
}

const show = (content: React.ReactNode) => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<Frame client={client}>{content}</Frame>);
};

const press = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

const version = "2.1.0";

test("the user decides about each step", async () => {
  const { calls, change } = serve({ kind: "available", version });
  show(<UpdateBar />);
  expect(await screen.findByText("Version 2.1.0 is available.")).toBeTruthy();
  expect(calls).toEqual([]);
  press("Release notes");
  const address = "https://github.com/daodreamer/colimail/releases/tag/v2.1.0";
  expect(calls.pop()).toEqual(["action_open_link", { address }]);
  press("Download");
  expect(calls.pop()?.[0]).toBe("action_download_update");

  await change({ kind: "downloading", version, progress: null });
  expect(await screen.findByText("Downloading version 2.1.0…")).toBeTruthy();
  await change({ kind: "downloading", version, progress: 40 });
  expect(await screen.findByText("Downloading version 2.1.0: 40%")).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();

  await change({ kind: "failed", step: "download", code: "update_unreachable", version });
  expect(await screen.findByText(/could not be downloaded. The server for updates/)).toBeTruthy();
  press("Try again");
  expect(calls.pop()?.[0]).toBe("action_download_update");

  await change({ kind: "ready", version });
  await screen.findByText(/Drafts and messages that were not sent yet are kept/);
  press("Install and restart");
  expect(calls.pop()?.[0]).toBe("action_install_update");
});

test("it can wait, until there is something new to say", async () => {
  const { change } = serve({ kind: "available", version });
  show(<UpdateBar />);
  await screen.findByText("Version 2.1.0 is available.");
  press("Later");
  expect(screen.queryByText("Version 2.1.0 is available.")).toBeNull();
  await change({ kind: "available", version: "2.2.0" });
  expect(await screen.findByText("Version 2.2.0 is available.")).toBeTruthy();
});

test("nothing is said while there is nothing to do", async () => {
  const { change } = serve({ kind: "unknown" });
  show(<UpdateBar />);
  const failed = { step: "check", code: "update_unreachable", version: null } as const;
  for (const state of [
    { kind: "checking" },
    { kind: "current" },
    { kind: "unsupported" },
    { kind: "failed", ...failed },
  ] satisfies UpdateState[]) {
    await change(state);
    expect(screen.queryByRole("region", { name: "Updates" })).toBeNull();
  }
});

test("the user can look for updates, and learns why that does not work", async () => {
  const { calls, change } = serve({ kind: "unknown" });
  show(<UpdateCheck />);
  expect(await screen.findByText("Version 2.0.0")).toBeTruthy();
  fireEvent.click(await screen.findByRole("button", { name: "Check for updates" }));
  expect(calls.pop()?.[0]).toBe("action_check_update");
  await change({ kind: "checking" });
  await screen.findByText("Checking for updates…");
  press("Check for updates");
  expect(calls).toEqual([]);
  await change({ kind: "failed", step: "check", code: "update_unavailable", version: null });
  await screen.findByText(/Could not check for updates. The server has no update/);
  await change({ kind: "current" });
  expect(await screen.findByText("This is the latest version.")).toBeTruthy();
});

test("a newer version can be installed even if the data cannot be opened", async () => {
  const { calls } = serve({ kind: "available", version });
  show(<StartFailed problem={{ code: "database_too_new", dataDir: "/data" }} />);
  fireEvent.click(await screen.findByRole("button", { name: "Download" }));
  expect(calls.pop()?.[0]).toBe("action_download_update");
});
