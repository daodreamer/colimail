// The window that says that something went wrong, when that something is `motion.ts` itself.
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { App } from "../App";
import { reloadSettings } from "../settings";

const broken = vi.hoisted(() => vi.fn());
vi.mock("../motion", async (importOriginal) => {
  const real = await importOriginal<typeof import("../motion")>();
  const fail = () => {
    broken();
    throw new Error("motion is broken");
  };
  return {
    springs: real.springs,
    isStill: fail,
    motion: Object.fromEntries(Object.keys(real.motion).map((name) => [name, fail])),
  };
});

const calls: string[] = [];
beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  vi.spyOn(console, "error").mockImplementation(() => {});
  mockIPC(
    (command) => {
      calls.push(command);
      return command === "query_protection"
        ? { locked: true, hasPassword: true, waitSeconds: 0 }
        : command === "action_export_logs"
          ? true
          : null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  localStorage.clear();
});

test("without any animation, the error is shown and the logs can be saved", async () => {
  render(<App client={new QueryClient()} />);
  // The card of the locked window cannot come in.
  await screen.findByRole("heading", { name: "Something went wrong" });
  expect(broken).toHaveBeenCalled();
  broken.mockClear();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Reload" }));
  fireEvent.click(screen.getByRole("button", { name: "Export logs…" }));
  fireEvent.click(await screen.findByRole("button", { name: "Choose where to save…" }));
  await screen.findByText("The logs were saved.");
  expect(calls).toContain("action_export_logs");
  fireEvent.click(screen.getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  // It is not even tried.
  expect(broken).not.toHaveBeenCalled();
});
