import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockConvertFileSrc, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { DOMParser as PMParser } from "@tiptap/pm/model";
import type { Editor } from "@tiptap/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import { Frame } from "../App";
import type { AccountView } from "../bindings/AccountView";
import type { ComposeStart } from "../bindings/ComposeStart";
import type { DraftAttachment } from "../bindings/DraftAttachment";
import type { DraftContent } from "../bindings/DraftContent";
import type { DraftState } from "../bindings/DraftState";
import type { IncomingFile } from "../bindings/IncomingFile";
import type { Person } from "../bindings/Person";
import type { SignatureView } from "../bindings/SignatureView";
import { MAIL_EVENT } from "../queries";
import { reloadSettings } from "../settings";
import { CLOSE_EVENT } from "./closing";
import { Compose } from "./Compose";
import { PART_BYTES } from "./files";
import { MAX_PICTURE_BYTES } from "./images";
import { SAVE_DELAY_MS } from "./saver";
import { digest } from "./signature";

const ID = "0123456789abcdef0123456789abcdef";
const account = (id: number, email: string): AccountView => ({
  id,
  email,
  displayName: id === 2 ? "Bea" : null,
  provider: "other",
  status: { state: "up_to_date", code: null },
});

const attachment = (id: string, name: string, size: number): DraftAttachment => ({
  id,
  name,
  size,
  mimeType: "application/octet-stream",
  isViewable: !name.endsWith(".exe"),
  isOftenRefused: name.endsWith(".exe"),
});

const font = (family: string, chineseName: string | null, kind: string) => ({
  family,
  chineseName,
  kind,
  isChinese: chineseName !== null,
  stack: `${family},x,${kind}`,
});

let calls: { command: string; args: unknown }[] = [];
let accounts: AccountView[];
let start: ComposeStart;
let state: DraftState;
let save: () => unknown;
let send: () => unknown;
let people: (text: string) => Person[] | Promise<Person[]>;
let signatures: SignatureView[];
let picked: IncomingFile[];
type FileArgs = { name: string; size: number; fileId: string };
/** What Rust does with files that are added. The ID is the name. */
let onFile: (command: string, args: FileArgs) => unknown;
const callsOf = (command: string) =>
  calls.filter((call) => call.command === command).map((call) => call.args);

beforeEach(() => {
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "en" }));
  reloadSettings();
  calls = [];
  accounts = [account(1, "a@example.com"), account(2, "b@example.com")];
  start = { kind: "new", accountId: 2 };
  state = { messageId: null, upload: "waiting", code: null, isDetached: false, size: 0, maxSize: 1e8 };
  send = () => null;
  people = () => [];
  signatures = [];
  picked = [];
  const sizes = new Map<string, number>();
  onFile = (command, { name, size, fileId }) => {
    if (command === "action_start_file") {
      sizes.set(name, size);
      return name;
    }
    if (command === "action_finish_file") {
      return attachment(`id-${fileId}`, fileId, sizes.get(fileId) ?? 1);
    }
    return null;
  };
  save = () => (state = { ...state, messageId: 5 });
  vi.stubGlobal("createImageBitmap", () =>
    Promise.resolve({ width: 4000, height: 3000, close: () => {} }),
  );
  mockConvertFileSrc("windows");
  mockIPC(
    (command, args) => {
      calls.push({ command, args });
      if (command === "action_send_composition") {
        return send();
      }
      if (command === "action_save_draft") {
        return save();
      }
      if (command.endsWith("_file") || command === "action_add_file_part") {
        return onFile(command, args as FileArgs);
      }
      if (command === "query_addresses") {
        const { text, excluded } = args as { text: string; excluded: string[] };
        return Promise.resolve(people(text)).then((found) =>
          found.filter(({ email }) => !excluded.includes(email)),
        );
      }
      return {
        action_pick_files: picked,
        query_app_version: "0.0.0",
        query_accounts: accounts,
        query_signatures: signatures,
        query_templates: [],
        query_preferences: { composeFont: "Arial", composeFontKind: "sans-serif", composeSize: 14 },
        query_fonts: [
          font("Arial", null, "sans-serif"),
          font("Georgia", null, "serif"),
          font("KaiTi", "楷体", "serif"),
          font("SimSun", "宋体", "serif"),
        ],
        query_composition: start,
        query_draft_state: state,
        action_add_picture: ID,
        query_quote: `<style>p{color:red}</style><div class="cq-1"><p onclick="x">Old <b>text</b><img src="cid:${ID}"></p></div>`,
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

const field = (name: string) => screen.getByLabelText<HTMLInputElement>(name, { selector: "input" });
const type = (input: HTMLInputElement, value: string) => fireEvent.change(input, { target: { value } });
const chips = (name: string) =>
  within(screen.getByRole("list", { name }))
    .queryAllByRole("button")
    .map((button) => button.getAttribute("aria-label"));
const body = () => screen.getByRole("textbox", { name: "Message text" });
const editorView = () =>
  (body() as HTMLElement & { editor: Editor }).editor;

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
  expect(within(from.closest("label") as HTMLElement).getByRole("alert")).toBeTruthy();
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
    "wrong (invalid address)",
  ]);
  fireEvent.doubleClick(screen.getByRole("button", { name: /^wrong/ }));
  expect(to.value).toBe("wrong");
  type(to, "");
  fireEvent.keyDown(to, { key: "Backspace" });
  expect(document.activeElement?.getAttribute("aria-label")).toBe("Lee, Bo, bo@example.com");
  fireEvent.keyDown(document.activeElement as Element, { key: "Backspace" });
  expect(chips("To")).toEqual(["ann@example.com"]);
});

const ANN: Person = { name: "Ann Lee", email: "ann@example.com" };
const BO: Person = { name: null, email: "bo@example.com" };
const EVA: Person = { name: "Eva", email: "eva@example.com" };
const suggested = () =>
  within(screen.getByRole("listbox"))
    .getAllByRole("option")
    .map((option) => option.textContent);
const marked = () => {
  const to = field("To");
  const id = to.getAttribute("aria-activedescendant");
  return id && document.getElementById(id)?.textContent;
};

test("people are suggested while a name is typed, and the keyboard is enough", async () => {
  people = (text) => (text === "x" ? [] : [ANN, BO, EVA]);
  await open();
  const to = field("To");
  to.focus();
  expect(to.getAttribute("aria-expanded")).toBe("false");
  type(to, "a");
  await screen.findByRole("listbox", { name: "Suggestions" });
  expect(suggested()).toEqual(["Ann Leeann@example.com", "bo@example.com", "Evaeva@example.com"]);
  expect(to.getAttribute("aria-expanded")).toBe("true");
  expect(marked()).toBe("Ann Leeann@example.com");
  fireEvent.keyDown(to, { key: "ArrowDown" });
  expect(marked()).toBe("bo@example.com");
  fireEvent.keyDown(to, { key: "Enter" });
  expect(chips("To")).toEqual(["bo@example.com"]);
  expect(to.value).toBe("");
  expect(screen.queryByRole("listbox")).toBeNull();

  // Who is a recipient already is not suggested, also not in another line.
  fireEvent.click(screen.getByRole("button", { name: "Cc/Bcc" }));
  type(field("Cc"), "a");
  await screen.findByRole("listbox");
  expect(suggested()).toEqual(["Ann Leeann@example.com", "Evaeva@example.com"]);
  fireEvent.keyDown(field("Cc"), { key: "Tab" });
  expect(chips("Cc")).toEqual(["Ann Lee, ann@example.com"]);

  // Escape closes it until more is typed.
  type(to, "e");
  await screen.findByRole("listbox");
  fireEvent.keyDown(to, { key: "Escape" });
  expect(screen.queryByRole("listbox")).toBeNull();
  type(to, "ev");
  await screen.findByRole("listbox");
  fireEvent.click(within(screen.getByRole("listbox")).getByText("Eva"));
  expect(chips("To")).toEqual(["bo@example.com", "Eva, eva@example.com"]);
  type(to, "x");
  await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
  expect(callsOf("query_addresses").at(-1)).toEqual({
    text: "x",
    accountId: 2,
    excluded: ["bo@example.com", "eva@example.com", "ann@example.com"],
  });
});

