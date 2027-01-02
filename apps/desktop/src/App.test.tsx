import type { Editor } from "@tiptap/core";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { App } from "./App";
import type { AccountView } from "./bindings/AccountView";
import type { Event } from "./bindings/Event";
import type { FailureView } from "./bindings/FailureView";
import type { MailTarget } from "./bindings/MailTarget";
import type { MessageRow } from "./bindings/MessageRow";
import type { Opened } from "./bindings/Opened";
import type { OutboxEntry } from "./bindings/OutboxEntry";
import type { StrayDraft } from "./bindings/StrayDraft";
import type { UpdateState } from "./bindings/UpdateState";
import { UPDATE_EVENT } from "./components/updates";
import { OPEN_EVENT } from "./mail-target";
import { SIGNATURE_EVENT } from "./signature-request";
import { MAIL_EVENT } from "./queries";
import { reloadSettings, updateSettings } from "./settings";
import {
  account,
  changed,
  chosen,
  client,
  events,
  folder,
  formatted,
  type Mailbox,
  many,
  message,
  messageOptions,
  noticeArea,
  PREFERENCES,
  scrollList,
  searchNow,
  serve,
  twoAccounts,
} from "./test-app";

test("opens the inbox of the first account and shows a chosen message", async () => {
  serve({
    folders: [folder(11, "Archive"), folder(10, "INBOX", { role: "inbox", unread: 2 })],
    messages: { 10: [message(1, "Hello"), message(2, "World", { seen: false })] },
  });
  render(<App client={client()} />);

  expect(await screen.findByText("Hello")).toBeTruthy();
  const inbox = screen.getByRole("button", { name: /^Inbox(?! actions)/ });
  expect(inbox.getAttribute("aria-current")).toBe("page");
  expect(inbox.textContent).toContain("2 unread");
  expect(screen.getByText("Up to date")).toBeTruthy();
  expect(screen.getByText("No message selected")).toBeTruthy();

  fireEvent.click(screen.getByText("World"));
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(screen.getByRole("heading", { level: 1 }).textContent).toBe("World");
});

test("switching folders clears the chosen message", async () => {
  serve({
    folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
    messages: { 10: [message(1, "In inbox")], 11: [message(2, "In work")] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("In inbox"));
  expect(await screen.findByText("Text of 1")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Work" }));
  expect(await screen.findByText("In work")).toBeTruthy();
  expect(screen.getByText("No message selected")).toBeTruthy();
});

test("shows that a message is downloading, then its text when an event says it changed", async () => {
  let ready = false;
  serve({
    messages: { 10: [message(1, "Big")] },
    opened: () =>
      ready
        ? { kind: "ready", text: "Finally", hasHtml: false, remotePictures: { kind: "none" }, attachments: [], recipients: { to: [], cc: [], bcc: [] } }
        : { kind: "downloading" },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Big"));
  expect(await screen.findByText("Downloading…")).toBeTruthy();

  ready = true;
  const event: Event = { kind: "changed", accounts: [], folders: [], messages: [1] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Finally")).toBeTruthy();
});

test("explains a failed download in words", async () => {
  serve({ messages: { 10: [message(1, "Lost")] }, opened: () => ({ kind: "downloading" }) });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Lost"));
  await screen.findByText("Downloading…");

  const event: Event = {
    kind: "download_failed",
    messageId: 1,
    error: { code: "server_unavailable" },
  };
  await act(() => emit(MAIL_EVENT, event));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Failed to download message: Server unavailable",
  );
});

test("says why the proxy keeps pictures away, and tries again", async () => {
  const opened: Opened = {
    kind: "ready",
    text: "Hi",
    hasHtml: true,
    remotePictures: { kind: "shown" },
    attachments: [],
    recipients: { to: [], cc: [], bcc: [] },
  };
  serve({ messages: { 10: [message(1, "News")] }, opened: () => opened });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("News"));
  const frame = await screen.findByTitle("Message");
  const event: Event = { kind: "pictures_failed", messageId: 1, error: { code: "proxy_unknown" } };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Images not loaded: System proxy unusable")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(screen.queryByText(/^Images not loaded/)).toBeNull());
  expect(screen.getByTitle("Message")).not.toBe(frame);
  expect(document.activeElement?.tagName).toBe("ARTICLE");
});

test("shows the reason when an account has trouble", async () => {
  serve({ accounts: [account("login_required", "login_refused")] });
  render(<App client={client()} />);
  const status = await screen.findByText(/^Sign-in required/);
  expect(status.textContent).toContain("Authentication failed");
  // Not only for screen readers or under the mouse.
  expect(status.classList.contains("sr-only")).toBe(false);
  expect(heading("a@example.com").getAttribute("aria-describedby")).toBe(status.id);
});

/** The button with the address of an account. */
const heading = (email: string) =>
  within(screen.getByRole("heading", { level: 2, name: new RegExp(`^${email}`) })).getByRole("button");
const storedFolds = () =>
  JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").collapsedAccounts ?? [];

test("accounts with the same name can be told apart", async () => {
  const named = (id: number) => ({ ...account("up_to_date", null, id), displayName: "Lin" });
  serve({ ...twoAccounts, accounts: [named(1), named(2)] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const names = screen.getAllByRole("heading", { level: 2 }).map((item) => item.textContent);
  expect(names).toEqual(["a@example.com", "b@example.com"]);
  expect(heading("b@example.com").title).toBe("b@example.com");
});

test("the folders of an account fold up, stay so, and F6 still gets to the open one", async () => {
  serve(twoAccounts);
  const first = render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Work(?! actions)/ }));
  await screen.findByText("Five");
  const folders = () =>
    document.getElementById(heading("b@example.com").getAttribute("aria-controls") ?? "");
  expect(heading("b@example.com").getAttribute("aria-expanded")).toBe("true");
  expect(heading("b@example.com").textContent).not.toContain("unread");
  expect(folders()?.inert).toBe(false);

  fireEvent.click(heading("b@example.com"));
  expect(heading("b@example.com").getAttribute("aria-expanded")).toBe("false");
  expect(heading("b@example.com").textContent).toContain("3 unread");
  expect(heading("b@example.com").getAttribute("aria-current")).toBe("true");
  expect(folders()?.inert).toBe(true);
  expect(folders()?.style.height).toBe("0px");
  expect(heading("a@example.com").getAttribute("aria-expanded")).toBe("true");
  expect(storedFolds()).toEqual([2]);
  // The folder is still open, and the pane focuses what can take it.
  expect(screen.getByText("Five")).toBeTruthy();
  screen.getByRole("listbox").focus();
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement).toBe(heading("b@example.com"));

  first.unmount();
  reloadSettings();
  render(<App client={client()} />);
  await screen.findByText("One");
  expect(folders()?.inert).toBe(true);
  expect(folders()?.style.height).toBe("0px");
  fireEvent.click(heading("b@example.com"));
  expect(folders()?.inert).toBe(false);
  expect(folders()?.style.height).toBe("");
  expect(storedFolds()).toEqual([]);
});

test("reads accounts again when an event says they changed", async () => {
  let state: AccountView["status"]["state"] = "syncing";
  serve({ accounts: [] });
  mockIPC(
    (command) => {
      if (command === "query_accounts") {
        return [account(state)];
      }
      if (command === "query_start_problem" || command === "query_update") {
        return null;
      }
      if (["query_folders", "query_failures", "query_saves", "query_stray_drafts", "query_outbox"].includes(command)) {
        return [];
      }
      return "1.0.0";
    },
    events,
  );
  render(<App client={client()} />);
  expect(await screen.findByText("Syncing")).toBeTruthy();

  state = "up_to_date";
  const event: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Up to date")).toBeTruthy();
});

test("says so if the application core does not answer", async () => {
  mockIPC(() => {
    throw new Error("failed");
  }, events);
  render(<App client={client()} />);
  expect(await screen.findByText("Colimail not responding, restart it")).toBeTruthy();
});

test("says so if it cannot follow changes", async () => {
  mockIPC((command) => {
    if (command === "plugin:event|listen") {
      throw new Error("not allowed");
    }
    return command === "query_app_version" ? "1.0.0" : [];
  });
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  render(<App client={client()} />);
  expect(await screen.findByText(/restart Colimail$/)).toBeTruthy();
  expect(error).toHaveBeenCalled();
});

function openSettings() {
  fireEvent.click(screen.getByRole("button", { name: "Account and settings" }));
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
}

test("switches to Chinese and to the dark theme, and remembers both", async () => {
  const calls = serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  openSettings();

  const language = within(screen.getByRole("radiogroup", { name: "Language" }));
  expect(language.getByRole<HTMLInputElement>("radio", { name: "English" }).checked).toBe(true);
  fireEvent.click(language.getByRole("radio", { name: "中文" }));
  expect(await screen.findByText("无邮件")).toBeTruthy();
  expect(screen.getByRole("button", { name: /^收件箱/ })).toBeTruthy();
  expect(document.documentElement.lang).toBe("zh-CN");
  // The tray follows.
  const reported = calls.filter(({ command }) => command === "action_use_language");
  expect(reported.map(({ args }) => args)).toEqual([{ language: "en" }, { language: "zh" }]);

  const theme = within(screen.getByRole("radiogroup", { name: "主题" }));
  fireEvent.click(theme.getByRole("radio", { name: "深色" }));
  expect(theme.getByRole<HTMLInputElement>("radio", { name: "深色" }).checked).toBe(true);
  expect(document.documentElement.classList.contains("dark")).toBe(true);
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}")).toMatchObject({
    language: "zh",
    theme: "dark",
  });
});

