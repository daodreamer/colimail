import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { DOMParser as PMParser } from "@tiptap/pm/model";
import type { EditorView } from "@tiptap/pm/view";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { Frame } from "../App";
import type { AccountView } from "../bindings/AccountView";
import { reloadSettings } from "../settings";
import { CLOSE_EVENT, Compose } from "./Compose";
import { MAX_PICTURE_BYTES } from "./images";

const ID = "0123456789abcdef0123456789abcdef";
const account = (id: number, email: string): AccountView => ({
  id,
  email,
  displayName: id === 2 ? "Bea" : null,
  provider: "other",
  status: { state: "up_to_date", code: null },
});

let calls: { command: string; args: unknown }[] = [];
let accounts: AccountView[];
const callsOf = (command: string) =>
  calls.filter((call) => call.command === command).map((call) => call.args);

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  calls = [];
  accounts = [account(1, "a@example.com"), account(2, "b@example.com")];
  vi.stubGlobal("createImageBitmap", () =>
    Promise.resolve({ width: 4000, height: 3000, close: () => {} }),
  );
  mockConvertFileSrc("windows");
  mockIPC(
    (command, args) => {
      calls.push({ command, args });
      return {
        query_app_version: "0.0.0",
        query_accounts: accounts,
        query_composition: { accountId: 2 },
        action_add_picture: ID,
      }[command];
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

async function open() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <Frame client={client}>
      <Compose />
    </Frame>,
  );
  await screen.findByRole("option", { name: "Bea <b@example.com>" });
  return client;
}

const field = (name: string) => screen.getByRole<HTMLInputElement>("textbox", { name });
const type = (input: HTMLInputElement, value: string) => fireEvent.change(input, { target: { value } });
const chips = (name: string) =>
  within(screen.getByRole("list", { name }))
    .queryAllByRole("button")
    .map((button) => button.getAttribute("aria-label"));
const body = () => screen.getByRole("textbox", { name: "Message text" });
const editorView = () =>
  (body() as HTMLElement & { editor: { view: EditorView; getHTML: () => string } }).editor;

function paste(target: Element, data: Record<string, string>, files: File[] = []) {
  const clipboardData = {
    getData: (kind: string) => data[kind] ?? "",
    types: Object.keys(data),
    files,
    items: [],
  };
  fireEvent.paste(target, { clipboardData });
}

test("the account in use is chosen, and another one takes its place if it is removed", async () => {
  const client = await open();
  const from = screen.getByRole<HTMLSelectElement>("combobox", { name: "From" });
  await waitFor(() => expect(from.value).toBe("2"));
  accounts = [account(1, "a@example.com")];
  await act(() => client.invalidateQueries());
  await waitFor(() => expect(from.value).toBe("1"));
  expect(within(from.parentElement as HTMLElement).getByRole("alert")).toBeTruthy();
});

test("addresses become chips, which can be edited and removed", async () => {
  await open();
  const to = field("To");
  type(to, "ann@example.com,");
  expect(chips("To")).toEqual(["ann@example.com"]);
  expect(to.value).toBe("");
  // A comma inside quotes does not end the address.
  for (const typed of ['"Lee, ', '"Lee, Bo"', '"Lee, Bo" <bo@']) {
    type(to, typed);
    expect(to.value).toBe(typed);
  }
  type(to, '"Lee, Bo" <bo@example.com>');
  fireEvent.keyDown(to, { key: "Enter" });
  type(to, "wrong");
  fireEvent.blur(to);
  expect(chips("To")).toEqual([
    "ann@example.com",
    "Lee, Bo, bo@example.com",
    "wrong (not a valid address)",
  ]);
  fireEvent.doubleClick(screen.getByRole("button", { name: /^wrong/ }));
  expect(to.value).toBe("wrong");
  type(to, "");
  fireEvent.keyDown(to, { key: "Backspace" });
  expect(document.activeElement?.getAttribute("aria-label")).toBe("Lee, Bo, bo@example.com");
  fireEvent.keyDown(document.activeElement as Element, { key: "Backspace" });
  expect(chips("To")).toEqual(["ann@example.com"]);
});

test("a pasted list of addresses becomes chips at once", async () => {
  await open();
  fireEvent.click(screen.getByRole("button", { name: "Cc/Bcc" }));
  paste(field("Bcc"), { "text/plain": "Ann <a@example.com>\r\nb@example.com；c@example.com" });
  expect(chips("Bcc")).toEqual(["Ann, a@example.com", "b@example.com", "c@example.com"]);
});

