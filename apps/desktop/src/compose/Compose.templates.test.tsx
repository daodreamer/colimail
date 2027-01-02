// Putting templates into a message, and making them out of it.
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, configure, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { Editor } from "@tiptap/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { Frame } from "../App";
import type { TemplateView } from "../bindings/TemplateView";
import { reloadSettings } from "../settings";
import { Compose } from "./Compose";
import { digest } from "./signature";

vi.setConfig({ testTimeout: 30_000 });
configure({ asyncUtilTimeout: 10_000 });

const ID = "0123456789abcdef0123456789abcdef";
const SIGNATURE = `<div data-signature="${digest("<p>Ann</p>")}"><p>Ann</p></div>`;
let calls: { command: string; args: unknown }[];
let templates: TemplateView[];
let refuse: string | null;

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  calls = [];
  refuse = null;
  templates = [
    { id: 1, name: "Two", html: "<p>1</p><p>2</p>" },
    { id: 2, name: "Empty", html: "" },
    { id: 3, name: "One", html: "<p>dear</p>" },
  ];
  const state = { messageId: null, upload: "waiting", code: null, isDetached: false, size: 0, maxSize: 1e8 };
  mockConvertFileSrc("windows");
  mockIPC(
    (command, args) => {
      if (/^action_\w*template/.test(command)) {
        calls.push({ command, args });
        if (refuse !== null) {
          throw { code: refuse };
        }
      }
      return {
        query_app_version: "0.0.0",
        query_accounts: [
          { id: 1, email: "a@example.com", displayName: null, provider: "other", status: { state: "up_to_date", code: null } },
        ],
        query_signatures: [{ accountId: 1, html: "<p>Ann</p>", inNew: true, inAnswers: true }],
        query_templates: templates,
        query_fonts: [],
        query_addresses: [],
        query_clock: true,
        query_preferences: { composeFont: "Arial", composeFontKind: "sans-serif", composeSize: 14 },
        query_composition: { kind: "new", accountId: 1 },
        query_draft_state: state,
        action_save_draft: state,
      }[command];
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

const editor = () =>
  (screen.getByRole("textbox", { name: "Message text" }) as HTMLElement & { editor: Editor }).editor;
async function open() {
  const queries = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <Frame client={queries}>
      <Compose />
    </Frame>,
  );
  await screen.findByRole("option", { name: "a@example.com" });
}
const button = () => within(screen.getByRole("toolbar")).getByRole("button", { name: "Templates" });
const menu = async () => {
  fireEvent.click(button());
  const list = await screen.findByRole("menu", { name: "Templates" });
  await within(list).findByRole("menuitem", { name: "Manage templates" });
  return list;
};
const item = (list: HTMLElement, name: string) =>
  within(list).getByRole<HTMLButtonElement>("menuitem", { name });
const write = (html: string, from: number, to = from) =>
  act(() => {
    editor().commands.setContent(html);
    editor().commands.setTextSelection({ from, to });
  });

test("a template is put where the cursor is, above the signature", async () => {
  await open();
  const list = await menu();
  const names = within(list).getAllByRole("menuitem").map((one) => one.textContent);
  expect(names).toEqual(["Empty", "One", "Two", "Save selection as template…", "Manage templates"]);
  // There is nothing to insert, and nothing is selected.
  expect(item(list, "Empty").disabled).toBe(true);
  expect(item(list, "Save selection as template…").disabled).toBe(true);
  // The keyboard reaches the others.
  expect(document.activeElement).toBe(item(list, "One"));
  fireEvent.keyDown(document.activeElement as Element, { key: "ArrowDown" });
  expect(document.activeElement).toBe(item(list, "Two"));
  fireEvent.click(item(list, "Two"));
  await waitFor(() => expect(editor().getHTML()).toBe(`<p>1</p><p>2</p>${SIGNATURE}`));
  expect(screen.queryByRole("menu")).toBeNull();
  act(() => void editor().commands.undo());
  expect(editor().getHTML()).toBe(`<p></p>${SIGNATURE}`);
});

test("it takes the place of what is selected", async () => {
  await open();
  write("<p>Hi all there</p>", 4, 7);
  fireEvent.click(item(await menu(), "One"));
  await waitFor(() => expect(editor().getHTML()).toBe("<p>Hi dear there</p>"));
});

test("what has changed in the main window meanwhile counts", async () => {
  await open();
  const list = await menu();
  templates = [{ id: 3, name: "One", html: "<p>new</p>" }];
  fireEvent.click(item(list, "One"));
  await waitFor(() => expect(editor().getHTML()).toBe(`<p>new</p>${SIGNATURE}`));
  const again = await menu();
  templates = [];
  fireEvent.click(item(again, "One"));
  expect((await screen.findByText("Template deleted")).closest("[role=alert]")).toBeTruthy();
  expect(editor().getHTML()).toBe(`<p>new</p>${SIGNATURE}`);
  // The list knows it as well.
  expect(within(await menu()).getByText("No templates")).toBeTruthy();
});

test("without templates, the menu still leads to where they are written", async () => {
  templates = [];
  await open();
  const list = await menu();
  expect(await within(list).findByText("No templates")).toBeTruthy();
  expect(document.activeElement).toBe(item(list, "Manage templates"));
  fireEvent.click(item(list, "Manage templates"));
  await waitFor(() => expect(calls.map(({ command }) => command)).toEqual(["action_manage_templates"]));
});

test("pictures alone cannot become a template", async () => {
  await open();
  write(`<p><img src="cid:${ID}"></p><p>Bye</p>`, 1, 2);
  expect(item(await menu(), "Save selection as template…").disabled).toBe(true);
});

test("what is selected becomes a template with a name", async () => {
  await open();
  write(`<p>Hi <strong>all</strong><img src="cid:${ID}"></p><p>Bye</p>`, 1, 8);
  fireEvent.click(item(await menu(), "Save selection as template…"));
  const dialog = await screen.findByRole("dialog", { name: "Save as template" });
  const name = within(dialog).getByRole<HTMLInputElement>("textbox", { name: "Name" });
  expect(name.value).toBe("Hi all");
  expect(within(dialog).getByText("Images not included: 1")).toBeTruthy();
  const save = within(dialog).getByRole<HTMLButtonElement>("button", { name: "Save" });
  fireEvent.change(name, { target: { value: " " } });
  expect(save.disabled).toBe(true);
  fireEvent.change(name, { target: { value: "Greeting" } });
  refuse = "template_too_long";
  fireEvent.submit(name.form as HTMLFormElement);
  expect((await within(dialog).findByRole("alert")).textContent).toBe("Template too long");
  refuse = null;
  fireEvent.submit(name.form as HTMLFormElement);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const wanted = { name: "Greeting", html: "<p>Hi <strong>all</strong></p>" };
  expect(calls.map(({ args }) => args)).toEqual([wanted, wanted]);
  // The message is as before.
  expect(editor().getText()).toContain("Bye");
});
