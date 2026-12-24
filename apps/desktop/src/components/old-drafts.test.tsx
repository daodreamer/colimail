import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test } from "vitest";

import { Frame } from "../App";
import type { OldDraftsView } from "../bindings/OldDraftsView";
import { reloadSettings } from "../settings";
import { OLD_DRAFTS_EVENT, OldDraftsQuestion } from "./old-drafts";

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

const directory = "C:\\Users\\a\\data";

/** Answers as Rust does. */
function open(drafts: OldDraftsView | null, refuses = false) {
  const answers: unknown[] = [];
  const state = { drafts, refuses, asked: 0 };
  mockIPC(
    (command, args) => {
      switch (command) {
        case "query_app_version":
          return "2.0.0";
        case "query_old_drafts":
          state.asked++;
          return state.drafts;
        case "action_decide_old_drafts":
          answers.push(args);
          if (state.refuses) {
            throw { code: "storage" };
          }
          state.drafts = null;
          return null;
      }
      throw new Error(`unexpected command ${command}`);
    },
    { shouldMockEvents: true },
  );
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <Frame client={client}>
      <OldDraftsQuestion />
    </Frame>,
  );
  return { answers, state };
}

const button = (name: string) => screen.getByRole("button", { name });

test("there is no question without old drafts, until Rust finds some", async () => {
  const { state } = open(null);
  await waitFor(() => expect(state.asked).toBe(1));
  expect(screen.queryByRole("dialog")).toBeNull();
  state.drafts = { count: 2, directory };
  await act(() => emit(OLD_DRAFTS_EVENT));
  expect(await screen.findByText(/only on this computer: 2/)).toBeTruthy();
  expect(screen.getByText(directory)).toBeTruthy();
});

test.each([
  ["Keep", true],
  ["Delete forever", false],
])("%s is the answer, and it is not asked again", async (name, keep) => {
  const { answers } = open({ count: 1, directory });
  await screen.findByRole("dialog");
  // What cannot be undone must not be what Enter does.
  await waitFor(() => expect(document.activeElement).toBe(button("Keep")));
  fireEvent.click(button(name));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(answers).toEqual([{ keep }]);
  await act(() => emit(OLD_DRAFTS_EVENT));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("a failure is shown, and the user can try again", async () => {
  const { answers, state } = open({ count: null, directory }, true);
  expect(await screen.findByText(/may contain drafts/)).toBeTruthy();
  fireEvent.click(button("Delete forever"));
  expect(await screen.findByRole("alert")).toBeTruthy();
  state.refuses = false;
  fireEvent.click(button("Delete forever"));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(answers).toHaveLength(2);
});