test("the font of new messages can be any font of the computer", async () => {
  const calls = serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const list = (name: string) => screen.getByRole<HTMLSelectElement>("combobox", { name });
  await screen.findByRole("option", { name: "SimSun" });
  await waitFor(() => expect(list("Default font").value).toBe("Arial"));
  fireEvent.change(list("Default font"), { target: { value: "SimSun" } });
  fireEvent.change(list("Default font size"), { target: { value: "16" } });
  await waitFor(() => expect(list("Default font size").value).toBe("16"));
  const changes = calls.filter(({ command }) => command === "action_change_preferences");
  expect(changes.at(-1)?.args).toEqual({
    preferences: { ...PREFERENCES, composeFont: "SimSun", composeFontKind: "serif", composeSize: 16 },
  });
});

test("notifications and starting with the computer can be changed", async () => {
  const mailbox: Mailbox = { messages: { 10: [] } };
  const calls = serve(mailbox);
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const box = (name: string) => screen.getByRole<HTMLInputElement>("switch", { name });
  await waitFor(() => expect(box("New mail notifications").checked).toBe(true));

  fireEvent.click(box("Show sender and subject"));
  fireEvent.click(box("New mail notifications"));
  await waitFor(() => expect(box("Show sender and subject").disabled).toBe(true));
  const changes = calls.filter(({ command }) => command === "action_change_preferences");
  expect(changes.map(({ args }) => args)).toEqual([
    { preferences: { ...PREFERENCES, notifyDetails: false } },
    { preferences: { ...PREFERENCES, notify: false, notifyDetails: false } },
  ]);

  const autostart = () => box("Start at login");
  expect(autostart().checked).toBe(false);
  fireEvent.click(autostart());
  await waitFor(() => expect(autostart().checked).toBe(true));
  // What the system does not accept is not shown as if it had.
  mailbox.setAutostart = () => {
    throw { code: "autostart_failed" };
  };
  fireEvent.click(autostart());
  expect(await screen.findByText("Failed to change startup setting")).toBeTruthy();
  await waitFor(() => expect(autostart().checked).toBe(true));

  fireEvent.click(screen.getByRole("button", { name: "Quit Colimail" }));
  await waitFor(() =>
    expect(calls.some(({ command }) => command === "action_request_quit")).toBe(true),
  );
});

test.each([
  ["Windows NT 10.0; Win64; x64", { ctrlKey: true }],
  ["Macintosh; Intel Mac OS X 10_15_7", { metaKey: true }],
])("the sound of new messages can be chosen and is played once: %s", async (system, modifier) => {
  const agent = vi.spyOn(navigator, "userAgent", "get");
  agent.mockReturnValue(`Mozilla/5.0 (${system})`);
  const calls = serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ...modifier });
  const sounds = screen.getByRole<HTMLFieldSetElement>("radiogroup", { name: "Sound" });
  const sound = (name: string) =>
    within(sounds).getByRole<HTMLInputElement>("radio", { name });
  await waitFor(() => expect(sound("Wings").checked).toBe(true));
  const of = (name: string) =>
    calls.filter(({ command }) => command === name).map(({ args }) => args);
  // It is only played when somebody chooses it.
  expect(of("action_play_sound")).toEqual([]);

  fireEvent.click(sound("Hummingbird"));
  await waitFor(() => expect(sound("Hummingbird").checked).toBe(true));
  await waitFor(() => expect(of("action_play_sound")).toEqual([{ sound: "bird" }]));
  expect(of("action_change_preferences")).toEqual([
    { preferences: { ...PREFERENCES, notifySound: "bird" } },
  ]);

  const notify = screen.getByRole("switch", { name: "New mail notifications" });
  expect(sounds.disabled).toBe(false);
  fireEvent.click(notify);
  await waitFor(() => expect(sounds.disabled).toBe(true));
  expect(sound("Hummingbird").checked).toBe(true);
});

test("on Linux, the sound of new messages is that of the desktop", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (X11; Linux x86_64)");
  serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  openSettings();
  await screen.findByRole("switch", { name: "New mail notifications" });
  expect(screen.queryByRole("radiogroup", { name: "Sound" })).toBeNull();
});