const signature = (accountId: number, html: string, more: Partial<SignatureView> = {}) => ({
  accountId,
  html,
  inNew: true,
  inAnswers: true,
  ...more,
});
const signedWith = (html: string) => `<div data-signature="${digest(html)}">${html}</div>`;

test("new messages have the signature of their account until the user changes it", async () => {
  signatures = [signature(1, "<p>Ann</p>"), signature(2, "<p>Bea</p>")];
  await open();
  expect(editorView().getHTML()).toBe(`<p></p>${signedWith("<p>Bea</p>")}`);
  // Nobody has written anything yet.
  await pause();
  expect(saves()).toEqual([]);
  const from = screen.getByRole("combobox", { name: "From" });
  fireEvent.change(from, { target: { value: "1" } });
  await waitFor(() =>
    expect(editorView().getHTML()).toBe(`<p></p>${signedWith("<p>Ann</p>")}`),
  );
  await pause();
  expect(saves()).toEqual([]);

  type(field("Subject"), "A");
  await waitFor(() => expect(saves().length).toBe(1));
  expect(saves()[0]).toMatchObject({ html: `<p></p>${signedWith("<p>Ann</p>")}` });
  act(() => void editorView().view.dispatch(editorView().view.state.tr.insertText("!", 7)));
  const changed = editorView().getHTML();
  fireEvent.change(from, { target: { value: "2" } });
  await pause();
  expect(editorView().getHTML()).toBe(changed);
});

test("answers and drafts have a signature only if they should", async () => {
  signatures = [signature(1, "<p>Ann</p>", { inNew: false })];
  start = answer("reply");
  await open();
  expect(editorView().getHTML()).toBe(`<p></p>${signedWith("<p>Ann</p>")}`);
  cleanup();
  start = { kind: "new", accountId: 1 };
  await open();
  expect(editorView().getHTML()).toBe("<p></p>");
  cleanup();
  signatures = [signature(1, "<p>Ann</p>", { inAnswers: false })];
  start = answer("forward");
  await open();
  expect(editorView().getHTML()).toBe("<p></p>");
  cleanup();
  // It was written before.
  start = draft({ html: "<p>Hi</p>" });
  await open();
  expect(editorView().getHTML()).toBe("<p>Hi</p>");
});

test("the toolbar inserts the signature of the account, also where it is not used by itself", async () => {
  signatures = [
    signature(1, "<p>Ann</p>", { inNew: false }),
    signature(2, "<p>Bea</p>", { inNew: false }),
  ];
  await open();
  expect(editorView().getHTML()).toBe("<p></p>");
  act(() => void editorView().commands.insertContentAt(1, "Hi"));
  press("Insert signature");
  await waitFor(() => expect(editorView().getHTML()).toBe(`<p>Hi</p>${signedWith("<p>Bea</p>")}`));
  press("Insert signature");
  await pause();
  expect(editorView().getHTML()).toBe(`<p>Hi</p>${signedWith("<p>Bea</p>")}`);
  // The message has one, so it is that of the account.
  fireEvent.change(screen.getByRole("combobox", { name: "From" }), { target: { value: "1" } });
  await waitFor(() => expect(editorView().getHTML()).toBe(`<p>Hi</p>${signedWith("<p>Ann</p>")}`));
  // The user has deleted it.
  act(() => void editorView().commands.setContent("<p>Hi</p>", { emitUpdate: true }));
  press("Insert signature");
  await waitFor(() => expect(editorView().getHTML()).toBe(`<p>Hi</p>${signedWith("<p>Ann</p>")}`));
  expect(callsOf("action_edit_signature")).toEqual([]);
});

test("without a signature, the toolbar leads to where one is written", async () => {
  await open();
  press("Write signature…");
  await waitFor(() => expect(callsOf("action_edit_signature")).toEqual([{ accountId: 2 }]));
  expect(editorView().getHTML()).toBe("<p></p>");
  // It was written in the main window.
  signatures = [signature(2, "<p>Bea</p>")];
  fireEvent.focus(window);
  await screen.findByRole("button", { name: "Insert signature" });
  expect(editorView().getHTML()).toBe("<p></p>");
  press("Insert signature");
  await waitFor(() => expect(editorView().getHTML()).toBe(`<p></p>${signedWith("<p>Bea</p>")}`));
});

test("what a link has filled in is not asked for again", async () => {
  const list = [{ name: null, address: "c@example.com", isValid: true }];
  const link = (subject: string): ComposeStart => ({
    ...draft({ subject, to: { list, text: "" } }),
    isNew: true,
  });
  start = link("");
  await open();
  expect(document.activeElement).toBe(field("Subject"));
  cleanup();
  start = link("A");
  await open();
  await waitFor(() => expect(document.activeElement).toBe(body()));
});

test("a whole address is never replaced by a suggestion", async () => {
  people = () => [ANN];
  await open();
  const to = field("To");
  type(to, "ann@example.co");
  await screen.findByRole("listbox");
  expect(marked()).toBeNull();
  fireEvent.keyDown(to, { key: "Enter" });
  expect(chips("To")).toEqual(["ann@example.co"]);
  // Leaving the field does not choose either.
  type(to, "ann");
  await screen.findByRole("listbox");
  fireEvent.blur(to);
  expect(chips("To")).toEqual(["ann@example.co", "ann (invalid address)"]);
  expect(screen.queryByRole("listbox")).toBeNull();
});

test("Enter waits for the suggestions to what was typed last", async () => {
  let answer: (found: Person[]) => void = () => {};
  people = (text) => (text === "a" ? [ANN] : new Promise((resolve) => (answer = resolve)));
  await open();
  const to = field("To");
  type(to, "a");
  await screen.findByRole("listbox");
  type(to, "e");
  // These still belong to the first letter.
  expect(suggested()).toEqual(["Ann Leeann@example.com"]);
  fireEvent.keyDown(to, { key: "Enter" });
  expect(chips("To")).toEqual([]);
  await act(async () => answer([EVA]));
  await waitFor(() => expect(chips("To")).toEqual(["Eva, eva@example.com"]));
  type(to, "nobody");
  fireEvent.keyDown(to, { key: "Enter" });
  await act(async () => answer([]));
  await waitFor(() =>
    expect(chips("To")).toEqual(["Eva, eva@example.com", "nobody (invalid address)"]),
  );
});

