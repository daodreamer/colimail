// @vitest-environment happy-dom
import { emit } from "@tauri-apps/api/event";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

import type { MenuChoice, MenuCommand, MenuView } from "../api";
import { NO_RECIPIENTS, RecipientField, type RecipientDraft } from "../compose/recipient-field";
import { I18nProvider } from "../i18n";
import { ContextMenu, MENU_EVENT } from "./context-menu";
import { Popover } from "./popover";

const EDITING: [MenuCommand, boolean][] = [
  ["cut", true],
  ["copy", true],
  ["paste", true],
  ["select_all", true],
];
const view = (more: Partial<MenuView> = {}): MenuView => ({
  x: 20,
  y: 30,
  isMessage: false,
  commands: EDITING,
  link: null,
  suggestions: [],
  ...more,
});

let views: Map<number, MenuView>;
let answers: { id: number; choice: MenuChoice | null; focus: Element | null }[];
const copied = vi.fn((_text: string) => Promise.resolve());

beforeEach(() => {
  views = new Map();
  answers = [];
  copied.mockClear();
  vi.spyOn(navigator.clipboard, "writeText").mockImplementation(copied);
  mockIPC(
    (command, args) => {
      const { id, choice } = args as { id: number; choice: MenuChoice | null };
      if (command === "query_menu") {
        const found = views.get(id) ?? null;
        views.delete(id);
        return found;
      }
      if (command === "action_answer_menu") {
        answers.push({ id, choice, focus: document.activeElement });
      }
      return null;
    },
    { shouldMockEvents: true },
  );
});
afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  clearMocks();
  vi.restoreAllMocks();
  document.body.replaceChildren();
});

function Page({ children }: { children?: React.ReactNode }) {
  return (
    <QueryClientProvider client={new QueryClient()}>
      <I18nProvider language="en">
        {children}
        <ContextMenu />
      </I18nProvider>
    </QueryClientProvider>
  );
}

/** What the browser and Rust do. Returns whether the browser would show a menu there at all. */
async function press(element: Element, id: number, what: MenuView): Promise<boolean> {
  if (!what.isMessage && !fireEvent.contextMenu(element, { button: 2, clientX: what.x, clientY: what.y })) {
    return false;
  }
  views.set(id, what);
  await act(() => emit(MENU_EVENT, id));
  // The page asks for it, and then shows a menu or ends it.
  await waitFor(() =>
    expect(screen.queryByRole("menu") ?? answers.find((answer) => answer.id === id)).toBeTruthy(),
  );
  return true;
}
const items = () => screen.queryAllByRole("menuitem").map((item) => item.textContent);
const choose = (name: string) => act(async () => screen.getByRole("menuitem", { name }).click());
const listening = async (page: React.ReactElement) => {
  const result = render(page);
  await act(async () => {});
  return result;
};

test("a field has everything, and what is chosen is done with the focus back in it", async () => {
  await listening(
    <Page>
      <input aria-label="Name" />
    </Page>,
  );
  const field = screen.getByLabelText("Name");
  field.focus();
  await press(field, 1, view({ commands: [["cut", false], ["copy", false], ["paste", true], ["select_all", true]] }));
  expect(items()).toEqual(["Cut", "Copy", "Paste", "Select all"]);
  // What cannot be used does not get the focus.
  const paste = screen.getByRole("menuitem", { name: "Paste" });
  expect(document.activeElement).toBe(paste);
  expect(screen.getByRole<HTMLButtonElement>("menuitem", { name: "Cut" }).disabled).toBe(true);
  fireEvent.keyDown(paste, { key: "ArrowUp" });
  expect(document.activeElement?.textContent).toBe("Select all");
  await choose("Paste");
  expect(screen.queryByRole("menu")).toBeNull();
  expect(answers).toEqual([{ id: 1, choice: { command: "paste" }, focus: field }]);
});

test("every way to close it ends the request, and once", async () => {
  await listening(
    <Page>
      <input aria-label="Name" />
      <button type="button">Other</button>
    </Page>,
  );
  const field = screen.getByLabelText("Name");
  const ways = [
    () => fireEvent.keyDown(document.activeElement as Element, { key: "Escape" }),
    () => fireEvent.pointerDown(screen.getByRole("button", { name: "Other" })),
    () => fireEvent(window, new Event("blur")),
    () => fireEvent(window, new Event("resize")),
  ];
  for (const [index, way] of ways.entries()) {
    field.focus();
    await press(field, index + 1, view());
    expect(screen.getAllByRole("menu")).toHaveLength(1);
    await act(async () => void way());
    expect(screen.queryByRole("menu")).toBeNull();
    expect(answers.splice(0)).toEqual([{ id: index + 1, choice: null, focus: field }]);
  }
});