test("a click on a notification chooses its message", async () => {
  const mailbox: Mailbox = {
    accounts: [account("up_to_date"), account("up_to_date", null, 2)],
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(20, "INBOX", { accountId: 2, role: "inbox" }),
      folder(21, "Work", { accountId: 2 }),
    ],
    messages: { 10: [message(1, "One")], 20: [message(2, "Two"), message(3, "Three")] },
    // The window was opened by the click.
    target: { accountId: 2, messageId: 3 },
  };
  serve(mailbox);
  render(<App client={client()} />);
  const selected = () =>
    screen
      .queryAllByRole("option", { selected: true })
      .map((option) => option.textContent)
      .join();
  await waitFor(() => expect(selected()).toContain("Three"));

  // It is already open the next time.
  const click = async (target: MailTarget) => {
    mailbox.target = target;
    await act(() => emit(OPEN_EVENT));
  };
  await click({ accountId: 2, messageId: 2 });
  await waitFor(() => expect(selected()).toContain("Two"));
  await click({ accountId: 1, messageId: 1 });
  await waitFor(() => expect(selected()).toContain("One"));
  // Several, or one that is gone, only open the list.
  await click({ accountId: null, messageId: null });
  await waitFor(() => expect(screen.getAllByRole("option", { selected: false }).length).toBe(3));
  await click({ accountId: 2, messageId: 99 });
  await waitFor(() => expect(screen.queryByText("One")).toBeNull());
  expect(selected()).toBe("");
});

test("J and K move through the messages, and arrows do the same in the list", async () => {
  serve({ messages: { 10: [message(1, "One"), message(2, "Two"), message(3, "Three")] } });
  render(<App client={client()} />);
  await messageOptions();

  const selected = () =>
    within(screen.getByRole("listbox"))
      .getAllByRole("option")
      .filter((option) => option.getAttribute("aria-selected") === "true")
      .map((option) => option.textContent);
  fireEvent.keyDown(window, { key: "j" });
  expect(selected()).toEqual([expect.stringContaining("One")]);
  fireEvent.keyDown(window, { key: "j" });
  fireEvent.keyDown(window, { key: "j" });
  fireEvent.keyDown(window, { key: "j" });
  expect(selected()).toEqual([expect.stringContaining("Three")]);
  fireEvent.keyDown(window, { key: "k" });
  expect(selected()).toEqual([expect.stringContaining("Two")]);

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowUp" });
  expect(selected()).toEqual([expect.stringContaining("One")]);
  expect(await screen.findByText("Text of 1")).toBeTruthy();
});

test("letters typed into a field are not shortcuts", async () => {
  serve({ messages: { 10: [message(1, "One")] } });
  render(<App client={client()} />);
  await messageOptions();
  const field = document.createElement("input");
  document.body.append(field);
  fireEvent.keyDown(field, { key: "j" });
  expect((await messageOptions())[0]?.getAttribute("aria-selected")).toBe("false");
  field.remove();
});

test("a message is started from the account that is open, with a button or keys", async () => {
  const calls = serve();
  render(<App client={client()} />);
  const started = () => calls.filter(({ command }) => command === "action_compose");
  // The inbox of the only account opens by itself.
  await waitFor(() => expect(calls.some(({ command }) => command === "query_messages")).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: "New message" }));
  fireEvent.keyDown(document.body, { key: "c" });
  fireEvent.keyDown(document.body, { key: "n", ctrlKey: true });
  // Copying is not a shortcut of ours.
  fireEvent.keyDown(document.body, { key: "c", ctrlKey: true });
  expect(started().map(({ args }) => args)).toEqual(Array(3).fill({ accountId: 1 }));
});

test("without an account there is nothing to write with", async () => {
  const calls = serve({ accounts: [] });
  render(<App client={client()} />);
  await screen.findByRole("heading", { name: "Welcome to Colimail" });
  expect(screen.queryByRole("button", { name: "New message" })).toBeNull();
  fireEvent.keyDown(document.body, { key: "c" });
  expect(calls.some(({ command }) => command === "action_compose")).toBe(false);
});

test("a setting changed in another window applies here too", async () => {
  serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "New message" });
  localStorage.setItem("colimail.settings", JSON.stringify({ language: "zh" }));
  act(() => {
    window.dispatchEvent(new StorageEvent("storage", { key: "colimail.settings" }));
  });
  expect(await screen.findByRole("button", { name: "写信" })).toBeTruthy();
});

test("? lists the shortcuts, and F9 checks the open account for mail", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /^Inbox(?! actions)/ });

  fireEvent.keyDown(window, { key: "?" });
  const dialog = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
  expect(within(dialog).getByText("Next message")).toBeTruthy();
  expect(within(dialog).getByText("Version 1.2.3")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));

  fireEvent.keyDown(window, { key: "F9" });
  expect(calls).toContainEqual({ command: "action_sync_now", args: { accountId: 1 } });
});

test("F6 moves the focus from pane to pane", async () => {
  serve({ messages: { 10: [message(1, "One")] } });
  render(<App client={client()} />);
  await messageOptions();
  const inbox = screen.getByRole("button", { name: /^Inbox(?! actions)/ });
  inbox.focus();

  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement?.textContent).toBe("No message selected");
  fireEvent.keyDown(window, { key: "F6" });
  expect(document.activeElement).toBe(inbox);
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement?.textContent).toBe("No message selected");
});

test("the pane widths can be changed from the keyboard and are remembered", async () => {
  serve();
  render(<App client={client()} />);
  const handle = await screen.findByRole("separator", { name: "Resize folder pane" });
  expect(handle.getAttribute("aria-valuenow")).toBe("224");
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(handle.getAttribute("aria-valuenow")).toBe("240");
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").sidebarWidth).toBe(240);
});

test("the settings show which accounts have a signature, and lead to it", async () => {
  const signatures = [{ accountId: 1, html: "<p>Ann</p><p>Colimail</p>", inNew: true, inAnswers: true }];
  const calls = serve({ ...twoAccounts, signatures });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Account and settings" });
  openSettings();
  const settings = await screen.findByRole("dialog", { name: "Settings" });
  expect(await within(settings).findByText("Ann Colimail")).toBeTruthy();
  expect(within(settings).getByText("No signature")).toBeTruthy();
  fireEvent.click(within(settings).getByRole("button", { name: /^Add signature for / }));
  const dialog = await screen.findByRole("dialog", { name: "Signature" });
  const text = await within(dialog).findByRole("textbox", { name: "Text of the signature" });
  // It has the buttons for formatting, but not those for pictures and signatures.
  expect(within(dialog).getByRole("button", { name: "Bold" })).toBeTruthy();
  expect(within(dialog).queryByRole("button", { name: "Insert images" })).toBeNull();
  expect(within(dialog).queryByRole("button", { name: /signature…?$/ })).toBeNull();
  const saves = () =>
    calls.filter(({ command }) => command === "action_set_signature").map(({ args }) => args);
  fireEvent.click(within(dialog).getByLabelText("Use in replies and forwards"));
  const wanted = { accountId: 2, html: "", inNew: true, inAnswers: false };
  await waitFor(() => expect(saves()).toEqual([{ signature: wanted }]));
  const { editor } = text as HTMLElement & { editor: Editor };
  act(() => void editor.commands.setContent("<p>Bea</p>", { emitUpdate: true }));
  // What was typed just before is saved as well, and the list shows it.
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));
  expect(saves().at(-1)).toEqual({ signature: { ...wanted, html: "<p>Bea</p>" } });
  expect(await within(settings).findByText("Bea")).toBeTruthy();
  expect(within(settings).queryByText("No signature")).toBeNull();
});