test("nothing is suggested while an input method is composing", async () => {
  people = () => [ANN];
  await open();
  const to = field("To");
  fireEvent.compositionStart(to);
  fireEvent.input(to, { target: { value: "li" }, isComposing: true });
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(callsOf("query_addresses")).toEqual([]);
  to.value = "李";
  fireEvent.compositionEnd(to);
  await screen.findByRole("listbox");
  expect(callsOf("query_addresses")).toEqual([{ text: "李", accountId: 2, excluded: [] }]);
  // The key that ends a composition belongs to it.
  fireEvent.keyDown(to, { key: "Enter", keyCode: 229 });
  expect(chips("To")).toEqual([]);
});

test("a suggestion can be hidden", async () => {
  people = () => [ANN, BO];
  await open();
  const to = field("To");
  type(to, "a");
  await screen.findByRole("listbox");
  fireEvent.keyDown(to, { key: "Delete", shiftKey: true });
  expect(suggested()).toEqual(["bo@example.com"]);
  fireEvent.click(screen.getByTitle("Do not suggest again (Shift+Delete)"));
  expect(callsOf("action_hide_address")).toEqual([
    { address: "ann@example.com" },
    { address: "bo@example.com" },
  ]);
  expect(chips("To")).toEqual([]);
  await waitFor(() => expect(screen.queryByRole("listbox")).toBeNull());
});

test("a pasted list of addresses becomes chips at once", async () => {
  await open();
  fireEvent.click(screen.getByRole("button", { name: "Cc/Bcc" }));
  paste(field("Bcc"), { "text/plain": "Ann <a@example.com>\r\nb@example.com；c@example.com" });
  expect(chips("Bcc")).toEqual(["Ann, a@example.com", "b@example.com", "c@example.com"]);
});

test("lines for copies are there if they are used, and appear when they are asked for", async () => {
  const list = [{ name: null, address: "c@example.com", isValid: true }];
  const names = () =>
    [...document.querySelectorAll("input[type=text]")].flatMap((input) => (input as HTMLInputElement).labels?.[0]?.textContent ?? []);
  await open();
  expect(names()).toEqual(["To", "Subject"]);
  fireEvent.click(screen.getByRole("button", { name: "Cc/Bcc" }));
  expect(names()).toEqual(["To", "Cc", "Bcc", "Subject"]);
  expect(document.activeElement).toBe(field("Cc"));
  cleanup();
  for (const [used, missing] of [
    ["cc", "Bcc"],
    ["bcc", "Cc"],
  ] as const) {
    start = draft({ [used]: { list, text: "" } });
    await open();
    expect(names()).toHaveLength(3);
    fireEvent.click(screen.getByRole("button", { name: missing }));
    expect(names()).toEqual(["To", "Cc", "Bcc", "Subject"]);
    expect(document.activeElement).toBe(field(missing));
    expect(screen.queryByRole("button", { name: missing })).toBeNull();
    cleanup();
  }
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
  expect(chips("To")).toEqual(["ni (invalid address)", "hao (invalid address)"]);
  expect(to.value).toBe("");
});

const saves = () =>
  callsOf("action_save_draft").map((args) => (args as { content: DraftContent }).content);

test("nothing is saved of a message that was not touched", async () => {
  await open();
  expect(document.querySelector("[data-save-status]")).toBeNull();
  type(field("Subject"), "x");
  type(field("Subject"), "");
  await act(() => new Promise((resolve) => setTimeout(resolve, SAVE_DELAY_MS + 100)));
  expect(saves()).toEqual([]);
  await act(() => emit(CLOSE_EVENT));
  await waitFor(() => expect(callsOf("action_close_composition").length).toBe(1));
  expect(saves()).toEqual([]);
});

test("everything is saved, and the window says where it is", async () => {
  await open();
  type(field("To"), "Ann <a@example.com>, b@exam");
  fireEvent.keyDown(field("To"), { key: "Enter" });
  type(field("To"), "unfin");
  type(field("Subject"), "Hello");
  act(() => editorView().view.pasteText("one\n\ntwo"));
  expect(screen.getByText("Saving…")).toBeTruthy();
  expect(callsOf("action_name_window").at(-1)).toEqual({ title: "Hello – Colimail" });
  await screen.findByText("Saved, upload pending");
  expect(saves().at(-1)).toEqual({
    accountId: 2,
    to: {
      list: [
        { name: "Ann", address: "a@example.com", isValid: true },
        { name: null, address: "b@exam", isValid: false },
      ],
      text: "unfin",
    },
    cc: { list: [], text: "" },
    bcc: { list: [], text: "" },
    subject: "Hello",
    html: "<p>one</p><p></p><p>two</p>",
    quoteIntro: null,
    removedFiles: [],
  });
  expect(document.querySelector("style")).toBeNull();

  const reports = async (change: Partial<DraftState>) => {
    state = { ...state, ...change };
    await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [], messages: [5] }));
  };
  await reports({ upload: "done" });
  await screen.findByText("Saved");
  await reports({ upload: "refused", code: "server_error" });
  await screen.findByText("Saved, upload failed: Server error");
  await reports({ upload: "no_folder", isDetached: true });
  await screen.findByText("Saved on this computer only");
  await screen.findByText("Draft changed or deleted elsewhere");

  // Deleting everything is a change as well.
  type(field("Subject"), "");
  fireEvent.change(screen.getByRole("combobox", { name: "From" }), { target: { value: "1" } });
  await waitFor(() => expect(saves().at(-1)).toMatchObject({ subject: "", accountId: 1 }));
});

test("closing right after a change does not lose it", async () => {
  await open();
  const done = act(async () => {
    // Without giving React a chance to notice it.
    editorView().view.pasteText("last words");
    await emit(CLOSE_EVENT);
  });
  await done;
  await waitFor(() => expect(callsOf("action_close_composition").length).toBe(1));
  expect(saves().at(-1)?.html).toBe("<p>last words</p>");
});

test("closing saves first, and asks if that is not possible", async () => {
  await open();
  const working = save;
  save = () => Promise.reject({ code: "store_failed" });
  type(field("Subject"), "Hello");
  await act(() => emit(CLOSE_EVENT));
  expect((await screen.findByText(/^Save failed: /)).getAttribute("role")).toBe("alert");
  fireEvent.click(await screen.findByRole("button", { name: "Continue editing" }));
  expect(callsOf("action_close_composition")).toEqual([]);
  save = working;
  await act(() => emit(CLOSE_EVENT));
  await waitFor(() => expect(callsOf("action_close_composition").length).toBe(1));
  expect(saves().at(-1)?.subject).toBe("Hello");
  expect(callsOf("action_discard_composition")).toEqual([]);
});

test("the reason why nothing is saved stays until a save has worked", async () => {
  await open();
  const working = save;
  save = () => Promise.reject({ code: "store_failed" });
  type(field("Subject"), "Hello");
  const reason = await screen.findByText(/^Save failed: /);
  expect(screen.getByText("Save failed").title).toBe(reason.textContent);
  // It does not come and go with every letter.
  type(field("Subject"), "Hello!");
  expect(screen.getByText("Saving…")).toBeTruthy();
  expect(screen.getByText(/^Save failed: /)).toBe(reason);
  save = working;
  await waitFor(() => expect(screen.queryByText(/^Save failed: /)).toBeNull());
  await screen.findByText("Saved, upload pending");
});