test("a request that is over or that has nothing shows no menu", async () => {
  await listening(
    <Page>
      <input aria-label="Name" />
    </Page>,
  );
  const field = screen.getByLabelText("Name");
  await act(() => emit(MENU_EVENT, 7));
  await act(async () => {});
  expect(screen.queryByRole("menu")).toBeNull();
  await press(field, 8, view({ commands: [["cut", false], ["copy", false], ["paste", false], ["select_all", false]] }));
  expect(screen.queryByRole("menu")).toBeNull();
  expect(answers).toMatchObject([{ id: 8, choice: null }]);
});

test("the menu closes when what it is about is gone or something comes in front of it", async () => {
  function Changing({ shows, asks }: { shows: boolean; asks: boolean }) {
    return (
      <Page>
        {shows && <input aria-label="Name" />}
        <dialog open={asks}>Question</dialog>
      </Page>
    );
  }
  const { rerender } = await listening(<Changing shows asks={false} />);
  await press(screen.getByLabelText("Name"), 1, view());
  rerender(<Changing shows={false} asks={false} />);
  // The answer comes after the menu is gone, once it has given the focus back.
  await waitFor(() => expect(answers).toMatchObject([{ id: 1, choice: null }]));
  expect(screen.queryByRole("menu")).toBeNull();
  answers = [];

  rerender(<Changing shows asks={false} />);
  await press(screen.getByLabelText("Name"), 2, view());
  rerender(<Changing shows asks />);
  await waitFor(() => expect(answers).toMatchObject([{ id: 2, choice: null }]));
  expect(screen.queryByRole("menu")).toBeNull();
});

test("a window that is closed or broken does not leave a request behind", async () => {
  const { unmount } = await listening(
    <Page>
      <input aria-label="Name" />
    </Page>,
  );
  await press(screen.getByLabelText("Name"), 1, view());
  unmount();
  await waitFor(() => expect(answers).toMatchObject([{ id: 1, choice: null }]));
});

test("a message has what can be used, and links are copied as they really are", async () => {
  await listening(<Page />);
  const frame = document.createElement("iframe");
  document.body.append(frame);
  frame.focus();
  const message = view({
    isMessage: true,
    commands: [["copy", false], ["copy_image", true], ["save_image", true], ["select_all", true]],
    link: { text: "https://example.com/a?b=1&c=2", isMail: false },
  });
  await press(frame, 1, message);
  expect(items()).toEqual(["Copy link", "Select all", "Copy image", "Save image as…"]);
  expect(screen.getAllByRole("separator")).toHaveLength(2);
  await choose("Copy link");
  expect(copied.mock.calls).toEqual([["https://example.com/a?b=1&c=2"]]);
  expect(answers.splice(0)).toEqual([{ id: 1, choice: null, focus: frame }]);

  await press(frame, 2, { ...message, link: { text: "a@x.example", isMail: true } });
  await choose("Copy email address");
  expect(copied).toHaveBeenLastCalledWith("a@x.example");
  await press(frame, 3, message);
  await choose("Select all");
  expect(answers.at(-1)).toEqual({ id: 3, choice: { command: "select_all" }, focus: frame });
});

test("nothing is done to what has the focus instead", async () => {
  await listening(
    <Page>
      <input aria-label="Name" />
      <input aria-label="Other" />
    </Page>,
  );
  const field = screen.getByLabelText("Name");
  field.focus();
  await press(field, 1, view());
  // Something takes it in the moment in which the menu closes.
  const other = screen.getByLabelText("Other");
  vi.spyOn(field, "focus").mockImplementation(() => other.focus());
  await choose("Paste");
  expect(answers).toEqual([{ id: 1, choice: null, focus: other }]);
});

test("suggestions come first and are chosen by their place", async () => {
  await listening(
    <Page>
      <div contentEditable suppressContentEditableWarning tabIndex={0}>
        <p>beautifull</p>
      </div>
    </Page>,
  );
  const word = screen.getByText("beautifull");
  const editor = word.parentElement as HTMLElement;
  editor.focus();
  // Words can be the same as commands.
  await press(word, 1, view({ suggestions: ["Copy", "beautiful"] }));
  expect(items()).toEqual(["Copy", "beautiful", "Cut", "Copy", "Paste", "Select all"]);
  await choose("beautiful");
  expect(answers).toEqual([{ id: 1, choice: { suggestion: 1 }, focus: editor }]);
});