test("a window for writing can open the signature of its account", async () => {
  const signatures = [{ accountId: 2, html: "<p>Bea</p>", inNew: true, inAnswers: true }];
  // The window was opened for this.
  const mailbox: Mailbox = { ...twoAccounts, signatures, signatureRequest: 2 };
  serve(mailbox);
  render(<App client={client()} />);
  const text = async () =>
    (await screen.findByRole("textbox", { name: "Text of the signature" })).textContent;
  expect(await text()).toBe("Bea");
  fireEvent.click(
    within(screen.getByRole("dialog", { name: "Signature" })).getByRole("button", { name: "Close" }),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  mailbox.signatureRequest = 1;
  await act(() => emit(SIGNATURE_EVENT));
  expect(await text()).toBe("");
});

test("a link to an address starts a message without a question", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /^Inbox(?! actions)/ });
  const address = "mailto:a@x.example?subject=A";
  await act(() => emit("link", { address, target: "a@x.example", isMail: true }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(calls.filter(({ command }) => /link$/.test(command))).toEqual([
    { command: "action_compose_link", args: { address, accountId: null } },
  ]);
});

test("without accounts, one can be added", async () => {
  serve({ accounts: [] });
  render(<App client={client()} />);
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Add account" }));
  const dialog = await screen.findByRole("dialog", { name: "Add account" });
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("an account that needs a new login offers it, and its dialog opens", async () => {
  serve({ accounts: [account("login_required"), account("up_to_date", null, 2)] });
  render(<App client={client()} />);
  const buttons = await screen.findAllByRole("button", { name: "Sign in again" });
  expect(buttons).toHaveLength(1);
  fireEvent.click(buttons[0] as HTMLElement);
  const dialog = await screen.findByRole("dialog", { name: "Account settings" });
  expect(within(dialog).getByText("a@example.com")).toBeTruthy();
});

describe.each([1200, 820])("without accounts, %i wide", (width) => {
  const { innerWidth: before } = window;
  beforeEach(() => {
    window.innerWidth = width;
  });
  afterEach(() => {
    window.innerWidth = before;
  });
  const addButton = () => screen.getByRole("button", { name: "Add account" });
  const changed: Event = { kind: "changed", accounts: [1], folders: [10], messages: null };

  test("there is only a card and the way to the settings", async () => {
    serve({ accounts: [] });
    render(<App client={client()} />);
    await screen.findByRole("heading", { name: "Welcome to Colimail" });
    expect(document.activeElement).toBe(addButton());
    expect(screen.queryByRole("searchbox")).toBeNull();
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(screen.queryByRole("navigation")).toBeNull();
    expect(screen.queryByRole("separator")).toBeNull();
    // These keys are for messages.
    for (const key of ["j", "e", "o", "r", "Delete"]) {
      fireEvent.keyDown(document.body, { key });
    }
    fireEvent.keyDown(document.body, { key: "f", ctrlKey: true });
    fireEvent.keyDown(document.body, { key: "F6" });
    expect(screen.getByLabelText("Settings", { selector: "aside" }).contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(document.body, { key: "F6" });
    expect(document.activeElement).toBe(addButton());
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.keyDown(document.body, { key: ",", ctrlKey: true });
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    fireEvent.click(await within(settings).findByRole("button", { name: "Add account" }));
    expect(await screen.findByRole("dialog", { name: "Add account" })).toBeTruthy();
  });

  test("the first account brings the mail, and the focus stays in the window", async () => {
    const mailbox: Mailbox = { ...twoAccounts, accounts: [] };
    serve(mailbox);
    render(<App client={client()} />);
    await screen.findByRole("heading", { name: "Welcome to Colimail" });
    fireEvent.click(addButton());
    const dialog = await screen.findByRole("dialog", { name: "Add account" });
    mailbox.accounts = [account("up_to_date")];
    await act(() => emit(MAIL_EVENT, changed));
    expect(await screen.findByRole("searchbox")).toBeTruthy();
    expect(screen.queryByRole("heading", { name: "Welcome to Colimail" })).toBeNull();
    // The dialog is still the same one.
    expect(dialog.isConnected).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement?.closest("[data-folder-pane]")).toBeTruthy();
  });

  test("when the last account goes, the card has the focus as soon as nothing covers it", async () => {
    const mailbox: Mailbox = { ...twoAccounts, accounts: [account("up_to_date")] };
    serve(mailbox);
    render(<App client={client()} />);
    const search = await screen.findByRole("searchbox");
    // From something that has nothing to do with the folders.
    search.focus();
    fireEvent.change(search, { target: { value: "trip" } });
    fireEvent.keyDown(search, { key: ",", ctrlKey: true });
    const settings = await screen.findByRole("dialog", { name: "Settings" });
    mailbox.accounts = [];
    await act(() => emit(MAIL_EVENT, changed));
    await waitFor(() => expect(document.querySelector("[data-welcome]")).toBeTruthy());
    expect(settings.isConnected).toBe(true);
    expect(settings.contains(document.activeElement)).toBe(true);
    fireEvent.click(within(settings).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(addButton());

    // What was searched for has nothing to do with the next account.
    mailbox.accounts = [account("syncing", null, 2)];
    // Its folders are not known yet, so nothing opens.
    mailbox.folders = [];
    await act(() => emit(MAIL_EVENT, changed));
    expect((await screen.findByRole<HTMLInputElement>("searchbox")).value).toBe("");
  });
});

test("accounts that cannot be read are no reason to welcome anybody", async () => {
  serve({
    get accounts(): AccountView[] {
      throw { code: "store_failed" };
    },
  });
  render(<App client={client()} />);
  expect(await screen.findByText("Failed to read accounts")).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Welcome to Colimail" })).toBeNull();
  // The settings have the logs.
  expect(screen.getByRole("button", { name: "Account and settings" })).toBeTruthy();
});

test("a refused Outlook account shows where to turn on IMAP until it works again", async () => {
  const outlook = (state: AccountView["status"]["state"], code: string | null): AccountView => ({
    ...account(state, code),
    provider: "outlook",
  });
  const mailbox = { accounts: [outlook("login_required", "login_refused")] };
  serve(mailbox);
  render(<App client={client()} />);
  expect(await screen.findByText("Turn on IMAP in Outlook on the web")).toBeTruthy();
  act(() => updateSettings({ language: "zh" }));
  expect(screen.getByText("需在 Outlook 网页版开启 IMAP")).toBeTruthy();

  const changed: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  // The saved login has expired, which only takes a new one.
  mailbox.accounts = [outlook("login_required", null)];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(screen.queryByText(/开启 IMAP/)).toBeNull());
  expect(screen.getByRole("button", { name: "重新登录" })).toBeTruthy();

  mailbox.accounts = [outlook("login_required", "login_refused")];
  await act(() => emit(MAIL_EVENT, changed));
  expect(await screen.findByText(/开启 IMAP/)).toBeTruthy();
  mailbox.accounts = [outlook("syncing", null)];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(screen.queryByText(/开启 IMAP/)).toBeNull());
});

test("nothing of an account stays open after it was removed", async () => {
  const [first, second] = [account("up_to_date"), account("up_to_date", null, 2)];
  const mailbox = { ...twoAccounts, accounts: [first, second] };
  serve(mailbox);
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: /^Work(?! actions)/ }));
  fireEvent.click(await screen.findByText("Five"));
  await screen.findByText("Text of 5");
  fireEvent.click(heading("b@example.com"));
  fireEvent.click(heading("a@example.com"));
  expect(storedFolds()).toEqual([2, 1]);
  await chooseAction("b@example.com", "b@example.com settings");
  await screen.findByRole("dialog", { name: "Account settings" });

  mailbox.accounts = [first];
  const event: Event = { kind: "changed", accounts: [2], folders: [20, 21], messages: null };
  await act(() => emit(MAIL_EVENT, event));
  // The only inbox that is left opens.
  expect(await screen.findByText("Three")).toBeTruthy();
  expect(heading("a@example.com").getAttribute("aria-current")).toBe("true");
  expect(
    screen.getByRole("button", { name: /^Inbox(?! actions)/, hidden: true }).getAttribute("aria-current"),
  ).toBe("page");
  expect(screen.queryByText("Text of 5")).toBeNull();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(screen.queryByRole("button", { name: /All inboxes/ })).toBeNull();
  // Another account may get its ID one day.
  expect(storedFolds()).toEqual([1]);
  fireEvent.click(heading("a@example.com"));

  mailbox.accounts = [];
  await act(() => emit(MAIL_EVENT, { ...event, accounts: [1] }));
  expect(await screen.findByRole("heading", { name: "Welcome to Colimail" })).toBeTruthy();
  expect(screen.queryByText("Three")).toBeNull();
});

