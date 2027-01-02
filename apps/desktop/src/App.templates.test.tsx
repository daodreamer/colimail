// The templates in the settings.
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { Editor } from "@tiptap/react";
import { expect, test } from "vitest";

import { App } from "./App";
import type { TemplateView } from "./bindings/TemplateView";
import { TEMPLATES_EVENT } from "./templates-request";
import { client, serve, type Mailbox } from "./test-app";

const template = (id: number, name: string, html = `<p>Text ${id}</p>`): TemplateView => ({
  id,
  name,
  html,
});

/** Starts with the settings open, because a window for writing has asked for the templates. */
async function start(change: Mailbox = {}) {
  const calls = serve({ templatesRequest: true, ...change });
  render(<App client={client()} />);
  const settings = await screen.findByRole("dialog", { name: "Settings" });
  const group = within(settings).getByRole("region", { name: "Templates" });
  await within(group).findByRole("button", { name: "New template" });
  const changes = () =>
    calls
      .filter(({ command }) => /^action_(add|change|delete)_template$/.test(command))
      .map(({ command, args }) => [command.split("_")[1], args]);
  return { group, changes };
}
const names = (group: HTMLElement) =>
  within(group)
    .queryAllByRole("button", { name: /^Change template/ })
    .map((button) => /“(.*)”/.exec(button.title)?.[1]);
const press = (around: HTMLElement, name: string) =>
  fireEvent.click(within(around).getByRole("button", { name }));
const text = async (dialog: HTMLElement) =>
  (await within(dialog).findByRole("textbox", { name: "Text of the template" })) as HTMLElement & {
    editor: Editor;
  };
const write = (field: { editor: Editor }, html: string) =>
  act(() => void field.editor.commands.setContent(html, { emitUpdate: true }));
const isClosed = (name: string) =>
  waitFor(() => expect(screen.queryByRole("dialog", { name })).toBeNull());

test("a window for writing leads to the templates, also when the settings are open", async () => {
  const mailbox: Mailbox = { templatesRequest: true };
  const { group } = await start(mailbox);
  const add = within(group).getByRole("button", { name: "New template" });
  await waitFor(() => expect(document.activeElement).toBe(add));
  expect(within(group).getByText("No templates")).toBeTruthy();
  screen.getByRole("button", { name: /^Close/ }).focus();
  await act(() => emit(TEMPLATES_EVENT));
  // It was not asked for again.
  expect(document.activeElement).not.toBe(add);
});

test("they are in the order of their names, and can have the same", async () => {
  const long = "Long ".repeat(40).trim();
  const templates = [
    template(1, "Same"),
    template(2, "item 10"),
    template(3, "Item 2", ""),
    template(4, "Same"),
    template(5, long),
  ];
  const { group } = await start({ templates });
  await waitFor(() => expect(names(group)).toEqual(["Item 2", "item 10", long, "Same", "Same"]));
  expect(within(group).getByText(long).title).toBe(long);
  expect(within(group).getByText("No text")).toBeTruthy();
  // Each button belongs to its own one.
  fireEvent.click(within(group).getAllByRole("button", { name: /Change template “Same”/ })[1] as Element);
  const dialog = await screen.findByRole("dialog", { name: "Template" });
  expect((await text(dialog)).textContent).toBe("Text 4");
});

test("a new template is kept from the first words on, and only once", async () => {
  const { group, changes } = await start();
  press(group, "New template");
  const dialog = await screen.findByRole("dialog", { name: "New template" });
  const name = within(dialog).getByRole("textbox", { name: "Name" });
  expect(document.activeElement).toBe(name);
  const field = await text(dialog);
  // The name still has the focus when the editor comes later.
  expect(document.activeElement).toBe(name);
  expect(within(dialog).getByRole("button", { name: "Bold" })).toBeTruthy();
  for (const missing of ["Insert images", "Insert signature", "Templates"]) {
    expect(within(dialog).queryByRole("button", { name: missing })).toBeNull();
  }
  write(field, "<p>Hello</p>");
  await waitFor(() =>
    expect(changes()).toEqual([["add", { name: "Untitled template", html: "<p>Hello</p>" }]]),
  );
  fireEvent.change(name, { target: { value: " Greeting " } });
  press(dialog, "Close");
  await isClosed("New template");
  expect(changes().slice(1)).toEqual([
    ["change", { template: { id: 1, name: "Greeting", html: "<p>Hello</p>" } }],
  ]);
  await waitFor(() => expect(names(group)).toEqual(["Greeting"]));
  expect(within(group).getByText("Hello")).toBeTruthy();
});

test("what was written just before closing is kept, and nothing is added for nothing", async () => {
  const { group, changes } = await start();
  press(group, "New template");
  press(await screen.findByRole("dialog", { name: "New template" }), "Close");
  await isClosed("New template");
  expect(changes()).toEqual([]);
  press(group, "New template");
  const dialog = await screen.findByRole("dialog", { name: "New template" });
  fireEvent.change(within(dialog).getByRole("textbox", { name: "Name" }), { target: { value: "A" } });
  press(dialog, "Close");
  // A template can have no text yet.
  await waitFor(() => expect(names(group)).toEqual(["A"]));
  expect(changes()).toEqual([["add", { name: "A", html: "" }]]);
});

test("a name and a text are changed at once, and a failure is said", async () => {
  let refuse: string | null = null;
  const { group, changes } = await start({
    templates: [template(7, "Old")],
    changeTemplate: () => {
      if (refuse) {
        throw { code: refuse };
      }
    },
  });
  await waitFor(() => expect(names(group)).toEqual(["Old"]));
  press(group, "Change template “Old”");
  const dialog = await screen.findByRole("dialog", { name: "Template" });
  const name = within(dialog).getByRole<HTMLInputElement>("textbox", { name: "Name" });
  expect(name.value).toBe("Old");
  fireEvent.change(name, { target: { value: "New" } });
  await waitFor(() => expect(names(group)).toEqual(["New"]));
  refuse = "template_too_long";
  write(await text(dialog), "<p>Much</p>");
  expect((await within(dialog).findByRole("alert")).textContent).toBe("Template too long");
  refuse = null;
  write(await text(dialog), "<p>Less</p>");
  await waitFor(() => expect(within(dialog).queryByRole("alert")).toBeNull());
  expect(changes().at(-1)).toEqual(["change", { template: { id: 7, name: "New", html: "<p>Less</p>" } }]);
});

test("one is only deleted after a question, and the focus stays in the settings", async () => {
  const { group, changes } = await start({ templates: [template(1, "A"), template(2, "B")] });
  await waitFor(() => expect(names(group)).toEqual(["A", "B"]));
  const ask = async (name: string) => {
    const button = within(group).getByRole("button", { name: `Delete template “${name}”` });
    button.focus();
    fireEvent.click(button);
    return screen.findByRole("dialog", { name: `Delete “${name}”?` });
  };
  let dialog = await ask("A");
  expect(within(dialog).getByText("Cannot be restored once deleted")).toBeTruthy();
  press(dialog, "Cancel");
  await isClosed("Delete “A”?");
  expect(changes()).toEqual([]);
  dialog = await ask("A");
  press(dialog, "Delete");
  await waitFor(() => expect(names(group)).toEqual(["B"]));
  expect(changes()).toEqual([["delete", { id: 1 }]]);
  await waitFor(() =>
    expect(document.activeElement).toBe(within(group).getByRole("button", { name: "New template" })),
  );
});