test("discarding asks, and nothing is saved after it", async () => {
  await open();
  type(field("Subject"), "Hello");
  fireEvent.click(screen.getByRole("button", { name: "Discard message" }));
  fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
  await waitFor(() => expect(callsOf("action_discard_composition").length).toBe(1));
  const count = saves().length;
  type(field("Subject"), "Again");
  await act(() => new Promise((resolve) => setTimeout(resolve, SAVE_DELAY_MS + 100)));
  expect(saves().length).toBe(count);
});

const draft = (content: Partial<DraftContent>): ComposeStart & { kind: "draft" } => ({
  kind: "draft",
  content: {
    accountId: 1,
    to: { list: [], text: "" },
    cc: { list: [], text: "" },
    bcc: { list: [], text: "" },
    subject: "",
    html: "",
    quoteIntro: null,
    removedFiles: [],
    ...content,
  },
  pictures: [{ id: ID, size: 10 }],
  attachments: [],
  quote: null,
  isNew: false,
  origin: null,
  isRaw: false,
  isForeign: false,
});

test("a draft opens with everything in place, and is not saved again", async () => {
  const html =
    `<h1>a  b</h1><p></p><p><strong>x</strong> <em>y </em><img src="cid:${ID}" width="20"></p>` +
    '<table><tbody><tr><td><p>1</p></td></tr></tbody></table>' +
    '<ul><li><p><a href="https://example.com/">link</a></p></li></ul>';
  start = draft({
    html,
    subject: "Hello",
    to: { list: [{ name: null, address: "no", isValid: false }], text: "unfin" },
    bcc: { list: [{ name: "B", address: "b@example.com", isValid: true }], text: "" },
  });
  state = { ...state, messageId: 5, upload: "done" };
  await open();
  expect(editorView().getHTML()).toBe(html);
  expect(chips("Bcc")).toEqual(["B, b@example.com"]);
  expect(chips("To")).toEqual(["no (invalid address)"]);
  expect(field("To").value).toBe("unfin");
  expect(screen.getByRole<HTMLSelectElement>("combobox", { name: "From" }).value).toBe("1");
  await screen.findByText("Saved");
  // A picture of the draft can be copied within it.
  paste(body(), { "text/html": `<img src="cid:${ID}">` });
  await waitFor(() => expect(saves().length).toBe(1));
  expect(saves()[0]?.html.split(`cid:${ID}`).length).toBe(3);
});

test("a draft of another program is cleaned, with a warning", async () => {
  start = {
    ...draft({
      html:
        `<html><body><script>x</script><b onclick="x">Hi</b><img src="cid:${ID}">` +
        '<img src="https://example.com/a.png"></body></html>',
    }),
    isRaw: true,
    isForeign: true,
    attachments: [attachment("f", "a.pdf", 2048)],
  };
  state = { ...state, messageId: 5, upload: "done" };
  await open();
  expect(editorView().getHTML()).toBe(`<p><strong>Hi</strong><img src="cid:${ID}"></p>`);
  expect(screen.getByText("Editing removes external images: 1")).toBeTruthy();
  expect(screen.getByText("a.pdf")).toBeTruthy();
  await act(() => new Promise((resolve) => setTimeout(resolve, SAVE_DELAY_MS + 100)));
  expect(saves()).toEqual([]);
});

const person = (name: string | null, email: string) => ({ name, email });
const answer = (kind: "reply" | "reply_all" | "forward"): ComposeStart & { kind: "draft" } => ({
  ...draft({
    subject: "Re: Hello",
    to: { list: [{ name: "Ann", address: "ann@example.com", isValid: true }], text: "" },
    quoteIntro: "",
  }),
  isNew: true,
  quote: { id: 7, isAnswered: kind !== "forward", hasRemotePictures: true },
  origin: {
    kind,
    from: [person("Ann", "ann@example.com")],
    to: [person(null, "me@example.com"), person("Bo", "bo@example.com")],
    cc: [],
    subject: "Hello",
    receivedAt: 1_700_000_000,
  },
});
const pause = () => act(() => new Promise((resolve) => setTimeout(resolve, SAVE_DELAY_MS + 100)));

test("an answer starts with the original below, and is only saved when something changes", async () => {
  start = answer("reply");
  await open();
  const frame = screen.getByTitle("Original message");
  expect(frame.tagName).toBe("IFRAME");
  expect(frame.getAttribute("src")).toBe("http://mail.localhost/quote/7");
  expect(frame.getAttribute("sandbox")).toBe("allow-popups");
  expect(screen.getByText("External images hidden by default")).toBeTruthy();
  const intro = /^On .*2023.*, Ann <ann@example.com> wrote:$/;
  expect(screen.getByText(intro)).toBeTruthy();
  // The original never gets into the editor by itself.
  expect(editorView().getHTML()).not.toContain("Old");
  await pause();
  expect(saves()).toEqual([]);
  expect(document.querySelector("[data-save-status]")).toBeNull();

  act(() => editorView().view.pasteHTML("<p>Yes</p>"));
  await waitFor(() => expect(saves().length).toBe(1));
  expect(saves()[0]).toMatchObject({ html: "<p>Yes</p>", removedFiles: [] });
  expect(saves()[0]?.quoteIntro).toMatch(intro);

  fireEvent.click(screen.getByRole("button", { name: "Remove original" }));
  expect(screen.queryByTitle("Original message")).toBeNull();
  await waitFor(() => expect(saves().at(-1)?.quoteIntro).toBeNull());
  fireEvent.click(screen.getByRole("button", { name: "Restore" }));
  expect(screen.getByTitle("Original message")).toBeTruthy();
  await waitFor(() => expect(saves().at(-1)?.quoteIntro).toMatch(intro));
});

test("the original goes up and down without loading again or taking the keyboard", async () => {
  start = answer("reply");
  await open();
  const frame = screen.getByTitle("Original message");
  const head = screen.getByRole("button", { name: /^Original message, Ann, Nov 1[45], 2023/ });
  const content = document.getElementById(head.getAttribute("aria-controls") ?? "");
  expect(content?.contains(frame)).toBe(true);
  expect(head.getAttribute("aria-expanded")).toBe("false");
  expect(content?.hasAttribute("inert")).toBe(true);
  expect(document.activeElement).toBe(body());
  // Pressing the button does not take the focus from the text.
  expect(fireEvent.mouseDown(head)).toBe(false);
  fireEvent.click(head);
  expect(head.getAttribute("aria-expanded")).toBe("true");
  expect(content?.hasAttribute("inert")).toBe(false);
  expect(document.activeElement).toBe(body());
  // What had the focus in there cannot keep it.
  frame.tabIndex = 0;
  frame.focus();
  fireEvent.click(head);
  expect(content?.hasAttribute("inert")).toBe(true);
  expect(document.activeElement).toBe(head);
  expect(screen.getByTitle("Original message")).toBe(frame);
  expect(saves()).toEqual([]);

  fireEvent.click(screen.getByRole("button", { name: "Remove original" }));
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Restore" }));
  fireEvent.click(document.activeElement as Element);
  expect(document.activeElement?.getAttribute("aria-expanded")).toBe("false");
});