test("what could not be done is not said anymore when the last account is gone", async () => {
  const mailbox: Mailbox = {
    accounts: [account("up_to_date")],
    messages: { 10: [message(1, "One")] },
    archive: () => {
      throw { code: "no_archive" };
    },
  };
  serve(mailbox);
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  fireEvent.keyDown(window, { key: "e" });
  expect(await screen.findByText(/^Action failed: /)).toBeTruthy();
  mailbox.accounts = [];
  const event: Event = { kind: "changed", accounts: [1], folders: [10], messages: null };
  await act(() => emit(MAIL_EVENT, event));
  await screen.findByRole("heading", { name: "Welcome to Colimail" });
  await waitFor(() => expect(screen.queryByText(/^Action failed: /)).toBeNull());
});

test("accounts can be added, changed and removed in the settings, which stay open", async () => {
  const mailbox: Mailbox = {
    accounts: [account("up_to_date"), account("login_required", "login_refused", 2)],
    messages: { 10: [], 20: [] },
  };
  serve(mailbox);
  const queries = client();
  render(<App client={queries} />);
  await screen.findByText("No messages");
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const settings = screen.getByRole("dialog", { name: "Settings" });
  const accounts = within(within(settings).getByRole("region", { name: "Accounts" }));
  expect(accounts.getByText("b@example.com")).toBeTruthy();
  expect(accounts.getByText("Sign-in required · Authentication failed")).toBeTruthy();
  const top = () => screen.getAllByRole("dialog").filter((dialog) => dialog !== settings);
  const escape = () => fireEvent(top()[0] as Element, new Event("cancel", { cancelable: true }));

  fireEvent.click(accounts.getByRole("button", { name: "Add account" }));
  expect(top().map((dialog) => dialog.getAttribute("aria-labelledby"))).toHaveLength(1);
  expect(screen.getByLabelText("Email address")).toBeTruthy();
  escape();
  expect(top()).toEqual([]);
  expect(settings.isConnected).toBe(true);

  const change = accounts.getByRole("button", { name: "Change b@example.com" });
  fireEvent.click(change);
  const inner = await screen.findByRole("dialog", { name: "Account settings" });
  expect(within(inner).getByText("b@example.com")).toBeTruthy();
  // Windows takes the last one for what is on top.
  expect(settings.compareDocumentPosition(inner)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  escape();
  expect(top()).toEqual([]);

  // Its button is gone together with the account, so the focus needs another place.
  mailbox.accounts = [account("up_to_date")];
  (document.activeElement as HTMLElement).blur();
  await act(() => queries.invalidateQueries({ queryKey: ["accounts"] }));
  await waitFor(() => expect(change.isConnected).toBe(false));
  await waitFor(() =>
    expect(document.activeElement).toBe(accounts.getByRole("button", { name: "Add account" })),
  );
  expect(settings.isConnected).toBe(true);
});

test("the bottom of the folder pane leads to the settings and the shortcuts", async () => {
  serve({ messages: { 10: [] } });
  render(<App client={client()} />);
  const corner = await screen.findByRole("button", { name: "Account and settings" });
  fireEvent.click(corner);
  fireEvent.click(screen.getByRole("button", { name: "Keyboard shortcuts" }));
  const help = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
  fireEvent.click(within(help).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(document.activeElement).toBe(corner);
});

test("says what a server did not accept until that is dismissed or tried again", async () => {
  let failures: FailureView[] = [];
  const calls = serve({ messages: { 10: [] }, failures: () => failures });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  expect(screen.queryByRole("alert")).toBeNull();

  const failure = { accountId: 1, messages: 1200, code: "server_error" };
  failures = [
    { id: 5, change: { kind: "mark", mark: "seen", value: true }, ...failure },
    { id: 6, change: { kind: "delete" }, ...failure },
  ];
  const event: Event = { kind: "changed", accounts: [1], folders: [], messages: [] };
  await act(() => emit(MAIL_EVENT, event));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toContain(
    "a@example.com: failed to mark messages as read (1,200): Server error",
  );
  expect(alert.textContent).toContain("failed to delete messages (1,200)");
  fireEvent.click(within(alert).getAllByRole("button", { name: "Retry" })[0] as Element);
  fireEvent.click(within(alert).getAllByRole("button", { name: "Dismiss" })[1] as Element);
  expect(calls).toContainEqual({ command: "action_retry_failure", args: { id: 5 } });
  expect(calls).toContainEqual({ command: "action_dismiss_failure", args: { id: 6 } });

  failures = [];
  await act(() => emit(MAIL_EVENT, event));
  await waitFor(() => expect(screen.queryByRole("alert")).toBeNull());
});

const unsent = (id: number, change: Partial<OutboxEntry> = {}): OutboxEntry => ({
  id,
  accountId: 1,
  subject: `Unsent ${id}`,
  recipients: ["b@example.com"],
  state: "failed",
  code: "server_error",
  serverText: null,
  rejected: [],
  mayHaveArrived: false,
  nextAttemptAt: null,
  sendAt: null,
  savesItself: true,
  wasSearched: false,
  ...change,
});
const refused = (id: number): FailureView => ({
  id,
  accountId: 1,
  change: { kind: "delete" },
  messages: 3,
  code: "server_error",
});

test("notices come and go below the list and the message, which stay as they are", async () => {
  let outbox: OutboxEntry[] = [];
  let failures: FailureView[] = [];
  let strays: StrayDraft[] = [];
  let update: UpdateState = { kind: "unknown" };
  serve({
    messages: { 10: [message(1, "One"), message(2, "Two")] },
    opened: () => formatted,
    outbox: () => outbox,
    failures: () => failures,
    strays: () => strays,
    update: () => update,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  const frame = await waitFor(() => {
    const found = document.querySelector("iframe");
    expect(found).toBeTruthy();
    return found as HTMLIFrameElement;
  });
  const list = screen.getByRole("listbox");
  expect(noticeArea().textContent).toBe("");
  // A frame that leaves the document, even for a moment, loads its message again.
  const moved: Node[] = [];
  const observer = new MutationObserver((changes) =>
    moved.push(...changes.flatMap(({ removedNodes }) => [...removedNodes])),
  );
  observer.observe(document.body, { childList: true, subtree: true });
  const stays = () => {
    moved.push(...observer.takeRecords().flatMap(({ removedNodes }) => [...removedNodes]));
    expect(moved.filter((node) => node.contains(frame) || node.contains(list))).toEqual([]);
    expect(document.querySelector("iframe")).toBe(frame);
    expect(screen.getByRole("listbox")).toBe(list);
    expect(screen.getByRole("option", { selected: true }).textContent).toContain("Two");
  };

  update = { kind: "available", version: "2.1.0" };
  await act(() => emit(UPDATE_EVENT));
  await screen.findByText("Version 2.1.0 available");
  stays();
  outbox = [unsent(1)];
  failures = [refused(5)];
  strays = [{ messageId: 7, accountId: 1, subject: "Stray" }];
  await act(() => emit(MAIL_EVENT, changed));
  await screen.findByText("Unsent 1");
  await screen.findByText("Stray");
  stays();
  // The list comes first, then the message, then what needs the user the most.
  const area = noticeArea();
  expect(list.compareDocumentPosition(area)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  expect(frame.compareDocumentPosition(area)).toBe(Node.DOCUMENT_POSITION_FOLLOWING);
  const text = area.textContent ?? "";
  const places = ["Unsent 1", "failed to delete", "Stray", "2.1.0"].map((part) =>
    text.indexOf(part),
  );
  expect(places).not.toContain(-1);
  expect(places).toEqual([...places].sort((a, b) => a - b));

  outbox = [];
  failures = [];
  strays = [];
  await act(() => emit(MAIL_EVENT, changed));
  fireEvent.click(within(area).getByRole("button", { name: "Later" }));
  await waitFor(() => expect(area.textContent).toBe(""));
  stays();
  observer.disconnect();
});

test("each alert is added once and whole, whatever comes before or after it", async () => {
  let outbox: OutboxEntry[] = [];
  const failures = [refused(5)];
  serve({
    messages: { 10: [message(1, "One")] },
    outbox: () => outbox,
    failures: () => failures,
  });
  render(<App client={client()} />);
  await screen.findByText("One");
  // What a screen reader announces: added elements with their text at that moment.
  const said: string[] = [];
  const observer = new MutationObserver((changes) => {
    for (const { addedNodes, type } of changes) {
      expect(type).toBe("childList");
      for (const node of addedNodes) {
        if (node instanceof HTMLElement) {
          const alerts = node.matches("[role=alert]") ? [node] : node.querySelectorAll("[role=alert]");
          said.push(...[...alerts].map((alert) => alert.textContent ?? ""));
        }
      }
    }
  });
  const list = await screen.findByRole("alert", { name: "Failed changes" });
  observer.observe(noticeArea(), {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["role", "aria-hidden", "inert", "hidden"],
  });
  outbox = [unsent(1)];
  await act(() => emit(MAIL_EVENT, changed));
  await screen.findByText("Unsent 1");
  await waitFor(() => expect(said).toHaveLength(1));
  expect(said[0]).toContain("Server error");
  expect(screen.getByRole("alert", { name: "Failed changes" })).toBe(list);

  // The same thing that fails once more is said once more.
  mockIPC((command) => {
    if (command.startsWith("action_")) {
      throw { code: "no_archive" };
    }
    return command === "query_outbox" ? outbox : command === "query_failures" ? failures : null;
  }, events);
  fireEvent.click(screen.getByText("One"));
  for (const count of [2, 3]) {
    fireEvent.keyDown(window, { key: "e" });
    await waitFor(() => expect(said).toHaveLength(count));
    expect(said.at(-1)).toBe("Action failed: No archive folder");
  }
  observer.disconnect();
});

test("the focus stays among the notices while there are any, then goes to the list", async () => {
  let outbox = [unsent(1, { state: "unknown", code: "interrupted" })];
  let failures = [refused(5)];
  const calls = serve({
    messages: { 10: [message(1, "One")] },
    outbox: () => outbox,
    failures: () => failures,
  });
  render(<App client={client()} />);
  const again = await screen.findByRole("button", { name: "Resend…" });
  again.focus();
  fireEvent.click(again);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" }));
  fireEvent.click(document.activeElement as Element);
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Resend…" }));

  outbox = [];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(document.activeElement).toBe(noticeArea()));
  const dismiss = screen.getByRole("button", { name: "Dismiss" });
  dismiss.focus();
  failures = [];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("listbox")));
  // That is not a reason to open a message.
  expect(screen.queryByRole("option", { selected: true })).toBeNull();
  expect(calls.some(({ command }) => command === "query_message")).toBe(false);

  // Whoever is somewhere else stays there.
  failures = [refused(6)];
  await act(() => emit(MAIL_EVENT, changed));
  await screen.findByRole("button", { name: "Dismiss" });
  screen.getByRole("searchbox").focus();
  failures = [];
  await act(() => emit(MAIL_EVENT, changed));
  await waitFor(() => expect(noticeArea().textContent).toBe(""));
  expect(document.activeElement).toBe(screen.getByRole("searchbox"));
});

// Text for screen readers is positioned. Unless the pane is as well, it makes the page taller than
// the window.
test("hidden text stays inside of the panes that scroll", async () => {
  const all = [message(1, "Newest", { seen: false }), message(2, "Older", { seen: false })];
  serve({
    folders: [folder(10, "INBOX", { role: "inbox", unread: 2 })],
    messages: { 10: [all[0] as MessageRow] },
    conversation: () => all,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Newest"));
  await screen.findByRole("list", { name: "Conversation" });
  const hidden = [...document.querySelectorAll(".sr-only")];
  // The strips of the conversation only scroll if there are many.
  const panes = new Set(hidden.map((text) => text.closest(".overflow-y-auto, ol")));
  // Folders, list, conversation and message.
  expect(panes.size).toBe(4);
  for (const pane of panes) {
    expect(pane?.className).toMatch(/(^| )(relative|absolute)( |$)/);
  }
});

/** Chooses an action in the menu of a folder or an account. */
async function chooseAction(folderName: string, action: string) {
  fireEvent.click(await screen.findByRole("button", { name: `${folderName} actions` }));
  fireEvent.click(screen.getByRole("menuitem", { name: action }));
}

test("folders are created at the top and inside of others", async () => {
  let isTaken = true;
  const calls = serve({
    folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
    changeFolder: () => {
      if (isTaken) {
        throw { code: "folder_exists" };
      }
      return 12;
    },
  });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Work" });
  await chooseAction("a@example.com", "New folder for a@example.com");
  const dialog = await screen.findByRole("dialog", { name: "New folder" });
  const create = within(dialog).getByRole("button", { name: "Create" });
  expect(create).toHaveProperty("disabled", true);
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "Work" } });
  fireEvent.click(create);
  expect((await within(dialog).findByRole("alert")).textContent).toContain("Folder already exists");

  isTaken = false;
  fireEvent.change(within(dialog).getByRole("textbox"), { target: { value: "New" } });
  fireEvent.click(create);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

  await chooseAction("Work", "New folder inside…");
  const inner = await screen.findByRole("dialog", { name: "New folder in “Work”" });
  fireEvent.change(within(inner).getByRole("textbox"), { target: { value: "Inner" } });
  fireEvent.click(within(inner).getByRole("button", { name: "Create" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  const created = calls.filter(({ command }) => command === "action_create_folder");
  expect(created.map(({ args }) => args)).toEqual([
    { accountId: 1, parentId: null, name: "Work" },
    { accountId: 1, parentId: null, name: "New" },
    { accountId: 1, parentId: 11, name: "Inner" },
  ]);
});

test("a folder is renamed, and only those that can be changed offer it", async () => {
  const calls = serve({
    folders: [
      folder(10, "INBOX", { role: "inbox" }),
      folder(11, "Work/A"),
      folder(12, "Trash", { role: "trash" }),
    ],
  });
  render(<App client={client()} />);
  await chooseAction("A", "Rename…");
  const input = await screen.findByRole("textbox", { name: "Name" });
  expect(input).toHaveProperty("value", "A");
  fireEvent.change(input, { target: { value: "B" } });
  fireEvent.submit(input);
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "action_rename_folder",
      args: { folderId: 11, name: "B" },
    }),
  );
  const itemsOf = (name: string) => {
    fireEvent.contextMenu(screen.getByRole("button", { name }));
    return screen.getAllByRole("menuitem").map((item) => item.textContent);
  };
  expect(itemsOf("Trash")).not.toContain("Rename…");
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(itemsOf("Inbox")).toEqual(["Mark all as read…", "New folder inside…"]);
  // The arrow keys and Escape belong to the menu.
  fireEvent.keyDown(screen.getByRole("menuitem", { name: "New folder inside…" }), { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
});

test("deleting a folder says what happens to its messages, and leaves it", async () => {
  const folders = [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")];
  let messages = "trash";
  const calls = serve({
    folders,
    messages: { 10: [message(1, "In inbox")], 11: [message(2, "In work")] },
    changeFolder: (command) => {
      if (command === "query_folder_deletion") {
        return { subfolders: 2, messages };
      }
      folders.pop();
      return null;
    },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Work" }));
  await screen.findByText("In work");
  await chooseAction("Work", "Delete…");
  expect(await screen.findByText("Messages move to Trash")).toBeTruthy();
  expect(screen.getByText("Subfolders also deleted: 2")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(calls.some(({ command }) => command === "action_delete_folder")).toBe(false);

  messages = "gone";
  await chooseAction("Work", "Delete…");
  fireEvent.click(await screen.findByRole("button", { name: "Delete forever" }));
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "action_delete_folder",
      args: { folderId: 11, forGood: true },
    }),
  );
  const event: Event = { kind: "changed", accounts: [], folders: [11], messages: [] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("In inbox")).toBeTruthy();
});

test("says which folder the server did not accept", async () => {
  const failure = (id: number, change: FailureView["change"]): FailureView => ({
    id,
    accountId: 1,
    change,
    messages: 0,
    code: "server_error",
  });
  serve({
    failures: () => [
      failure(1, { kind: "create_folder", name: "A" }),
      failure(2, { kind: "rename_folder", name: "A", new_name: "B" }),
      failure(3, { kind: "delete_folder", name: "A" }),
      failure(4, { kind: "move_folder", name: "A" }),
    ],
  });
  render(<App client={client()} />);
  const list = await screen.findByRole("alert", { name: "Failed changes" });
  const texts = within(list).getAllByRole("listitem").map((item) => item.textContent);
  expect(texts[0]).toContain("a@example.com: failed to create folder “A”: ");
  expect(texts[1]).toContain("failed to rename “A” to “B”: ");
  expect(texts[2]).toContain("failed to delete folder “A”: ");
  expect(texts[3]).toContain("failed to move folder “A”: ");
});

/** Changes the size of the window, as the user does it. */
function widen(width: number) {
  window.innerWidth = width;
  act(() => void window.dispatchEvent(new Event("resize")));
}
/** The narrow windows of these tests must not stay for the others. */
const { innerWidth: usualWidth } = window;
afterEach(() => {
  window.innerWidth = usualWidth;
});
const drawer = () => screen.queryByRole("dialog", { name: "Accounts and folders" });
const foldersButton = () => screen.getByRole("button", { name: /^Accounts and folders/ });
const openDrawer = () => {
  fireEvent.click(foldersButton());
  return drawer() as HTMLElement;
};

test("a window that starts narrow opens the inbox, and its icons say what the pane says", async () => {
  widen(820);
  const calls = serve({
    ...twoAccounts,
    accounts: [account("up_to_date"), account("login_required", "login_refused", 2)],
  });
  render(<App client={client()} />);
  expect(await messageOptions()).toHaveLength(4);
  expect(drawer()).toBeNull();
  expect(screen.queryByRole("separator", { name: "Resize folder pane" })).toBeNull();
  const inboxes = await screen.findByRole("button", { name: "All inboxes, 5 unread" });
  expect(inboxes.getAttribute("aria-current")).toBe("page");
  // Which account it is and why, for the eye and for screen readers.
  for (const text of [foldersButton().getAttribute("aria-label"), foldersButton().title]) {
    expect(text).toMatch(/b@example\.com: Sign-in required · Authentication failed/);
    expect(text).not.toContain("a@example.com");
  }
  fireEvent.click(screen.getByRole("button", { name: "New message" }));
  expect(calls.some(({ command }) => command === "action_compose")).toBe(true);
  openSettings();
  expect(await screen.findByRole("dialog", { name: "Settings" })).toBeTruthy();
});

test("with one account the icon is its inbox, and without any there is one to add it", async () => {
  widen(820);
  const mailbox: Mailbox = {
    folders: [folder(10, "INBOX", { role: "inbox", unread: 2 }), folder(11, "Work")],
    messages: { 10: [message(1, "One")], 11: [message(2, "Two")] },
  };
  serve(mailbox);
  render(<App client={client()} />);
  await screen.findByText("One");
  const inbox = screen.getByRole("button", { name: "Inbox, 2 unread" });
  fireEvent.click(within(openDrawer()).getByRole("button", { name: "Work" }));
  await screen.findByText("Two");
  // What is open is behind the other icon, where F6 also goes.
  expect(inbox.getAttribute("aria-current")).toBeNull();
  expect(foldersButton().getAttribute("aria-current")).toBe("true");
  screen.getByRole("listbox").focus();
  fireEvent.keyDown(window, { key: "F6", shiftKey: true });
  expect(document.activeElement).toBe(foldersButton());
  fireEvent.click(inbox);
  await screen.findByText("One");

  mailbox.accounts = [];
  await act(() =>
    emit(MAIL_EVENT, { kind: "changed", accounts: [1], folders: [], messages: [] } satisfies Event),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Add account" }));
  expect(await screen.findByRole("dialog", { name: "Add account" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "New message" })).toBeNull();
});

test("another width keeps the folder, the message, its frame and the list as they are", async () => {
  widen(1200);
  serve({
    folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")],
    messages: { 10: [message(1000, "Inbox")], 11: many(100) },
    opened: () => formatted,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Work" }));
  fireEvent.click(await screen.findByText("Subject 3"));
  const frame = await screen.findByTitle("Message");
  scrollList(340);
  const list = screen.getByRole("listbox");
  const field = screen.getByRole("searchbox");
  for (const width of [999, 760, 1000, 820, 1720]) {
    widen(width);
    expect(screen.getByTitle("Message")).toBe(frame);
    expect(screen.getByRole("listbox")).toBe(list);
    expect(screen.getByRole("searchbox")).toBe(field);
    expect(list.scrollTop).toBe(340);
    expect(chosen()).toEqual(["Subject 3"]);
    const isNarrow = width < 1000;
    expect(screen.queryByRole("button", { name: "Work" }) === null).toBe(isNarrow);
    expect(
      (isNarrow ? foldersButton() : screen.getByRole("button", { name: "Work" })).getAttribute(
        "aria-current",
      ),
    ).toBe(isNarrow ? "true" : "page");
  }
  // Also with the drawer.
  widen(820);
  openDrawer();
  widen(1200);
  expect(screen.getByTitle("Message")).toBe(frame);
  expect(screen.getByRole("listbox")).toBe(list);
});

test("another width keeps the search", async () => {
  widen(1200);
  serve({ messages: { 10: [message(1, "One")] }, search: () => [message(5, "Five")] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const field = searchNow("fi");
  field.focus();
  await screen.findByText("Five");
  widen(820);
  expect(screen.getByRole("searchbox")).toBe(field);
  expect(document.activeElement).toBe(field);
  expect(field).toHaveProperty("value", "fi");
  expect(screen.getByText("Five")).toBeTruthy();
});

test("the drawer closes with a folder, Escape or a click next to it, and the focus returns", async () => {
  widen(820);
  serve(twoAccounts);
  render(<App client={client()} />);
  await messageOptions();
  const list = screen.getByRole("listbox");
  const isReachable = () => list.closest("[inert]") === null;

  openDrawer();
  expect(foldersButton().getAttribute("aria-expanded")).toBe("true");
  expect(document.activeElement?.textContent).toMatch(/^All inboxes/);
  expect(drawer()?.contains(document.activeElement)).toBe(true);
  expect(isReachable()).toBe(false);
  fireEvent.click(within(drawer() as HTMLElement).getByRole("button", { name: /^Work(?! actions)/ }));
  await screen.findByText("Five");
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(foldersButton());

  openDrawer();
  expect(document.activeElement?.textContent).toMatch(/^Work/);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(foldersButton());
  expect(isReachable()).toBe(true);

  openDrawer();
  const shade = document.querySelector("[data-shade]") as Element;
  fireEvent.pointerDown(shade);
  fireEvent.click(shade);
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(foldersButton());
});

test("a menu or a dialog over the drawer closes alone", async () => {
  widen(820);
  serve({ folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")] });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Inbox" });
  const inside = within(openDrawer());
  const actions = inside.getByRole("button", { name: "Work actions" });
  const openMenu = () => {
    actions.focus();
    fireEvent.click(actions);
    return screen.getByRole("menu");
  };
  openMenu();
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(drawer()).not.toBeNull();
  expect(document.activeElement).toBe(actions);

  openMenu();
  const shade = document.querySelector("[data-shade]") as Element;
  fireEvent.pointerDown(shade);
  // Otherwise the browser would take the focus away from where the menu has returned it.
  expect(fireEvent.mouseDown(shade)).toBe(false);
  fireEvent.click(shade);
  expect(screen.queryByRole("menu")).toBeNull();
  expect(document.activeElement).toBe(actions);
  expect(drawer()).not.toBeNull();

  openMenu();
  fireEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
  const dialog = await screen.findByRole<HTMLDialogElement>("dialog", { name: /^Rename/ });
  fireEvent.keyDown(within(dialog).getByRole("textbox"), { key: "Escape" });
  expect(drawer()).not.toBeNull();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^Rename/ })).toBeNull());
  expect(drawer()).not.toBeNull();
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(drawer()).toBeNull();
});

test("keys do nothing to the messages under the drawer, and some lead out of it", async () => {
  widen(820);
  const calls = serve({
    messages: { 10: [message(1, "One"), message(2, "Two")] },
    conversation: (id) => [message(id, "One"), message(3, "Older")],
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  await screen.findByRole("button", { name: "2 messages" });
  openDrawer();
  const before = calls.length;
  for (const key of ["j", "k", "n", "p", "o", "u", "s", "e", "m", "Delete", "r", "a", "f"]) {
    fireEvent.keyDown(document.activeElement as Element, { key });
  }
  expect(calls.length).toBe(before);
  expect(screen.getByRole("option", { selected: true }).textContent).toContain("One");
  expect(document.querySelector("main [aria-expanded=true]")).toBeNull();
  expect(drawer()).not.toBeNull();
  fireEvent.keyDown(document.activeElement as Element, { key: "c" });
  fireEvent.keyDown(document.activeElement as Element, { key: "F9" });
  expect(calls.slice(before).map(({ command }) => command)).toEqual([
    "action_compose",
    "action_sync_now",
  ]);
  expect(drawer()).not.toBeNull();

  const press = (key: string, more = {}) => {
    fireEvent.keyDown(document.activeElement as Element, { key, ...more });
    expect(drawer()).toBeNull();
  };
  press("f", { ctrlKey: true });
  expect(document.activeElement).toBe(screen.getByRole("searchbox"));
  openDrawer();
  press("F6");
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  openDrawer();
  press("F6", { shiftKey: true });
  expect(document.activeElement?.closest("main")).not.toBeNull();
});

test("the focus stays with the folders when the window gets wider or narrower", async () => {
  widen(820);
  serve({ folders: [folder(10, "INBOX", { role: "inbox" }), folder(11, "Work")] });
  render(<App client={client()} />);
  await screen.findByRole("button", { name: "Inbox" });
  openDrawer();
  widen(1200);
  expect(drawer()).toBeNull();
  const inbox = screen.getByRole("button", { name: "Inbox" });
  expect(document.activeElement).toBe(inbox);
  widen(820);
  // It does not slide in by itself.
  expect(drawer()).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("button", { name: "Inbox" }));

  // A dialog that was opened from the drawer cannot return the focus there.
  const inside = within(openDrawer());
  const actions = inside.getByRole("button", { name: "Work actions" });
  actions.focus();
  fireEvent.click(actions);
  fireEvent.click(screen.getByRole("menuitem", { name: "Rename…" }));
  const dialog = await screen.findByRole("dialog", { name: /^Rename/ });
  widen(1200);
  expect(screen.getByRole("dialog", { name: /^Rename/ })).toBe(dialog);
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() =>
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Inbox" })),
  );
});

test("a notification that is clicked shows its message, not the drawer", async () => {
  widen(820);
  const mailbox: Mailbox = { messages: { 10: [message(1, "One"), message(2, "Two")] } };
  serve(mailbox);
  render(<App client={client()} />);
  await messageOptions();
  openDrawer();
  mailbox.target = { accountId: 1, messageId: 2 };
  await act(() => emit(OPEN_EVENT));
  await waitFor(() => expect(drawer()).toBeNull());
  await waitFor(() =>
    expect(screen.getByRole("option", { selected: true }).textContent).toContain("Two"),
  );
});
