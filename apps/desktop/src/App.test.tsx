import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";

import { App } from "./App";
import type { AccountView } from "./bindings/AccountView";
import type { Event } from "./bindings/Event";
import { MAIL_EVENT } from "./queries";

afterEach(async () => {
  cleanup();
  // The application stops listening asynchronously, which needs the mocks.
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
});

// The application listens for events in every test.
const events = { shouldMockEvents: true };

// Retrying would make failures take seconds.
const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });

function account(state: AccountView["status"]["state"]): AccountView {
  return {
    id: 1,
    email: "a@example.com",
    displayName: null,
    provider: "other",
    status: { state, code: null },
  };
}

test("shows the version reported by Rust", async () => {
  mockIPC((command) => {
    if (command === "query_app_version") {
      return "1.2.3";
    }
    if (command === "query_accounts") {
      return [];
    }
    throw new Error(`unexpected command ${command}`);
  }, events);

  render(<App client={client()} />);

  expect(await screen.findByText("Version 1.2.3")).toBeTruthy();
});

test("reports a failed command", async () => {
  mockIPC(() => {
    throw new Error("failed");
  }, events);

  render(<App client={client()} />);

  expect(await screen.findByRole("alert")).toBeTruthy();
});

test("says so if it cannot follow changes", async () => {
  mockIPC((command) => {
    if (command === "plugin:event|listen") {
      throw new Error("not allowed");
    }
    return command === "query_accounts" ? [] : "1.0.0";
  });
  const error = vi.spyOn(console, "error").mockImplementation(() => {});

  render(<App client={client()} />);

  expect((await screen.findByRole("alert")).textContent).toContain("Restart");
  expect(error).toHaveBeenCalled();
});

test("reads accounts again when an event says they changed", async () => {
  let state: AccountView["status"]["state"] = "syncing";
  mockIPC(
    (command) => {
      if (command === "query_accounts") {
        return [account(state)];
      }
      return "1.0.0";
    },
    events,
  );

  render(<App client={client()} />);
  expect(await screen.findByText("a@example.com (syncing)")).toBeTruthy();

  state = "up_to_date";
  const event: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  await emit(MAIL_EVENT, event);
  expect(await screen.findByText("a@example.com (up_to_date)")).toBeTruthy();
});