test("a folded original says that it has pictures from other servers", async () => {
  start = answer("reply");
  await open();
  const head = () => screen.getByRole("button", { name: /^Original message/ });
  const text = "External images hidden by default";
  /** What a screen reader says after the name. Browsers leave out what is inert. */
  const described = () => {
    const source = document.getElementById(head().getAttribute("aria-describedby") ?? "");
    return source?.closest("[inert]") ? null : (source?.getAttribute("aria-label") ?? null);
  };
  expect(described()).toBe(text);
  expect(screen.getByTitle(text).textContent).toBe("External images");
  expect(head().contains(screen.getByTitle(text))).toBe(true);
  // Open, the original says it itself.
  fireEvent.click(head());
  expect(described()).toBeNull();
  expect(screen.queryByTitle(text)).toBeNull();
  expect(screen.getByText(text).closest("[inert]")).toBeNull();
  fireEvent.click(head());
  expect(described()).toBe(text);
  cleanup();

  const without = answer("reply");
  start = { ...without, quote: { id: 7, isAnswered: true, hasRemotePictures: false } };
  await open();
  expect(head().hasAttribute("aria-describedby")).toBe(false);
  expect(screen.queryByTitle(text)).toBeNull();
  expect(screen.queryByText("External images")).toBeNull();
});

test("a draft that is opened again does not know who has written the original", async () => {
  start = { ...answer("reply"), isNew: false, origin: null };
  await open();
  expect(screen.getByRole("button", { name: "Original message" })).toBeTruthy();
});

test("an answer without changes is discarded without a question", async () => {
  start = answer("reply_all");
  await open();
  fireEvent.click(screen.getByRole("button", { name: "Discard message" }));
  await waitFor(() => expect(callsOf("action_discard_composition").length).toBe(1));
});

test("the original can become a part of the text", async () => {
  start = answer("reply");
  await open();
  act(() => editorView().view.pasteHTML("<p>Yes</p>"));
  fireEvent.click(screen.getByRole("button", { name: "Make editable" }));
  await waitFor(() => expect(saves().at(-1)?.quoteIntro).toBeNull());
  expect(saves().at(-1)?.html).toMatch(
    new RegExp(
      "^<p>Yes</p><p>On .* wrote:</p><blockquote><p>Old <strong>text</strong>" +
        `<img src="cid:${ID}"></p></blockquote>$`,
    ),
  );
});

test("a forwarded message says what it was, and its files can be removed", async () => {
  start = {
    ...answer("forward"),
    attachments: [
      attachment("f1", "a.pdf", 2048),
      attachment("f2", "b.eml", 10),
    ],
  };
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "zh" }));
  reloadSettings();
  await open();
  const lines = screen.getByText(/转发的邮件/).textContent?.split("\n");
  expect(lines?.slice(1)).toEqual([
    "发件人：Ann <ann@example.com>",
    expect.stringMatching(/^日期：2023年11月/),
    "收件人：me@example.com, Bo <bo@example.com>",
    "主题：Hello",
  ]);
  fireEvent.click(screen.getByRole("button", { name: "移除附件 a.pdf" }));
  expect(screen.queryByText("a.pdf")).toBeNull();
  await waitFor(() => expect(saves().at(-1)?.removedFiles).toEqual(["f1"]));
  expect(screen.getByText("b.eml")).toBeTruthy();
});

test("a draft that is not here yet is waited for", async () => {
  start = { kind: "downloading", messageId: 7 };
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <Frame client={client}>
      <Compose />
    </Frame>,
  );
  await screen.findByText("Downloading…");
  const error = { code: "server_unreachable" };
  await act(() => emit(MAIL_EVENT, { kind: "download_failed", messageId: 7, error }));
  await screen.findByText("Cannot open message: Cannot reach server");
  start = draft({ subject: "Here" });
  await act(() => client.invalidateQueries({ queryKey: ["composition"] }));
  await waitFor(() => expect(field("Subject").value).toBe("Here"));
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
  const large = new File([], "b.png", { type: "image/png" });
  Object.defineProperty(large, "size", { value: MAX_PICTURE_BYTES + 1 });
  paste(body(), {}, [large]);
  expect((await screen.findByText(/^b\.png: /)).textContent).toContain("10 MB");
  expect(callsOf("action_add_picture")).toEqual([]);
  paste(body(), { "text/html": '<p>a<img src="https://example.com/a.png"></p>' });
  expect(await screen.findByText("External images not pasted: 1")).toBeTruthy();
});

test("pasted text without formats looks like the text around it", async () => {
  await open();
  write('<p><strong><span style="font-size: 24px">ab</span></strong></p>', 3, 3);
  paste(body(), { "text/plain": "c\nd" });
  const html = editorView().getHTML().replaceAll(";", "");
  expect(html).toBe(
    '<p><strong><span style="font-size: 24px">abc</span></strong></p>' +
      '<p><strong><span style="font-size: 24px">d</span></strong></p>',
  );
});

test("an address makes a link of the selected text, unless only text is pasted", async () => {
  await open();
  write("<p>word</p>", 1, 5);
  paste(body(), { "text/plain": "https://example.com/a" });
  expect(editorView().getHTML()).toBe('<p><a href="https://example.com/a">word</a></p>');
  write("<p>word</p>", 1, 5);
  fireEvent.keyDown(body(), { key: "V", ctrlKey: true, shiftKey: true });
  paste(body(), { "text/plain": "https://example.com/a" });
  fireEvent.keyUp(body(), { key: "V", ctrlKey: true, shiftKey: true });
  expect(editorView().getHTML()).toBe("<p>https://example.com/a</p>");
});