test("composing text in the address field ends no address", async () => {
  await open();
  const to = field("To");
  fireEvent.compositionStart(to);
  const input = (value: string) =>
    fireEvent.input(to, { target: { value }, isComposing: true, inputType: "insertCompositionText" });
  input("ni，hao");
  // Enter takes a suggestion of the input method.
  fireEvent.keyDown(to, { key: "Enter", isComposing: true });
  fireEvent.keyDown(to, { key: "Process", keyCode: 229 });
  expect(chips("To")).toEqual([]);
  expect(to.value).toBe("ni，hao");
  fireEvent.compositionEnd(to);
  expect(chips("To")).toEqual(["ni (not a valid address)", "hao (not a valid address)"]);
  expect(to.value).toBe("");
});

test("closing asks only if something would be lost", async () => {
  await open();
  await waitFor(() => expect(callsOf("action_set_unfinished")).toEqual([{ value: false }]));
  type(field("Subject"), "Hello");
  await waitFor(() => expect(callsOf("action_set_unfinished").at(-1)).toEqual({ value: true }));
  expect(document.title).toBe("Hello – Colimail");
  const leave = new Event("beforeunload", { cancelable: true });
  window.dispatchEvent(leave);
  expect(leave.defaultPrevented).toBe(true);

  await act(() => emit(CLOSE_EVENT));
  fireEvent.click(await screen.findByRole("button", { name: "Keep writing" }));
  expect(callsOf("action_discard_composition")).toEqual([]);
  await waitFor(() => expect(screen.queryByText("Discard the message?")).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Discard the message" }));
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  expect(callsOf("action_discard_composition").length).toBe(1);

  type(field("Subject"), " ");
  await waitFor(() => expect(callsOf("action_set_unfinished").at(-1)).toEqual({ value: false }));
});

test("the text counts as unfinished too, and no style element is added", async () => {
  await open();
  act(() => editorView().view.pasteText("one\n\ntwo"));
  expect(editorView().getHTML()).toBe("<p>one</p><p></p><p>two</p>");
  await waitFor(() => expect(callsOf("action_set_unfinished").at(-1)).toEqual({ value: true }));
  expect(document.querySelector("style")).toBeNull();
});

test("links show no address to the browser but keep it in the message", async () => {
  await open();
  act(() => editorView().view.pasteHTML('<p><a href="https://example.com/x">link</a></p>'));
  const link = body().querySelector("a");
  expect(link?.hasAttribute("href")).toBe(false);
  expect(link?.title).toBe("https://example.com/x");
  expect(editorView().getHTML()).toBe('<p><a href="https://example.com/x">link</a></p>');
  // After text was composed in a link, the editor reads its own element again, which must not look
  // like another link.
  const { view } = editorView();
  const { schema, doc } = view.state;
  const again = PMParser.fromSchema(schema).parse(body());
  expect(again.toJSON()).toEqual(doc.toJSON());
});

test("a pasted picture goes to Rust, and the text only refers to it", async () => {
  await open();
  const file = new File([new Uint8Array([0x89, 0x50, 0x4e, 0x47])], "image.png", {
    type: "image/png",
  });
  paste(body(), { "text/html": '<img src="https://example.com/a.png">' }, [file]);
  await waitFor(() => expect(body().querySelector("img[src]")).toBeTruthy());
  expect(callsOf("action_add_picture")[0]).toBeInstanceOf(Uint8Array);
  expect(editorView().getHTML()).toBe(`<p><img src="cid:${ID}" width="640"></p>`);
  expect(body().querySelector("img[src]")?.getAttribute("src")).toBe(`http://draft.localhost/${ID}`);
});

test("pictures that cannot be used are explained", async () => {
  await open();
  paste(body(), {}, [new File(["x"], "a.svg", { type: "image/svg+xml" })]);
  expect((await screen.findByText(/^a\.svg: /)).textContent).toContain("Only PNG");
  const large = new File([], "b.png", { type: "image/png" });
  Object.defineProperty(large, "size", { value: MAX_PICTURE_BYTES + 1 });
  paste(body(), {}, [large]);
  expect((await screen.findByText(/^b\.png: /)).textContent).toContain("10 MB");
  expect(callsOf("action_add_picture")).toEqual([]);
  paste(body(), { "text/html": '<p>a<img src="https://example.com/a.png"></p>' });
  expect(await screen.findByText(/not pasted.*: 1\./)).toBeTruthy();
});

test("the arrow keys move between the buttons of the toolbar", async () => {
  await open();
  const buttons = within(screen.getByRole("toolbar")).getAllByRole("button");
  expect(buttons.filter((button) => button.tabIndex === 0)).toEqual([buttons[0]]);
  buttons[0]?.focus();
  fireEvent.keyDown(buttons[0] as Element, { key: "ArrowLeft" });
  expect(document.activeElement).toBe(buttons.at(-1));
  expect(buttons.at(-1)?.tabIndex).toBe(0);
});
