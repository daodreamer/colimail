import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";

import { App } from "./App";

afterEach(() => {
  cleanup();
  clearMocks();
});

test("shows the version reported by Rust", async () => {
  mockIPC((command) => {
    if (command === "query_app_version") {
      return "1.2.3";
    }
    throw new Error(`unexpected command ${command}`);
  });

  render(<App />);

  expect(await screen.findByText("Version 1.2.3")).toBeTruthy();
});

test("reports a failed command", async () => {
  mockIPC(() => {
    throw new Error("failed");
  });

  render(<App />);

  expect(await screen.findByRole("alert")).toBeTruthy();
});