test("a text of the page can be selected as a whole, without the rest", async () => {
  await listening(
    <Page>
      <p>Before</p>
      <pre data-whole-text="">The text</pre>
    </Page>,
  );
  const text = screen.getByText("The text");
  await press(text, 1, view({ commands: [["copy", false]] }));
  expect(items()).toEqual(["Select all"]);
  await choose("Select all");
  expect(getSelection()?.toString()).toBe("The text");
  expect(answers).toMatchObject([{ id: 1, choice: null }]);
  await press(text, 2, view({ commands: [["copy", true]] }));
  expect(items()).toEqual(["Copy", "Select all"]);
  await choose("Copy");
  expect(answers.at(-1)).toMatchObject({ id: 2, choice: { command: "copy" } });
});

test("there is no menu where nothing can be done", async () => {
  await listening(
    <Page>
      <p>Words</p>
      <button type="button">Button</button>
      <input type="checkbox" aria-label="Box" />
      <input disabled aria-label="Off" />
      <input type="password" aria-label="Password" />
      <textarea aria-label="Area" />
    </Page>,
  );
  const opens = (element: Element) => fireEvent.contextMenu(element, { clientX: 5, clientY: 5 });
  for (const element of [
    screen.getByText("Words"),
    screen.getByRole("button"),
    screen.getByLabelText("Box"),
    screen.getByLabelText("Off"),
    document.body,
  ]) {
    expect(opens(element)).toBe(false);
  }
  expect(opens(screen.getByLabelText("Password"))).toBe(true);
  expect(opens(screen.getByLabelText("Area"))).toBe(true);
  // What is selected can be copied, wherever it is.
  const words = screen.getByText("Words");
  getSelection()?.selectAllChildren(words);
  vi.spyOn(Range.prototype, "getClientRects").mockReturnValue([
    new DOMRect(0, 0, 50, 10),
  ] as unknown as DOMRectList);
  expect(opens(words)).toBe(true);
  expect(fireEvent.contextMenu(words, { clientX: 5, clientY: 40 })).toBe(false);
});

test("in a dialog the menu is a part of it, and a panel stays open for the menu of its field", async () => {
  const onClose = vi.fn();
  await listening(
    <Page>
      <dialog open>
        <Popover role="dialog" label="Fonts" place={{ x: 0, y: 0 }} focus="input" opener={document.body} onClose={onClose}>
          <input aria-label="Font" />
        </Popover>
        <input aria-label="Name" />
      </dialog>
    </Page>,
  );
  await press(screen.getByLabelText("Name"), 1, view());
  expect(screen.getByRole("menu").parentElement?.tagName).toBe("DIALOG");
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  await act(async () => {});

  const font = screen.getByLabelText("Font");
  font.focus();
  expect(await press(font, 2, view())).toBe(true);
  fireEvent.pointerDown(screen.getByRole("menuitem", { name: "Paste" }));
  await choose("Paste");
  expect(onClose).not.toHaveBeenCalled();
  expect(answers.at(-1)).toEqual({ id: 2, choice: { command: "paste" }, focus: font });
});

function Recipients() {
  const [value, setValue] = useState<RecipientDraft>(NO_RECIPIENTS);
  return (
    <>
      <RecipientField label="To" value={value} accountId={1} others={[]} onChange={setValue} />
      <input aria-label="Subject" />
    </>
  );
}

test("an address that is being typed stays as it is for the menu, but not if the focus goes elsewhere", async () => {
  await listening(
    <Page>
      <Recipients />
    </Page>,
  );
  const field = screen.getByRole<HTMLInputElement>("combobox");
  const chips = () => within(screen.getByRole("list")).queryAllByRole("listitem").length;
  field.focus();
  fireEvent.change(field, { target: { value: "anna@" } });
  await press(field, 1, view());
  expect([field.value, chips()]).toEqual(["anna@", 0]);
  await choose("Paste");
  expect([field.value, chips(), document.activeElement]).toEqual(["anna@", 0, field]);

  await press(field, 2, view());
  const subject = screen.getByLabelText("Subject");
  vi.spyOn(field, "focus").mockImplementation(() => subject.focus());
  await act(async () => void fireEvent.pointerDown(subject));
  expect([field.value, chips()]).toEqual(["", 1]);
});
