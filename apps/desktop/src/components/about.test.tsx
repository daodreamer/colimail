import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test } from "vitest";

import { reloadSettings } from "../settings";
import { About } from "./about";

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
});

afterEach(() => {
  cleanup();
  clearMocks();
  localStorage.clear();
});

test("names the author and the license, and leads to the official places", () => {
  const opened: unknown[] = [];
  mockIPC((command, args) => {
    expect(command).toBe("action_open_link");
    opened.push((args as { address: string }).address);
    return null;
  });
  render(<About />);
  expect(screen.getByText("Made by DaoDreamer")).toBeTruthy();
  expect(screen.getByText("Open source under the Apache License 2.0")).toBeTruthy();
  for (const name of ["Website", "GitHub", "License", "Name and icon"]) {
    fireEvent.click(screen.getByRole("button", { name }));
  }
  const repository = "https://github.com/daodreamer/colimail";
  expect(opened).toEqual([
    "https://colimail.net",
    repository,
    `${repository}/blob/main/LICENSE`,
    `${repository}/blob/main/TRADEMARKS.md`,
  ]);
});