test("links that were copied out of a message lead to where they really go", async () => {
  await open();
  const real = "https://example.com/a?b=1&amp;c=2";
  const path = "/link?https%3A%2F%2Fexample%2Ecom%2Fa%3Fb%3D1%26c%3D2";
  for (const link of [`http://mail.localhost${path}`, `mail://localhost${path}`]) {
    // As browsers copy a part of a page.
    write("<p></p>", 1, 1);
    paste(body(), {
      "text/html": `<html><body><!--StartFragment--><p>See <a href="${link}" target="_blank" title="${real}" style="color: rgb(0, 0, 238);">this</a>, <a href="http://mail.localhost/message/1">that</a><img src="http://mail.localhost/remote/1?x" width="50"></p><!--EndFragment--></body></html>`,
      "text/plain": "See this, that",
    });
    expect(editorView().getHTML()).toBe(`<p>See <a href="${real}">this</a>, that</p>`);
    // What is on the screen is read again at times.
    expect(body().querySelector("a")?.dataset.href).toBe("https://example.com/a?b=1&c=2");

    // Only the address, with and without a selection, and as the text of a link.
    write("<p>word</p>", 1, 5);
    paste(body(), { "text/plain": link });
    expect(editorView().getHTML()).toBe(`<p><a href="${real}">word</a></p>`);
    write("<p></p>", 1, 1);
    paste(body(), { "text/plain": link });
    expect(editorView().getHTML()).toBe(`<p>${real}</p>`);
    write("<p></p>", 1, 1);
    paste(body(), { "text/html": `<a href="${link}">${link}</a>`, "text/plain": link });
    expect(editorView().getHTML()).toBe(`<p><a href="${real}">${real}</a></p>`);

    // A text from before. Without an address outside, only the words are left.
    write(`<p><a href="${link}">a</a> <a href="http://mail.localhost/link?x">b</a></p>`, 1, 1);
    expect(editorView().getHTML()).toBe(`<p><a href="${real}">a</a> b</p>`);
  }
  // Somebody writes about it.
  write("<p></p>", 1, 1);
  paste(body(), { "text/plain": `See http://mail.localhost${path}` });
  expect(editorView().getHTML()).toBe(`<p>See http://mail.localhost${path}</p>`);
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

const press = (name: string) =>
  fireEvent.click(within(screen.getByRole("toolbar")).getByRole("button", { name }));
const write = (html: string, from: number, to: number) =>
  act(() => {
    const { editor } = body() as HTMLElement & { editor: Editor };
    editor.commands.setContent(html);
    editor.commands.setTextSelection({ from, to });
  });

test("every font of the computer can be found and chosen", async () => {
  await open();
  write("<p>abc</p>", 1, 4);
  await waitFor(() => press("Font Arial"));
  const options = (filter = {}) =>
    within(screen.getByRole("listbox", { name: "Font" })).getAllByRole("option", filter);
  const names = () => options().map((option) => option.textContent);
  expect(names()).toEqual(["Arial", "Georgia", "SimSun", "KaiTi"]);
  const search = screen.getByRole("combobox", { name: "Font" });
  expect(document.activeElement).toBe(search);
  // Also by its Chinese name.
  fireEvent.change(search, { target: { value: "楷" } });
  expect(names()).toEqual(["KaiTi"]);
  fireEvent.keyDown(search, { key: "Enter" });
  expect(screen.queryByRole("listbox")).toBeNull();
  expect(editorView().getHTML()).toMatch(/font-family: [^>]*KaiTi[^>]*, serif/);
  // It is the first one the next time, and the button shows it.
  press("Font KaiTi");
  expect(names()[0]).toBe("KaiTi");
  expect(options({ selected: true })[0]?.textContent).toBe("KaiTi");
  // The usual font needs no format.
  fireEvent.click(screen.getByRole("option", { name: "Arial" }));
  expect(editorView().getHTML()).toBe("<p>abc</p>");
});

test("a size can be chosen or typed", async () => {
  await open();
  write("<p>abc</p>", 1, 4);
  await waitFor(() => press("Font size 14"));
  fireEvent.click(screen.getByRole("option", { name: "24" }));
  expect(editorView().getHTML()).toContain("font-size: 24px");
  press("Font size 24");
  const input = screen.getByRole("combobox", { name: "Font size" });
  for (const [text, size] of [["500", "24px"], ["15", "15px"]] as const) {
    fireEvent.change(input, { target: { value: text } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(editorView().getHTML()).toContain(`font-size: ${size}`);
  }
  fireEvent.keyDown(body(), { key: "+", ctrlKey: true, shiftKey: true });
  expect(editorView().getHTML()).toContain("font-size: 16px");
});

test("colours, alignment and tables are chosen from what their buttons open", async () => {
  await open();
  write("<p>abc</p>", 1, 4);
  press("Text color");
  fireEvent.click(screen.getByRole("menuitemradio", { name: "Red" }));
  press("Highlight");
  fireEvent.click(screen.getByRole("menuitemradio", { name: "Yellow" }));
  press("Alignment");
  fireEvent.click(screen.getByRole("menuitemradio", { name: /^Center/ }));
  expect(body().querySelector("[data-ink=red]")?.textContent).toBe("abc");
  expect(body().querySelector("[data-marker=yellow]")?.textContent).toBe("abc");
  expect(editorView().getHTML()).toContain('<p style="text-align: center');

  press("Table");
  fireEvent.click(screen.getByRole("menuitem", { name: "2 × 3" }));
  expect(body().querySelectorAll("tr")).toHaveLength(2);
  expect(body().querySelectorAll("td")).toHaveLength(6);
  // There is room to go on below it.
  expect(body().lastElementChild?.localName).toBe("p");
  press("Table");
  fireEvent.click(screen.getByRole("menuitem", { name: "Insert row below" }));
  expect(body().querySelectorAll("tr")).toHaveLength(3);
  press("Table");
  fireEvent.click(screen.getByRole("menuitem", { name: "Delete table" }));
  expect(body().querySelector("table")).toBeNull();
});

test("a narrow window has everything that is not in the line in a list", async () => {
  const width = vi.spyOn(HTMLElement.prototype, "clientWidth", "get");
  const everything = (buttons: HTMLElement[]) =>
    buttons.map((button) => (button.getAttribute("aria-label") ?? button.querySelector("span")?.textContent ?? "").replace(/ (Arial|14)$/, ""));
  const found: string[][] = [];
  try {
    for (const pixels of [432, 732, 1000]) {
      width.mockReturnValue(pixels);
      await open();
      const inLine = everything(within(screen.getByRole("toolbar")).getAllByRole("button"));
      press("More");
      const inList = everything(within(screen.getByRole("menu")).getAllByRole("menuitem"));
      expect(inLine.filter((name) => inList.includes(name))).toEqual([]);
      found.push([...inLine, ...inList].sort());
      cleanup();
    }
  } finally {
    width.mockRestore();
  }
  expect(found[0]).toHaveLength(27);
  expect(found[1]).toEqual(found[0]);
  expect(found[2]).toEqual(found[0]);
});

const sent = () => callsOf("action_send_composition") as { content: DraftContent }[];
const pressSend = () => fireEvent.click(screen.getByRole("button", { name: "Send" }));

test("only a message with valid recipients is sent", async () => {
  await open();
  type(field("Subject"), "Hi");
  pressSend();
  expect((await screen.findByRole("alert")).textContent).toContain("No recipients");
  expect(document.activeElement).toBe(field("To"));

  type(field("To"), "wrong");
  pressSend();
  await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("Invalid recipient address"));
  expect(sent()).toEqual([]);

  // What is still being typed counts as well.
  fireEvent.keyDown(screen.getByRole("button", { name: /^wrong/ }), { key: "Delete" });
  type(field("To"), "a@example.com");
  field("To").focus();
  fireEvent.keyDown(field("To"), { key: "Enter", ctrlKey: true });
  await waitFor(() => expect(sent()).toHaveLength(1));
  const content = sent()[0]?.content;
  expect(content?.subject).toBe("Hi");
  expect(content?.to).toEqual({
    list: [{ name: null, address: "a@example.com", isValid: true }],
    text: "",
  });
  expect(screen.queryByRole("alert")).toBeNull();
});

test("an empty subject is asked about", async () => {
  await open();
  type(field("To"), "a@example.com,");
  // In the text, the key must not start a new line. It does nothing while composing.
  fireEvent.keyDown(body(), { key: "Enter", ctrlKey: true, isComposing: true });
  const before = editorView().getHTML();
  fireEvent.keyDown(body(), { key: "Enter", ctrlKey: true });
  const dialog = await screen.findByRole("dialog", { name: "Send without subject?" });
  // The title has said it.
  expect(within(dialog).queryByText("No subject")).toBeNull();
  expect(editorView().getHTML()).toBe(before);
  expect(sent()).toEqual([]);
  fireEvent.click(within(dialog).getByRole("button", { name: "Continue editing" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(sent()).toEqual([]);

  pressSend();
  const again = await screen.findByRole("dialog");
  fireEvent.click(within(again).getByRole("button", { name: "Send anyway" }));
  await waitFor(() => expect(sent()).toHaveLength(1));
});

test("a message is sent once, and the window goes on if that fails", async () => {
  await open();
  type(field("To"), "a@example.com,");
  type(field("Subject"), "Hi");
  let fail: (reason: unknown) => void = () => {};
  send = () => new Promise((_, reject) => (fail = reject));
  pressSend();
  pressSend();
  await waitFor(() => expect(sent()).toHaveLength(1));
  pressSend();
  await act(async () => fail({ code: "store_failed" }));
  expect((await screen.findByRole("alert")).textContent).toContain("Database error");
  expect(sent()).toHaveLength(1);
  send = () => null;
  pressSend();
  await waitFor(() => expect(sent()).toHaveLength(2));
});

const file = (name: string, content = "x", mime = "") => new File([content], name, { type: mime });
const transfer = (files: File[], folders: string[] = []) => ({
  types: ["Files"],
  files,
  getData: () => "",
  items: [
    ...files.map((item) => ({ kind: "file", type: item.type, getAsFile: () => item })),
    ...folders.map((name) => ({
      kind: "file",
      type: "",
      getAsFile: () => file(name),
      webkitGetAsEntry: () => ({ isDirectory: true, name }),
    })),
  ],
});
const drop = (target: Element, ...args: Parameters<typeof transfer>) =>
  fireEvent.drop(target, { dataTransfer: transfer(...args) });
const listed = () =>
  within(screen.getByRole("region", { name: "Attachments" }))
    .queryAllByRole("listitem")
    .map((item) => item.textContent);

test("files that are dropped anywhere are attached, and a save follows", async () => {
  await open();
  drop(field("Subject"), [file("报告.pdf", "12345"), file("photo.png", "1", "image/png")]);
  drop(document.body, [file("tool.exe")], ["Folder"]);
  await screen.findByText("tool.exe");
  await waitFor(() => expect(listed()).toHaveLength(4));
  expect(listed().slice(0, 3).join()).toMatch(/报告\.pdf.*photo\.png.*tool\.exe/);
  expect(listed()[3]).toMatch(/^Folder.*Folders cannot be attached/);
  expect(screen.getByText("tool.exe may be rejected")).toBeTruthy();
  expect(callsOf("action_add_picture")).toEqual([]);
  // Nothing else was changed, but the draft has to be shown and uploaded.
  await waitFor(() => expect(callsOf("action_save_draft").length).toBeGreaterThan(0));

  fireEvent.click(screen.getByRole("button", { name: "Dismiss Folder" }));
  fireEvent.click(screen.getByRole("button", { name: "Remove tool.exe" }));
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Attach files" }));
  expect(listed()).toHaveLength(2);
  await waitFor(() => expect(saves().at(-1)?.removedFiles).toEqual(["id-tool.exe"]));
});

test("large files go to Rust in parts, in their order", async () => {
  await open();
  drop(document.body, [new File([new Uint8Array(PART_BYTES * 2 + 5)], "a.bin")]);
  await waitFor(() => expect(callsOf("action_finish_file")).toEqual([{ fileId: "a.bin" }]));
  const parts = callsOf("action_add_file_part") as Uint8Array[];
  expect(parts.map((part) => part.length)).toEqual([PART_BYTES, PART_BYTES, 5]);
});

test("in the text, pictures are shown and other files attached", async () => {
  await open();
  const files = [file("a.png", "x", "image/png"), file("b.svg", "x", "image/svg+xml")];
  paste(body(), {}, files);
  await waitFor(() => expect(body().querySelector("img[src]")).toBeTruthy());
  await waitFor(() => expect(listed()).toEqual([expect.stringMatching(/^b\.svg/)]));
  // Outside of the text, pictures are files as well.
  fireEvent.paste(field("Subject"), { clipboardData: transfer([files[0] as File]) });
  await waitFor(() => expect(listed()).toHaveLength(2));
});

test("dragging files says where they go", async () => {
  await open();
  const zones = () => [...document.querySelectorAll("[data-drop-zone]")].map((z) => z.textContent);
  fireEvent.dragOver(document.body, { dataTransfer: transfer([file("a.png", "x", "image/png")]) });
  expect(zones()).toEqual([
    "Drop files to attach",
    expect.stringContaining("Images go into the text"),
  ]);
  await waitFor(() => expect(zones()).toEqual([]), { timeout: 2000 });
  fireEvent.dragOver(body(), { dataTransfer: transfer([file("a.pdf", "x", "application/pdf")]) });
  expect(zones()).toEqual(["Drop files to attach"]);
  drop(document.querySelector("[data-drop-zone]") as Element, [file("a.pdf")]);
  expect(zones()).toEqual([]);
  await waitFor(() => expect(listed()).toHaveLength(1));
});

test("chosen files are added, and the others explained", async () => {
  picked = [
    { id: "a.txt", name: "a.txt", size: 1, code: null },
    { id: null, name: "b.txt", size: 0, code: "file_unreadable" },
    { id: "c.txt", name: "c.txt", size: 1, code: null },
  ];
  const known = onFile;
  onFile = (command, args) =>
    args.fileId === "c.txt" ? Promise.reject({ code: "store_failed" }) : known(command, args);
  await open();
  fireEvent.keyDown(body(), { key: "A", ctrlKey: true, shiftKey: true });
  await waitFor(() => expect(listed()).toHaveLength(3));
  await waitFor(() => expect(listed().at(-1)).toContain("Database error"));
  expect(listed()[1]).toMatch(/^b\.txt.*Cannot read file/);
});

test("nothing is sent or closed while a file is being added", async () => {
  await open();
  type(field("To"), "a@example.com,");
  type(field("Subject"), "Hi");
  let finish: (added: unknown) => void = () => {};
  const known = onFile;
  onFile = (command, args) =>
    command === "action_finish_file" ? new Promise((done) => (finish = done)) : known(command, args);
  drop(document.body, [file("a.txt")]);
  await waitFor(() => expect(callsOf("action_finish_file")).toHaveLength(1));
  expect(screen.getByRole("progressbar", { name: "Adding a.txt" })).toBeTruthy();
  pressSend();
  expect((await screen.findByRole("alert")).textContent).toContain("still being added");
  await act(() => emit(CLOSE_EVENT));
  await act(() => new Promise((resolve) => setTimeout(resolve, 50)));
  expect(callsOf("action_close_composition")).toEqual([]);
  expect(sent()).toEqual([]);
  await act(async () => finish(attachment("f", "a.txt", 1)));
  await waitFor(() => expect(callsOf("action_close_composition")).toHaveLength(1));
  const commands = calls.map(({ command }) => command);
  expect(commands.lastIndexOf("action_save_draft")).toBeGreaterThan(
    commands.lastIndexOf("action_finish_file"),
  );
});

test("a file that cannot be added keeps the window open", async () => {
  await open();
  const known = onFile;
  onFile = (command, args) =>
    command === "action_finish_file"
      ? new Promise((_, fail) => setTimeout(() => fail({ code: "file_unreadable" }), 50))
      : known(command, args);
  drop(document.body, [file("a.txt")]);
  await act(() => emit(CLOSE_EVENT));
  expect((await screen.findByRole("alert")).textContent).toContain("Cannot read file");
  expect(callsOf("action_close_composition")).toEqual([]);
  // The user has seen it.
  await act(() => emit(CLOSE_EVENT));
  await waitFor(() => expect(callsOf("action_close_composition")).toHaveLength(1));
});

test("adding a file can be cancelled", async () => {
  await open();
  let next: () => void = () => {};
  const known = onFile;
  onFile = (command, args) =>
    command === "action_add_file_part" ? new Promise<void>((done) => (next = done)) : known(command, args);
  drop(document.body, [file("a.txt"), file("b.txt")]);
  await waitFor(() => expect(callsOf("action_add_file_part")).toHaveLength(1));
  fireEvent.click(screen.getByRole("button", { name: "Cancel adding a.txt" }));
  fireEvent.click(screen.getByRole("button", { name: "Cancel adding b.txt" }));
  expect(screen.queryByRole("region", { name: "Attachments" })).toBeNull();
  await act(async () => next());
  expect(callsOf("action_cancel_file")).toContainEqual({ fileId: "a.txt" });
  expect(callsOf("action_finish_file")).toEqual([]);
  expect(callsOf("action_start_file")).toHaveLength(1);
});

test("the bar at the top takes files, and does not move the window meanwhile", async () => {
  const agent = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/143.0 Edg/143.0";
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(agent);
  await open();
  const bar = () => document.querySelector(".drag");
  expect(bar()).toBeTruthy();
  const dataTransfer = { types: ["Files"], items: [{ kind: "file", type: "" }], files: [] };
  fireEvent.dragEnter(document.body, { dataTransfer });
  fireEvent.dragOver(document.body, { dataTransfer });
  expect(bar()).toBeNull();
  drop(document.body, [file("a.txt")]);
  await waitFor(() => expect(bar()).toBeTruthy());
});

test("a file that is cancelled before Rust has given it an ID is not left there", async () => {
  await open();
  let start: (id: string) => void = () => {};
  const known = onFile;
  onFile = (command, args) =>
    command === "action_start_file"
      ? new Promise<string>((done) => (start = done))
      : known(command, args);
  drop(document.body, [file("a.txt")]);
  await waitFor(() => expect(callsOf("action_start_file")).toHaveLength(1));
  fireEvent.click(screen.getByRole("button", { name: "Cancel adding a.txt" }));
  await act(async () => start("a.txt"));
  await waitFor(() => expect(callsOf("action_cancel_file")).toEqual([{ fileId: "a.txt" }]));
  expect(callsOf("action_finish_file")).toEqual([]);
});

test("everything that may be missing is one question", async () => {
  await open();
  type(field("To"), "a@example.com,");
  act(() => void editorView().view.dispatch(editorView().view.state.tr.insertText("见附件")));
  pressSend();
  const dialog = await screen.findByRole("dialog", { name: "Send message?" });
  expect(dialog.textContent).toMatch(/No subject.*No attachment/);
  picked = [{ id: "a.txt", name: "a.txt", size: 1, code: null }];
  fireEvent.click(within(dialog).getByRole("button", { name: "Attach files" }));
  await waitFor(() => expect(listed()).toHaveLength(1));
  await waitFor(() => expect(screen.queryByRole("progressbar")).toBeNull());
  type(field("Subject"), "Hi");
  pressSend();
  await waitFor(() => expect(sent()).toHaveLength(1));
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("the size of the message is explained before it is sent", async () => {
  state = { ...state, size: 30 * 1024 * 1024, maxSize: 100 * 1024 * 1024 };
  await open();
  type(field("Subject"), "Hi");
  expect((await screen.findByText(/most mailboxes/)).textContent).toMatch(/30 MB.*25 MB/);
  state = { ...state, maxSize: 20 * 1024 * 1024 };
  type(field("Subject"), "Hello");
  expect((await screen.findByRole("alert")).textContent).toMatch(/30 MB.*limit of 20 MB/);
});

test("the key for sending also works while a question fades, and sends only once", async () => {
  vi.stubGlobal("matchMedia", () => Object.assign(new EventTarget(), { matches: false }));
  await open();
  type(field("To"), "a@example.com,");
  const question = () => screen.findByRole("dialog", { name: "Send without subject?" });
  const press = () => fireEvent.keyDown(document.body, { key: "Enter", ctrlKey: true });
  // happy-dom does not give the focus back.
  const { close } = HTMLDialogElement.prototype;
  vi.spyOn(HTMLDialogElement.prototype, "close").mockImplementation(function (
    this: HTMLDialogElement,
  ) {
    close.call(this);
    field("Subject").focus();
  });
  pressSend();
  fireEvent.click(within(await question()).getByRole("button", { name: "Continue editing" }));
  expect(screen.getByRole("dialog").hasAttribute("data-leaving")).toBe(true);
  press();
  await waitFor(() =>
    expect(screen.getByRole("dialog").hasAttribute("data-leaving")).toBe(false),
  );
  expect(sent()).toHaveLength(0);

  fireEvent.click(within(await question()).getByRole("button", { name: "Send anyway" }));
  press();
  press();
  await waitFor(() => expect(sent()).toHaveLength(1));
  await act(() => new Promise((done) => setTimeout(done, 50)));
  expect(sent()).toHaveLength(1);
  expect(screen.queryByRole("dialog")).toBeNull();
});

test("the window can ask to close while another question fades", async () => {
  vi.stubGlobal("matchMedia", () => Object.assign(new EventTarget(), { matches: false }));
  await open();
  type(field("Subject"), "Hi");
  await act(async () => {});
  save = () => {
    throw { code: "storage" };
  };
  fireEvent.click(screen.getByRole("button", { name: "Discard message" }));
  fireEvent.click(
    within(await screen.findByRole("dialog")).getByRole("button", { name: "Continue editing" }),
  );
  expect(screen.getByRole("dialog").hasAttribute("data-leaving")).toBe(true);
  await act(() => emit(CLOSE_EVENT));
  await act(() => new Promise((done) => setTimeout(done, 600)));
  const dialog = screen.getByRole("dialog");
  expect(dialog.hasAttribute("data-leaving")).toBe(false);
  expect(within(dialog).getByRole("heading").textContent).toBe("Close without saving?");
});

test("the question before sending returns the focus to the field that had it", async () => {
  await open();
  type(field("To"), "a@example.com,");
  field("To").focus();
  // What the browser remembers when a dialog opens.
  const before: (Element | null)[] = [];
  vi.spyOn(HTMLDialogElement.prototype, "showModal").mockImplementation(() => {
    before.push(document.activeElement);
  });
  fireEvent.keyDown(field("To"), { key: "Enter", ctrlKey: true });
  await screen.findByRole("heading", { name: "Send without subject?", hidden: true });
  expect(before).toEqual([field("To")]);
});

test("what is selected in the text is only marked while a field has the focus, not a menu", async () => {
  await open();
  const editor = editorView();
  const marked = () => {
    act(() => void editor.view.dispatch(editor.state.tr));
    return body().querySelector("[data-selected]")?.textContent;
  };
  act(() => {
    editor.commands.setContent("<p>one two</p>");
    editor.commands.setTextSelection({ from: 1, to: 4 });
    field("Subject").focus();
  });
  expect(marked()).toBe("one");
  // The browser would forget which words are misspelled if the text changed for the menu.
  const menu = document.createElement("div");
  menu.dataset.contextMenu = "";
  document.body.append(menu);
  expect(marked()).toBeUndefined();
  menu.remove();
  expect(marked()).toBe("one");
});
