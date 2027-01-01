import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import {
  act,
  createEvent,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { expect, test, vi } from "vitest";

import { App } from "./App";
import type { Event } from "./bindings/Event";
import type { MessageRow } from "./bindings/MessageRow";
import type { Opened } from "./bindings/Opened";
import type { PrintRequest } from "./api";
import type { SaveView } from "./bindings/SaveView";
import { SAVING_EVENT } from "./components/unsaved-files";
import { READ_DELAY_MS } from "./panes/read-delay";
import { LOOK_MS } from "./panes/shown-time";
import { MAIL_EVENT } from "./queries";
import { SEARCH_DELAY_MS } from "./search";
import {
  alone,
  changed,
  chooseInCard,
  chosen,
  client,
  events,
  folder,
  formatted,
  mail,
  type Call,
  type Mailbox,
  many,
  markOf,
  marks,
  message,
  messageOptions,
  noticeArea,
  pass,
  PREFIX,
  removals,
  rowWith,
  scrollList,
  searchFor,
  searchNow,
  serve,
  stopClock,
  thread,
  twoAccounts,
  untilThen,
  whole,
} from "./test-app";

test("a large folder reads only the pages that are shown", async () => {
  // Taller than browsers allow at 76 pixels a row, so the list is scaled.
  const calls = serve({ messages: { 10: many(200_000) } });
  const queries = client();
  render(<App client={queries} />);
  const options = await messageOptions();
  // Only the visible rows and a few more exist.
  expect(options.length).toBeLessThan(30);
  expect(options[0]?.getAttribute("aria-setsize")).toBe("200000");
  const offsets = () =>
    calls
      .filter((call) => call.command === "query_messages")
      .map((call) => (call.args as { offset: number }).offset);
  expect(offsets()).toEqual([0]);

  // Dragging the scroll bar passes many places; only the last is read.
  for (const top of [1_000_000, 2_000_000, 3_000_000]) {
    scrollList(top);
  }
  // Half way down the scroll bar is half way down the rows, not rows times their height.
  scrollList(4_000_000);
  expect((await screen.findAllByText(/^Subject 100\d{3}$/)).length).toBeGreaterThan(5);
  expect(offsets().length).toBeLessThanOrEqual(3);
  expect(Math.max(...offsets())).toBeGreaterThan(99_000);
  // The first page is not watched here, and will be forgotten.
  const first = queries.getQueryCache().find({ queryKey: ["messages", 10, "conversations", 0] });
  expect(first?.getObserversCount()).toBe(0);
  expect(first?.gcTime).toBe(10_000);
});

test("Ctrl, Shift and Ctrl+A choose several messages", async () => {
  const calls = serve({ messages: { 10: many(500) } });
  render(<App client={client()} />);
  await messageOptions();

  fireEvent.click(screen.getByText("Subject 2"));
  fireEvent.click(screen.getByText("Subject 4"), { ctrlKey: true });
  expect(chosen()).toEqual(["Subject 2", "Subject 4"]);
  expect(await screen.findByText("2 conversations selected")).toBeTruthy();

  fireEvent.click(screen.getByText("Subject 6"), { shiftKey: true });
  await waitFor(() =>
    expect(chosen()).toEqual(["Subject 4", "Subject 5", "Subject 6"]),
  );

  fireEvent.click(screen.getByText("Subject 1"));
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown", shiftKey: true });
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "ArrowDown", shiftKey: true });
  await waitFor(() =>
    expect(chosen()).toEqual(["Subject 1", "Subject 2", "Subject 3"]),
  );

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "a", ctrlKey: true });
  expect(await screen.findByText("500 conversations selected")).toBeTruthy();
  expect(calls).toContainEqual({
    command: "query_message_ids",
    args: { mailbox: { kind: "folder", id: 10 }, conversations: true, offset: 0, limit: 500 },
  });

  fireEvent.keyDown(screen.getByRole("listbox"), { key: "Escape" });
  expect(await screen.findByText("Text of 3")).toBeTruthy();
});

test("End goes to the last message even when its page was not read", async () => {
  serve({ messages: { 10: many(5_000) } });
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "End" });
  expect(await screen.findByText("Text of 5000")).toBeTruthy();
  expect(chosen()).toEqual(["Subject 5000"]);
});

test("the choice stays on the same messages when new mail arrives above them", async () => {
  const inbox = many(300);
  serve({ messages: { 10: inbox } });
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.click(screen.getByText("Subject 3"));
  fireEvent.click(screen.getByText("Subject 5"), { ctrlKey: true });

  inbox.unshift(message(1001, "Newer"), message(1002, "Newest"));
  const event: Event = { kind: "changed", accounts: [], folders: [10], messages: [1001, 1002] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Newest")).toBeTruthy();
  expect(chosen()).toEqual(["Subject 3", "Subject 5"]);

  // The keyboard continues from the active message.
  fireEvent.keyDown(window, { key: "j" });
  await waitFor(() => expect(chosen()).toEqual(["Subject 6"]));
});

test("formatted messages are shown in a frame without permissions", async () => {
  serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));

  const frame = () => screen.getByTitle("Message");
  await screen.findByTitle("Message");
  // Anything more would let the sender use the application.
  expect(frame().getAttribute("sandbox")).toBe("allow-popups");
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1");

  fireEvent.click(screen.getByRole("button", { name: "Show once" }));
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1?remote");
  fireEvent.click(screen.getByRole("button", { name: "Hide images" }));
  expect(frame().getAttribute("src")).toBe("http://mail.localhost/message/1");

  chooseInCard("Show plain text");
  expect(screen.getByText("Plain words")).toBeTruthy();
  expect(screen.queryByTitle("Message")).toBeNull();
  chooseInCard("Show formatting");
  expect(frame()).toBeTruthy();
});

test("pictures are shown at once unless something is suspicious", async () => {
  const blocked = { ...formatted, remotePictures: { kind: "blocked", reason: "junk", sender: null } };
  const calls = serve({
    messages: { 10: [message(1, "Offer"), message(2, "News"), message(3, "Junk")] },
    opened: (id, trusted) =>
      id === 3
        ? (blocked as Opened)
        : id === 2 || trusted.includes("s1@example.com")
          ? ({ ...formatted, remotePictures: { kind: "shown" } } as Opened)
          : formatted,
  });
  render(<App client={client()} />);
  const address = async (id: number) => {
    const frame = await screen.findByTitle("Message");
    await waitFor(() => expect(frame.isConnected).toBe(true));
    return screen.getByTitle("Message").getAttribute("src")?.replace(`http://mail.localhost/message/${id}`, "");
  };
  fireEvent.click(await screen.findByText("News"));
  expect(await address(2)).toBe("?remote");
  expect(screen.queryByRole("button", { name: /images|once|Trust/ })).toBeNull();

  // Trusting would not help there.
  fireEvent.click(screen.getByText("Junk"));
  expect(await screen.findByText("Junk mail, images hidden")).toBeTruthy();
  expect(await address(3)).toBe("");
  expect(screen.queryByRole("button", { name: "Trust this sender" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show once" }));
  expect(await address(3)).toBe("?remote");

  fireEvent.click(screen.getByText("Offer"));
  expect(await screen.findByText("Sender not verified, images hidden")).toBeTruthy();
  expect(await address(1)).toBe("");
  const trust = screen.getByRole("button", { name: "Trust this sender" });
  trust.focus();
  fireEvent.click(trust);
  await waitFor(async () => expect(await address(1)).toBe("?remote"));
  expect(calls.filter(({ command }) => command === "action_trust_sender").map(({ args }) => args)).toEqual([
    { address: "s1@example.com" },
  ]);
  expect(screen.queryByRole("button", { name: "Trust this sender" })).toBeNull();
  await waitFor(() => expect(document.activeElement?.tagName).toBe("ARTICLE"));

  // The settings can take it back, which applies to the message that is open.
  fireEvent.keyDown(window, { key: ",", ctrlKey: true });
  const remove = await screen.findByRole("button", { name: "Remove s1@example.com" });
  remove.focus();
  fireEvent.click(remove);
  await waitFor(async () => expect(await address(1)).toBe(""));
  await waitFor(() => expect(screen.queryByText("Trusted senders")).toBeNull());
  const automatic = screen.getByRole("switch", { name: "Show images automatically" });
  expect(document.activeElement).toBe(automatic);
  fireEvent.click(automatic);
  await waitFor(() => {
    const [change] = calls.filter(({ command }) => command === "action_change_preferences");
    expect(change?.args).toMatchObject({ preferences: { notify: true, showPictures: false } });
  });
});

test("the focus can be seen in a formatted message if a key has led there", async () => {
  serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));
  const frame = await screen.findByTitle("Message");
  const shows = () => frame.parentElement?.hasAttribute("data-focused");
  const enter = () => {
    // As in browsers: the frame is the active element, and the window has lost the focus.
    Object.defineProperty(document, "activeElement", { value: frame, configurable: true });
    fireEvent.blur(window);
  };
  // With the mouse.
  enter();
  expect(shows()).toBe(false);
  fireEvent.keyDown(window, { key: "Tab" });
  enter();
  expect(shows()).toBe(true);
  // The last Tab leaves the page, which then has the focus without any element.
  fireEvent.focus(window);
  expect(shows()).toBe(false);
  // Tab went to something else first, and then the frame was clicked.
  fireEvent.keyDown(window, { key: "Tab" });
  fireEvent.focusIn(screen.getByRole("listbox"));
  enter();
  expect(shows()).toBe(false);
  delete (document as { activeElement?: unknown }).activeElement;
});

test("attachments can be opened if that is harmless, and saved", async () => {
  const calls = serve({ messages: { 10: [message(1, "Offer")] }, opened: () => formatted });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));

  fireEvent.click(await screen.findByRole("button", { name: "Open a.pdf" }));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "File access failed",
  );
  fireEvent.click(screen.getByRole("button", { name: "Save a.exe" }));
  expect(calls).toContainEqual({ command: "action_save_attachment", args: { attachmentId: 6 } });
  expect(screen.getByRole("button", { name: "Save a.pdf" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Open a.exe" })).toBeNull();
  expect(screen.queryByText("logo.png")).toBeNull();
});

const saving = (change: Partial<SaveView> = {}): SaveView => ({
  id: 9,
  messageId: 1,
  isRunning: false,
  done: 0,
  total: 2,
  failed: [],
  ...change,
});

test("all attachments are saved together, once, while the user goes on", async () => {
  let saves: SaveView[] = [];
  let end = (_result: unknown) => {};
  const calls = serve({
    messages: { 10: [message(1, "Offer"), message(2, "Other")] },
    opened: (id) => (id === 1 ? formatted : { ...formatted, attachments: formatted.kind === "ready" ? formatted.attachments.slice(0, 1) : [] }),
    saves: () => saves,
    save: () => new Promise((resolve) => (end = resolve)),
  });
  const started = () => calls.filter(({ command }) => command === "action_save_attachments");
  const change = (next: SaveView[]) => {
    saves = next;
    return act(() => emit(SAVING_EVENT));
  };
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Offer"));
  const button = await screen.findByRole("button", { name: "Save all" });
  button.focus();
  fireEvent.click(button);
  fireEvent.click(button);
  // Pictures in the text are not listed, so they are not meant.
  expect(started()).toEqual([
    { command: "action_save_attachments", args: { messageId: 1, attachmentIds: [5, 6] } },
  ]);

  await change([saving({ isRunning: true, done: 1 })]);
  await waitFor(() => expect(button.textContent).toBe("Saving 1 of 2"));
  expect(button.getAttribute("aria-disabled")).toBe("true");
  expect(document.activeElement).toBe(button);
  // Of a single one, there is nothing to save together.
  fireEvent.click(screen.getByText("Other"));
  await waitFor(() => expect(screen.queryByRole("button", { name: "Save a.exe" })).toBeNull());
  expect(screen.queryByRole("button", { name: /^Sav(e all|ing)/ })).toBeNull();
  // It goes on, and is not started again.
  fireEvent.click(screen.getAllByText("Offer")[0] as HTMLElement);
  fireEvent.click(await screen.findByRole("button", { name: "Saving 1 of 2" }));
  expect(started()).toHaveLength(1);
  await act(async () => end({ saved: 2, failed: 0 }));
  await change([]);

  fireEvent.click(await screen.findByRole("button", { name: "Save all" }));
  await act(async () => end({ saved: 2, failed: 0 }));
  expect(await screen.findByText("Attachments saved: 2")).toBeTruthy();
  expect(started()).toHaveLength(2);
  // The user has changed their mind.
  fireEvent.click(screen.getByRole("button", { name: "Save all" }));
  await act(async () => end(null));
  expect(screen.queryByText("Attachments saved: 2")).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
});

test("a notice says which attachments were not saved, and saves only those", async () => {
  const failed = [
    { name: "a.pdf", code: "disk_full" },
    { name: null, code: "disk_full" },
    { name: "a.exe", code: "directory_missing" },
  ];
  let saves = [saving({ failed })];
  let end = (_result: unknown) => {};
  const calls = serve({
    messages: { 10: [message(1, "Offer")] },
    saves: () => saves,
    save: () => new Promise((resolve) => (end = resolve)),
  });
  const again = () => calls.filter(({ command }) => command.startsWith("action_save_again"));
  const change = (next: SaveView[]) => {
    saves = next;
    return act(() => emit(SAVING_EVENT));
  };
  render(<App client={client()} />);
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toBe(
    "Attachments not saved (3): Disk full, Destination folder not found",
  );
  const names = (reason: string) =>
    within(screen.getByRole("list", { name: reason })).getAllByRole("listitem").map((item) => item.textContent);
  expect(names("Disk full")).toEqual(["a.pdf", "Unnamed file"]);
  expect(names("Destination folder not found")).toEqual(["a.exe"]);
  const retry = screen.getByRole("button", { name: "Retry" });
  retry.focus();
  fireEvent.click(retry);
  fireEvent.click(retry);
  fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  expect(again()).toEqual([{ command: "action_save_again", args: { id: 9, elsewhere: false } }]);
  await change([saving({ isRunning: true, done: 1, total: 3, failed })]);
  await waitFor(() => expect(retry.textContent).toBe("Saving 1 of 3"));
  expect(document.activeElement).toBe(retry);
  expect(screen.queryByRole("alert")).toBeNull();
  await act(async () => end({ saved: 2, failed: 1 }));
  await change([saving({ failed: failed.slice(2) })]);
  // It is a new one, which is said again.
  expect((await screen.findByRole("alert")).textContent).toContain("not saved (1)");

  fireEvent.click(screen.getByRole("button", { name: "Choose another folder…" }));
  expect(again()[1]?.args).toEqual({ id: 9, elsewhere: true });
  await act(async () => end({ saved: 1, failed: 0 }));
  await change([]);
  await waitFor(() => expect(screen.queryByText(/not saved/)).toBeNull());
});

test("a link is only opened after showing where it goes", async () => {
  const calls = serve();
  render(<App client={client()} />);
  await screen.findByRole("button", { name: /^Inbox(?! actions)/ });
  const link = { address: "https://evil.example/login", target: "evil.example", isMail: false };
  const opened = () => calls.filter((call) => call.command === "action_open_link");

  await act(() => emit("link", link));
  const dialog = await screen.findByRole("dialog", { name: "Open link?" });
  expect(within(dialog).getByText("evil.example")).toBeTruthy();
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(opened()).toEqual([]);

  await act(() => emit("link", link));
  fireEvent.click(await screen.findByRole("button", { name: "Open" }));
  await waitFor(() =>
    expect(opened()).toEqual([
      { command: "action_open_link", args: { address: "https://evil.example/login" } },
    ]),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
});

test("a message is printed as it is shown", async () => {
  const calls = serve({
    folders: [folder(10, "INBOX", { role: "inbox" })],
    messages: { 10: [message(1, "Hello")] },
  });
  render(<App client={client()} />);
  await screen.findByText("Hello");
  const printed = () =>
    calls.filter(({ command }) => command === "action_print").map(({ args }) => args);
  // Nothing is shown yet.
  fireEvent.keyDown(document.body, { key: "p", ctrlKey: true });
  expect(printed()).toEqual([]);
  fireEvent.click(screen.getByText("Hello"));
  await screen.findByText("Text of 1");
  const more = await screen.findByRole("button", { name: "More actions" });
  fireEvent.click(more);
  fireEvent.click(await screen.findByRole("menuitem", { name: "Print…" }));
  await waitFor(() => expect(printed().length).toBe(1));
  const { request } = printed()[0] as { request: PrintRequest };
  expect(request.lines[0]?.[0]).toBe("From");
  expect(request.lines.map(([label]) => label)).toContain("Date");
  // The browser would print the whole window.
  const event = createEvent.keyDown(document.body, { key: "p", ctrlKey: true });
  fireEvent(document.body, event);
  expect(event.defaultPrevented).toBe(true);
  // Rust reports the key if it was pressed in the frame of the message.
  await act(() => emit("print"));
  await waitFor(() => expect(printed()).toEqual([{ request }, { request }, { request }]));
});

test("the button for printing waits in its place until the text is there", async () => {
  let opened: Opened = { kind: "downloading" };
  const calls = serve({
    folders: [folder(10, "INBOX", { role: "inbox" })],
    messages: { 10: [message(1, "Hello")] },
    opened: () => opened,
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Hello"));
  const button = await screen.findByRole("button", { name: "Print" });
  expect(button.title).toBe("Print (Ctrl+P)");
  expect(button.getAttribute("aria-keyshortcuts")).toBe("Control+P");
  expect(button.getAttribute("aria-disabled")).toBe("true");
  button.focus();
  fireEvent.click(button);
  const printed = () => calls.filter(({ command }) => command === "action_print").length;
  expect(printed()).toBe(0);
  opened = {
    kind: "ready",
    text: "Text",
    hasHtml: false,
    remotePictures: { kind: "none" },
    attachments: [],
    recipients: { to: [], cc: [], bcc: [] },
  };
  await act(() => emit(MAIL_EVENT, { ...changed, messages: null }));
  await waitFor(() => expect(button.getAttribute("aria-disabled")).toBeNull());
  // It is still the same button.
  expect(document.activeElement).toBe(button);
  fireEvent.click(button);
  await waitFor(() => expect(printed()).toBe(1));
});

test("several accounts open with all inboxes together", async () => {
  const calls = serve(twoAccounts);
  render(<App client={client()} />);
  const subjects = async () =>
    (await messageOptions()).map((row) => row.textContent?.match(/One|Two|Three|Four|Five/)?.[0]);
  await screen.findByText("One");
  expect(await subjects()).toEqual(["One", "Two", "Three", "Four"]);
  const all = screen.getByRole("button", { name: /^All inboxes(?! actions)/ });
  expect(all.getAttribute("aria-current")).toBe("page");
  await waitFor(() => expect(all.textContent).toContain("5 unread"));
  // Only here it is not clear which account a message belongs to.
  const list = screen.getByRole("listbox");
  expect(within(list).getAllByText("b@example.com").length).toBe(2);

  fireEvent.keyDown(window, { key: "F9" });
  for (const accountId of [1, 2]) {
    expect(calls).toContainEqual({ command: "action_sync_now", args: { accountId } });
  }

  fireEvent.click(screen.getByRole("button", { name: "Work 7 unread" }));
  expect(await screen.findByText("Five")).toBeTruthy();
  expect(await subjects()).toEqual(["Five"]);
  expect(all.getAttribute("aria-current")).toBeNull();
  expect(within(screen.getByRole("listbox")).queryByText("b@example.com")).toBeNull();
});

test("a new message in an inbox appears in all inboxes together", async () => {
  const messages = { 10: [message(1, "One")], 20: [message(2, "Two", { accountId: 2 })] };
  serve({ ...twoAccounts, messages });
  render(<App client={client()} />);
  await screen.findByText("Two");
  messages[20].push(message(6, "Late", { accountId: 2 }));
  const event: Event = { kind: "changed", accounts: [], folders: [20], messages: [6] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Late")).toBeTruthy();
});

test("searches while typing, in all accounts or one, and returns to the folder", async () => {
  const found = [
    message(1, "One", { receivedAt: 1_700_000_100 }),
    message(5, "Five", { accountId: 2 }),
  ];
  const calls = serve({
    ...twoAccounts,
    search: (_, accountId) =>
      found.filter((row) => accountId === null || row.accountId === accountId),
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");

  fireEvent.keyDown(window, { key: "f", ctrlKey: true });
  const box = searchFor("fi");
  expect(document.activeElement).toBe(box);
  searchFor(" five ");
  expect(await screen.findByText("Found: 2")).toBeTruthy();
  expect(await screen.findByText("Five")).toBeTruthy();
  expect(screen.queryByText("Two")).toBeNull();
  expect(screen.getByText("No message selected")).toBeTruthy();
  const searches = () => calls.filter((call) => call.command === "query_search");
  expect(searches().map((call) => call.args)).toEqual([{ query: "five", accountId: null }]);

  // On from the box to the results.
  fireEvent.keyDown(box, { key: "ArrowDown" });
  expect(document.activeElement).toBe(screen.getByRole("listbox"));
  expect(await screen.findByText("Text of 1")).toBeTruthy();

  fireEvent.change(screen.getByRole("combobox", { name: "Search in" }), {
    target: { value: "2" },
  });
  expect(await screen.findByText("Found: 1")).toBeTruthy();
  expect(screen.queryByText("One")).toBeNull();
  expect(searches().at(-1)?.args).toEqual({ query: "five", accountId: 2 });

  fireEvent.keyDown(box, { key: "Escape" });
  expect(await screen.findByText("Two")).toBeTruthy();
  expect((box as HTMLInputElement).value).toBe("");
});

test("results say which folder they are in, and follow moves and new names", async () => {
  const row = message(5, "Five", { accountId: 2, folders: [21] });
  const mailbox: Mailbox = {
    ...twoAccounts,
    folders: [
      ...(twoAccounts.folders ?? []),
      folder(11, "Archive", { role: "archive" }),
      folder(22, "Clients/ACME", { accountId: 2 }),
    ],
    search: () => [message(1, "One", { folders: [10, 11] }), row],
  };
  const calls = serve(mailbox);
  const { container } = render(<App client={client()} />);
  await screen.findByText("Two");
  const named = () =>
    [...container.querySelectorAll("[data-folder]")].map((place) => [
      place.querySelector("[aria-hidden]")?.textContent,
      place.querySelector(".sr-only")?.textContent,
      place.getAttribute("title"),
    ]);
  expect(named()).toEqual([]);
  searchNow("e");
  await waitFor(() => expect(named()).toEqual([["Inbox", "Inbox", "Inbox"], ["Work", "Work", "Work"]]));
  // The account is still there.
  expect(within(await rowWith("Five")).getByTitle("b@example.com")).toBeTruthy();
  // Text for screen readers is cut off with a long name. Otherwise it would widen the list.
  const cut = [...container.querySelectorAll("[role=option] .truncate > .sr-only")];
  expect(cut).toHaveLength(4);
  for (const text of cut) {
    expect(text.parentElement?.classList.contains("relative")).toBe(true);
  }
  const reads = () => calls.filter(({ command }) => /query_(search|rows)/.test(command)).length;

  row.folders = [22];
  await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [21, 22], messages: [5] }));
  const inner = "Clients / ACME";
  await waitFor(() => expect(named()[1]).toEqual(["ACME", inner, inner]));

  // A new name needs neither another search nor the rows.
  await waitFor(() => expect(calls.filter(({ command }) => command === "query_search")).toHaveLength(2));
  const before = reads();
  mailbox.folders = mailbox.folders?.map((item) =>
    item.id === 22 ? { ...item, name: "Clients/Acme Ltd", path: ["Clients", "Acme Ltd"] } : item,
  );
  await act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [22], messages: [] }));
  await waitFor(() => expect(named()[1]?.[1]).toBe("Clients / Acme Ltd"));
  expect(reads()).toBe(before);

  fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
  await screen.findByText("Two");
  expect(named()).toEqual([]);
});

test("choosing a folder ends the search", async () => {
  serve({ ...twoAccounts, search: () => [] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const box = searchNow("nothing");
  expect(await screen.findByText("No results")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: /^Work(?! actions)/ }));
  expect(await screen.findByText("Five")).toBeTruthy();
  expect((box as HTMLInputElement).value).toBe("");
});

test("waits for the input method before searching", async () => {
  const calls = serve({ messages: { 10: [message(1, "One")] }, search: () => [] });
  render(<App client={client()} />);
  await screen.findByText("One");
  const box = screen.getByRole("searchbox");
  fireEvent.compositionStart(box);
  searchFor("huiyi");
  fireEvent.keyDown(box, { key: "Enter", isComposing: true });
  await new Promise((resolve) => setTimeout(resolve, 2 * SEARCH_DELAY_MS));
  const searches = () => calls.filter((call) => call.command === "query_search");
  expect(searches()).toEqual([]);

  searchFor("会议");
  fireEvent.compositionEnd(box);
  expect(await screen.findByText("No results")).toBeTruthy();
  expect(searches().map((call) => call.args)).toEqual([{ query: "会议", accountId: null }]);
});

test("many results are read a page at a time, and all of them can be chosen", async () => {
  const calls = serve({ messages: { 10: [] }, search: () => many(12_000) });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("subject");
  expect(await screen.findByText("Newest 10,000 only")).toBeTruthy();
  await screen.findByText("Subject 1");
  const pages = () => calls.filter((call) => call.command === "query_rows");
  expect(pages()).toHaveLength(1);
  expect((pages()[0]?.args as { ids: number[] }).ids).toHaveLength(100);

  scrollList(5_000 * 76);
  expect(await screen.findByText("Subject 5001")).toBeTruthy();
  fireEvent.keyDown(screen.getByRole("listbox"), { key: "a", ctrlKey: true });
  expect(await screen.findByText("10,000 messages selected")).toBeTruthy();
});

test("new matches appear, and the choice stays", async () => {
  const found = [message(2, "Two"), message(3, "Three")];
  serve({ messages: { 10: [] }, search: () => found });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("t");
  fireEvent.click(await screen.findByText("Three"));
  found.unshift(message(1, "Ten"));
  const event: Event = { kind: "changed", accounts: [], folders: [10], messages: [1] };
  await act(() => emit(MAIL_EVENT, event));
  expect(await screen.findByText("Ten")).toBeTruthy();
  const row = (await messageOptions()).find((option) => option.textContent?.includes("Three"));
  expect(row?.getAttribute("aria-selected")).toBe("true");
  expect(screen.getByText("Text of 3")).toBeTruthy();
});

test("says so when a search fails", async () => {
  serve({
    messages: { 10: [] },
    search: () => {
      throw { code: "store_failed" };
    },
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("x");
  expect((await screen.findByRole("alert")).textContent).toBe("Search failed");
});

/** Three messages, of which the second is a reply that was sent. */
function trip(): { inbox: MessageRow[]; all: MessageRow[] } {
  const part = (id: number, subject: string, change: Partial<MessageRow> = {}) =>
    message(id, subject, { threadId: 1, receivedAt: 1_700_000_000 + id, ...change });
  const first = part(1, "Trip", { seen: false });
  const sent = part(2, "Re: Trip", { from: [{ name: "Me", email: "a@example.com" }] });
  const last = part(3, "Re: Re: Trip");
  return {
    inbox: [{ ...last, threadSize: 3, seen: false }, message(9, "Alone")],
    all: [last, sent, first],
  };
}

test("a conversation is one row, and all of its messages can be read", async () => {
  const { inbox, all } = trip();
  serve({ messages: { 10: inbox }, conversation: () => all });
  render(<App client={client()} />);
  const [row, alone] = await messageOptions();
  expect(row?.textContent).toContain("3 messages");
  expect(row?.textContent).toContain("Unread");
  expect(alone?.textContent).not.toContain("messages");

  fireEvent.click(row as HTMLElement);
  const parts = await screen.findByRole("list", { name: "Conversation" });
  const others = () =>
    within(parts)
      .getAllByRole("button")
      .map((button) => button.textContent);
  // The newest one is in front, and the others are behind it in their order.
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(within(screen.getByRole("article")).getByText("Sender 3")).toBeTruthy();
  expect(others()).toEqual([
    expect.stringContaining("Me"),
    expect.stringMatching(/Unread.*Sender 1/),
  ]);

  fireEvent.click(screen.getByRole("button", { name: "3 messages" }));
  fireEvent.click(within(parts).getAllByRole("button")[0] as HTMLElement);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(within(screen.getByRole("article")).getByText("Me")).toBeTruthy();
  expect(others()).toEqual([
    expect.stringContaining("Sender 3"),
    expect.stringMatching(/Unread.*Sender 1/),
  ]);
  fireEvent.keyDown(window, { key: "n" });
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  fireEvent.keyDown(window, { key: "n" });
  fireEvent.keyDown(window, { key: "p" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();

  // The list goes from conversation to conversation.
  fireEvent.keyDown(window, { key: "j" });
  expect(await screen.findByText("Text of 9")).toBeTruthy();
});

test("a new message in a conversation does not replace the one that is read", async () => {
  const { inbox, all } = trip();
  const mailbox: Mailbox = { messages: { 10: inbox }, conversation: () => all };
  serve(mailbox);
  render(<App client={client()} />);
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  await screen.findByText("Text of 3");

  const next = message(4, "News", { threadId: 1, threadSize: 4 });
  mailbox.messages = { 10: [next, message(9, "Alone")] };
  mailbox.conversation = () => [next, ...all];
  const event: Event = { kind: "changed", accounts: [], folders: [10], messages: [4] };
  await act(() => emit(MAIL_EVENT, event));
  const button = await screen.findByRole("button", { name: "4 messages" });
  expect(button.title).toBe("Expand or collapse conversation (O)");
  expect(screen.getByText("Text of 3")).toBeTruthy();
  // It is still the chosen conversation, with another newest message.
  const [row] = await messageOptions();
  expect(row?.textContent).toContain("News");
  expect(row?.getAttribute("aria-selected")).toBe("true");
});

const deckButton = (name = "3 messages") => screen.getByRole("button", { name });
const isSpread = () => screen.getByRole("list", { name: "Conversation" }).inert !== true;
async function openTrip(change: Partial<Mailbox> = {}) {
  const { inbox, all } = trip();
  const conversation = (id: number) => (id === 9 ? inbox.slice(1) : all);
  const calls = serve({ messages: { 10: inbox }, conversation, ...change });
  render(<App client={client()} />);
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  await screen.findByText("Text of 3");
  await screen.findByRole("button", { name: /Sender 1/ });
  return calls;
}
const strips = () =>
  within(screen.getByRole("list", { name: "Conversation" })).getAllByRole("button");

test("the messages of a conversation can be spread out, chosen and folded up with keys", async () => {
  await openTrip();
  const listbox = screen.getByRole("listbox");
  act(() => listbox.focus());
  expect(deckButton().getAttribute("aria-expanded")).toBe("false");
  expect(deckButton().getAttribute("aria-keyshortcuts")).toBe("O");
  expect(isSpread()).toBe(false);

  // The one next to the message comes first, and the others are before it.
  fireEvent.keyDown(listbox, { key: "o" });
  expect(deckButton("Collapse").getAttribute("aria-expanded")).toBe("true");
  expect(isSpread()).toBe(true);
  expect(strips().indexOf(document.activeElement as HTMLElement)).toBe(1);
  // Holding the key is not pressing it again.
  fireEvent.keyDown(document.activeElement as Element, { key: "o", repeat: true });
  expect(isSpread()).toBe(true);
  fireEvent.keyDown(document.activeElement as Element, { key: "o" });
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article"));

  fireEvent.keyDown(document.activeElement as Element, { key: "o" });
  act(() => strips()[0]?.focus());
  fireEvent.click(strips()[0] as HTMLElement);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Re: Trip" }));

  fireEvent.click(deckButton());
  expect(strips()[1]).toBe(document.activeElement);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article"));
});

test("Escape folds a conversation up only from the reading pane, and after a menu or a dialog", async () => {
  await openTrip();
  fireEvent.keyDown(window, { key: "o" });
  const listbox = screen.getByRole("listbox");
  act(() => listbox.focus());
  fireEvent.keyDown(listbox, { key: "Escape" });
  act(() => screen.getByRole("searchbox").focus());
  fireEvent.keyDown(screen.getByRole("searchbox"), { key: "Escape" });
  expect(isSpread()).toBe(true);

  const more = screen.getByRole("button", { name: "More actions" });
  more.focus();
  fireEvent.click(more);
  fireEvent.keyDown(document.activeElement as Element, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(isSpread()).toBe(true);
  fireEvent.keyDown(document.activeElement as Element, { key: "?" });
  const dialog = await screen.findByRole("dialog", { name: "Keyboard shortcuts" });
  expect(dialog.textContent).toContain("Expand or collapse conversation");
  fireEvent.keyDown(dialog, { key: "Escape" });
  expect(isSpread()).toBe(true);
  fireEvent.click(within(dialog).getByRole("button", { name: "Close" }));

  act(() => more.focus());
  fireEvent.keyDown(more, { key: "Escape", isComposing: true });
  expect(isSpread()).toBe(true);
  fireEvent.keyDown(more, { key: "Escape" });
  expect(isSpread()).toBe(false);
});

test("other keys in a conversation that is spread out, and where the focus goes", async () => {
  await openTrip();
  const listbox = screen.getByRole("listbox");
  // N goes to the next one and folds up. Its strip cannot keep the focus.
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(document.activeElement as Element, { key: "n" });
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(screen.getByRole("article"));
  // Who is in the list stays there.
  fireEvent.keyDown(window, { key: "o" });
  act(() => listbox.focus());
  fireEvent.keyDown(listbox, { key: "p" });
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(isSpread()).toBe(false);
  expect(document.activeElement).toBe(listbox);
  // Another row, and back.
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(document.activeElement as Element, { key: "j" });
  await screen.findByText("Text of 9");
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Alone" }));
  expect(screen.queryByRole("button", { name: /^\d+ messages$/ })).toBeNull();
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(window, { key: "k" });
  await screen.findByText("Text of 3");
  await screen.findByRole("button", { name: /Sender 1/ });
  expect(isSpread()).toBe(false);
});

test("one message is archived or deleted while the conversation is spread out", async () => {
  const { inbox, all } = trip();
  let shown = all;
  // The conversation has others, so its row is still in the list.
  const calls = await openTrip({ messages: { 10: inbox }, conversation: () => shown, stays: true });
  fireEvent.keyDown(window, { key: "o" });
  const leave = async (id: number) => {
    shown = shown.filter((message) => message.id !== id);
    await act(() =>
      emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [id] }),
    );
  };
  screen.getByRole("button", { name: "More actions" }).focus();
  chooseInCard("Archive only this message");
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  await leave(3);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  expect(isSpread()).toBe(true);
  expect(strips()).toHaveLength(1);
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Re: Trip" }));
  chooseInCard("Delete only this message");
  await waitFor(() => expect(removals(calls)).toHaveLength(2));
  expect(removals(calls).map(({ args }) => args)).toMatchObject([
    { targets: alone(3) },
    { targets: alone(2) },
  ]);
  await leave(2);
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  expect(screen.queryByRole("list", { name: "Conversation" })).toBeNull();
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Trip" }));
});

test("a found message is opened inside its conversation", async () => {
  const { inbox, all } = trip();
  serve({ messages: { 10: inbox }, conversation: () => all, search: () => all.slice(1) });
  render(<App client={client()} />);
  await messageOptions();
  searchNow("trip");
  await screen.findByText("Found: 2");
  const [sent, first] = await messageOptions();
  fireEvent.click(sent as HTMLElement);
  expect(await screen.findByText("Text of 2")).toBeTruthy();
  // Another message of the same conversation.
  fireEvent.click(first as HTMLElement);
  expect(await screen.findByText("Text of 1")).toBeTruthy();
  expect(screen.getByRole("list", { name: "Conversation" })).toBeTruthy();
});

test("conversations can be turned off", async () => {
  const { inbox, all } = trip();
  const calls = serve({ messages: { 10: inbox }, conversation: () => all });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByRole("button", { name: "Account and settings" }));
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  const toggle = screen.getByRole<HTMLInputElement>("switch", {
    name: "Group by conversation",
  });
  expect(toggle.checked).toBe(true);
  fireEvent.click(toggle);
  expect(toggle.checked).toBe(false);
  // The settings stay open for that.
  fireEvent.click(within(screen.getByRole("dialog", { name: "Settings" })).getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "query_messages",
      args: { mailbox: { kind: "folder", id: 10 }, conversations: false, offset: 0, limit: 100 },
    }),
  );
  fireEvent.click((await messageOptions())[0] as HTMLElement);
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(screen.queryByRole("list", { name: "Conversation" })).toBeNull();
  expect(JSON.parse(localStorage.getItem("colimail.settings") ?? "{}").conversations).toBe(false);
});

test("a message is read once it was shown for a while, but not when skipped over", async () => {
  const unread = { seen: false };
  const calls = serve({
    messages: {
      10: [message(1, "One", unread), message(2, "Two", unread), message(3, "Three", unread)],
    },
    opened: (id) =>
      id === 3
        ? { kind: "downloading" }
        : { kind: "ready", text: `Text of ${id}`, hasHtml: false, remotePictures: { kind: "none" }, attachments: [], recipients: { to: [], cc: [], bcc: [] } },
  });
  render(<App client={client()} />);
  await messageOptions();
  stopClock();
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  pass(READ_DELAY_MS / 2);
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Text of 2")).toBeTruthy());
  // By now, the first one would have been read.
  pass(READ_DELAY_MS / 2);
  expect(marks(calls)).toEqual([]);
  pass(READ_DELAY_MS / 2);
  expect(marks(calls)).toEqual([markOf([2], "seen", true)]);

  // There is nothing to read yet.
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Downloading…")).toBeTruthy());
  pass(READ_DELAY_MS * 2);
  expect(marks(calls)).toHaveLength(1);
});

test("U and S change the message that is shown, and what the user says counts", async () => {
  const row = message(1, "One", { seen: false });
  const calls = serve({ messages: { 10: [row] }, conversation: () => [{ ...row }] });
  render(<App client={client()} />);
  fireEvent.keyDown(window, { key: "u" });
  const one = await screen.findByText("One");
  stopClock();
  fireEvent.click(one);
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  const refresh = () =>
    act(() => emit(MAIL_EVENT, { kind: "changed", accounts: [], folders: [10], messages: [1] }));

  fireEvent.keyDown(window, { key: "u" });
  row.seen = true;
  await refresh();
  const button = (name: string) => screen.getByRole("button", { name });
  await untilThen(() => expect(button("Mark as unread")).toBeTruthy());
  fireEvent.click(button("Mark as unread"));
  row.seen = false;
  await refresh();
  await untilThen(() => expect(button("Mark as read")).toBeTruthy());
  pass(READ_DELAY_MS * 2);
  fireEvent.keyDown(window, { key: "s" });
  expect(marks(calls)).toEqual([
    markOf([1], "seen", true),
    markOf([1], "seen", false),
    markOf([1], "flagged", true),
  ]);
});

test("the star of a row changes the conversation without opening it", async () => {
  const calls = serve({
    messages: { 10: [message(1, "One", { threadId: 7, threadSize: 3 }), message(2, "Two")] },
  });
  render(<App client={client()} />);
  const [first] = await messageOptions();
  fireEvent.click(first?.querySelector("[data-star]") as Element);
  expect(screen.getByText("No message selected")).toBeTruthy();
  const targets = (ids: number[]) => ({
    kind: "conversations",
    ids,
    mailbox: { kind: "folder", id: 10 },
  });
  expect(marks(calls)).toEqual([{ targets: targets([7]), mark: "flagged", value: true }]);

  // Several at once, by key and by button.
  fireEvent.click(first as Element);
  fireEvent.click(screen.getByText("Two"), { ctrlKey: true });
  await screen.findByText("2 conversations selected");
  fireEvent.keyDown(window, { key: "u" });
  fireEvent.click(screen.getByRole("button", { name: "Remove star" }));
  expect(marks(calls).slice(1)).toEqual([
    { targets: targets([7, 2]), mark: "seen", value: false },
    { targets: targets([7, 2]), mark: "flagged", value: false },
  ]);
});

test("all messages of a conversation can be marked as read", async () => {
  const all = [message(1, "Newest", { seen: true }), message(2, "Older", { seen: false })];
  all.push(message(3, "Oldest", { seen: false }));
  const calls = serve({ messages: { 10: [all[0] as MessageRow] }, conversation: () => all });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Newest"));
  fireEvent.click(await screen.findByRole("button", { name: "Mark all as read" }));
  expect(marks(calls)).toEqual([markOf([2, 3], "seen", true)]);
});

test("found messages are marked one by one", async () => {
  const calls = serve({
    messages: { 10: [] },
    search: () => [message(1, "One", { threadId: 7 }), message(2, "Two", { threadId: 7 })],
  });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("o");
  await screen.findByText("Found: 2");
  const [first] = await messageOptions();
  fireEvent.click(first?.querySelector("[data-star]") as Element);
  expect(marks(calls)).toEqual([markOf([1], "flagged", true)]);
});

test("the buttons say that they are for a conversation before its messages are read", async () => {
  const calls = serve({
    messages: { 10: [thread[0] as MessageRow] },
    conversation: () => new Promise<never>(() => {}) as unknown as MessageRow[],
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("Part 1"));
  await screen.findByText("Text of 1");
  fireEvent.click(screen.getByRole("button", { name: `${PREFIX}Delete` }));
  await waitFor(() => expect(removals(calls)).toHaveLength(1));
  expect(removals(calls)[0]?.args).toMatchObject({ targets: whole });
});

test("the buttons stay when the next message opens, and the focus stays in the pane", async () => {
  serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  const button = screen.getByRole("button", { name: "Archive" });
  button.focus();
  fireEvent.click(button);
  await screen.findByText("Text of 2");
  expect(document.activeElement).toBe(button);

  act(() => screen.getByRole("article").focus());
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 3");
  expect(document.activeElement).toBe(screen.getByRole("article", { name: "Three" }));
});

test("the card says who has written, and the address unless there are several", async () => {
  const people = [
    { name: "Ann", email: "ann@example.com" },
    { name: null, email: "bob@example.com" },
  ];
  serve({
    messages: {
      10: [
        message(1, "One", { from: people.slice(0, 1) }),
        message(2, "Two", { from: people }),
        message(3, "Three", { from: people.slice(1) }),
      ],
    },
  });
  render(<App client={client()} />);
  await messageOptions();
  const senders = async (id: number) => {
    fireEvent.keyDown(window, { key: "j" });
    await screen.findByText(`Text of ${id}`);
    const texts = screen.getByRole("article").querySelectorAll("header p > [title]");
    return [...texts].map((element) => element.textContent);
  };
  expect(await senders(1)).toEqual(["Ann", "ann@example.com"]);
  expect(await senders(2)).toEqual(["Ann, bob@example.com"]);
  expect(await senders(3)).toEqual(["bob@example.com"]);
});

test("the card says whom a message is for, and lists everybody with their address on demand", async () => {
  const person = (name: string) => ({ name, email: `${name.toLowerCase()}@example.com` });
  const many = Array.from({ length: 60 }, (_, index) => person(`P${index + 1}`));
  const nobody = { to: [], cc: [], bcc: [] };
  serve({
    messages: {
      10: [
        message(1, "One", { to: many.slice(0, 3), toCount: 60, cc: [person("Cora")], ccCount: 1 }),
        message(2, "Two"),
      ],
    },
    opened: (id) => ({
      kind: "ready",
      text: `Text of ${id}`,
      hasHtml: false,
      remotePictures: { kind: "none" },
      attachments: [],
      recipients: id === 1 ? { to: many, cc: [person("Cora")], bcc: [person("Bea")] } : nobody,
    }),
  });
  render(<App client={client()} />);
  await messageOptions();
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 1");
  const card = () => within(screen.getByRole("article"));
  const line = card().getByRole("button", { name: /^(To |\(no)/ });
  expect(line.textContent).toBe("To P1, P2, P3 and 57 moreCc CoraBcc Bea");
  expect(card().queryByText(/p1@example.com/)).toBeNull();

  fireEvent.click(line);
  expect(line.getAttribute("aria-expanded")).toBe("true");
  const list = document.getElementById(line.getAttribute("aria-controls") as string) as HTMLElement;
  expect([...list.querySelectorAll("dt")].map((term) => term.textContent)).toEqual(["From", "To", "Cc", "Bcc"]);
  expect(list.textContent).toContain("Sender 1 <s1@example.com>");
  expect(list.textContent).toContain("Cora <cora@example.com>");
  expect(list.textContent).toContain("Bea <bea@example.com>");
  expect(list.textContent).toContain("P50 <p50@example.com>");
  expect(list.textContent).not.toContain("P51");
  const all = within(list).getByRole("button", { name: "Show all 60" });
  all.focus();
  fireEvent.click(all);
  expect(list.textContent).toContain("P60 <p60@example.com>");
  // The button is gone, but not the focus.
  expect(list.contains(document.activeElement)).toBe(true);
  fireEvent.click(line);
  expect(list.isConnected).toBe(false);

  // The next message starts with the line again.
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText("Text of 2");
  expect(card().getByRole("button", { name: /^(To |\(no)/ }).textContent).toBe("(no recipients)");
});

test("what the user has written says whom it is for, in lists and conversations", async () => {
  const ben = { name: "Ben", email: "ben@example.com" };
  const written = { isOutgoing: true, from: [{ name: "Me", email: "a@example.com" }] };
  const sent = message(1, "One", { ...written, to: [ben], toCount: 1, threadSize: 2 });
  serve({
    messages: {
      10: [
        sent,
        message(2, "Two", { ...written, cc: [ben, { name: null, email: "c@example.com" }], ccCount: 2 }),
        message(3, "Three", { ...written, draft: true }),
        message(4, "Four", { to: [ben], toCount: 1 }),
      ],
    },
    conversation: () => [message(5, "One", { threadId: 1 }), sent],
  });
  render(<App client={client()} />);
  const people = (await messageOptions()).map((row) => row.querySelector("span.truncate")?.textContent);
  expect(people).toEqual([
    "To Ben",
    "To Ben, c@example.com",
    expect.stringContaining("(no recipients)"),
    "Sender 4",
  ]);
  fireEvent.keyDown(window, { key: "j" });
  await screen.findByText(/^Text of/);
  const strips = () =>
    [...document.querySelectorAll("[data-strip]")].map((strip) => strip.textContent);
  await waitFor(() => expect(strips()).toHaveLength(1));
  fireEvent.keyDown(window, { key: "o" });
  fireEvent.keyDown(window, { key: "n" });
  await waitFor(() => expect(strips()[0]).toMatch(/Sender 5|To Ben/));
});

test("a deleted message leaves the results of a search", async () => {
  const calls = serve({ messages: { 10: [] }, search: () => mail });
  render(<App client={client()} />);
  await screen.findByText("No messages");
  searchNow("o");
  await screen.findByText("Found: 3");
  fireEvent.click(await screen.findByText("Two"));
  await screen.findByText("Text of 2");
  fireEvent.keyDown(window, { key: "Delete" });
  expect(await screen.findByText("Found: 2")).toBeTruthy();
  expect(await screen.findByText("Text of 3")).toBeTruthy();
  expect(removals(calls)[0]?.args).toEqual({
    targets: { kind: "messages", ids: [2], mailbox: null },
    forGood: false,
  });
});

test("a row says what is known about a message, also to screen readers", async () => {
  serve({
    ...twoAccounts,
    messages: {
      10: [
        message(1, "One", {
          seen: false,
          flagged: true,
          answered: true,
          draft: true,
          hasAttachments: true,
          threadSize: 4,
          preview: "How it begins",
        }),
      ],
      20: [message(2, "Two", { accountId: 2 })],
    },
  });
  render(<App client={client()} />);
  await screen.findByText("One");
  const [first, second] = await messageOptions();
  const all = ["Unread", "Draft", "Sender 1", "4 messages", "Replied", "Starred", "One", "How it begins", "a@example.com"];
  for (const text of all) {
    expect(first?.textContent).toContain(text);
  }
  expect(within(first as HTMLElement).getByLabelText("Has attachments")).toBeTruthy();
  for (const text of ["Unread", "Draft", "messages", "Replied", "Starred"]) {
    expect(second?.textContent).not.toContain(text);
  }
  // Both have the same domain, so the part before it is shown.
  expect(within(second as HTMLElement).getByTitle("b@example.com").textContent).toMatch(/^b/);
});

test("without results there is a way out", async () => {
  serve({ ...twoAccounts, search: (_, accountId) => (accountId === 2 ? mail : []) });
  render(<App client={client()} />);
  await screen.findByText("One");
  searchNow("nothing");
  expect(await screen.findByText("No results")).toBeTruthy();
  // It is only said, not shown.
  const status = screen.getByText("Found: 0");
  expect(status.closest("[role=status]")).toBeTruthy();
  expect(status.classList.contains("sr-only")).toBe(true);

  // Another account can still be chosen.
  fireEvent.change(screen.getByRole("combobox", { name: "Search in" }), { target: { value: "2" } });
  const count = await screen.findByText("Found: 3");
  expect(count.classList.contains("sr-only")).toBe(false);
  fireEvent.change(screen.getByRole("combobox", { name: "Search in" }), { target: { value: "" } });
  await screen.findByText("No results");
  const [, clear] = screen.getAllByRole("button", { name: "Clear search" });
  fireEvent.click(clear as HTMLElement);
  expect(await screen.findByText("One")).toBeTruthy();
  const box = screen.getByRole<HTMLInputElement>("searchbox");
  expect(box.value).toBe("");
  expect(document.activeElement).toBe(box);
});

test("messages of several accounts cannot be moved together", async () => {
  serve({
    ...twoAccounts,
    messages: { 10: [message(1, "One")], 20: [message(2, "Two", { accountId: 2 })] },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  fireEvent.click(await screen.findByText("Two"), { ctrlKey: true });
  fireEvent.click(await screen.findByRole("button", { name: "Move to…" }));
  const dialog = await screen.findByRole("dialog", { name: "Move to" });
  expect(dialog.textContent).toContain("Cannot move messages from different accounts");
  expect(within(dialog).queryByRole("option")).toBeNull();
});

test("says so if there is no folder to archive to", async () => {
  serve({ messages: { 10: mail } });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  await screen.findByText("Text of 1");
  mockIPC(() => {
    throw { code: "no_archive" };
  }, events);
  fireEvent.keyDown(window, { key: "e" });
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Action failed: No archive folder",
  );
  expect(screen.getByText("Text of 1")).toBeTruthy();
});

test("what could not be done can be dismissed, and is said again the next time", async () => {
  serve({
    messages: { 10: [message(1, "One")] },
    archive: () => {
      throw { code: "no_archive" };
    },
  });
  render(<App client={client()} />);
  fireEvent.click(await screen.findByText("One"));
  for (let i = 0; i < 2; i++) {
    fireEvent.keyDown(window, { key: "e" });
    await screen.findByText(/^Action failed: /);
    const dismiss = within(noticeArea()).getByRole("button", { name: "Dismiss" });
    dismiss.focus();
    fireEvent.click(dismiss);
    expect(screen.queryByText(/^Action failed: /)).toBeNull();
    // It was the last one, so the keys work in the list again.
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("listbox")));
  }
});

/** What was told about how long messages were seen, without the exact time. */
const shownTimes = (calls: Call[]) =>
  calls
    .filter(({ command }) => command === "action_shown")
    .map(({ args }) => args as { id: number; milliseconds: number; isNext: boolean; wasUnread: boolean });

test("how long the user has seen a message is told once, and only while they could", async () => {
  const unread = { seen: false };
  const calls = serve({
    messages: {
      10: [message(1, "One", unread), message(2, "Two", unread), message(3, "Three"), message(4, "Four")],
    },
  });
  render(<App client={client()} />);
  await messageOptions();
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "performance"],
  });
  const hasFocus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const next = async (text: string) => {
    fireEvent.keyDown(window, { key: "j" });
    await untilThen(() => expect(screen.getByText(text)).toBeTruthy());
  };
  await next("Text of 1");
  pass(READ_DELAY_MS / 2);
  await next("Text of 2");
  expect(shownTimes(calls)).toEqual([]);
  pass(3000);
  // Now they look at another window.
  hasFocus.mockReturnValue(false);
  pass(20_000);
  await next("Text of 3");
  const [two] = shownTimes(calls);
  expect(two).toMatchObject({ id: 2, isNext: false, wasUnread: true });
  expect(two?.milliseconds).toBeGreaterThan(2500);
  expect(two?.milliseconds).toBeLessThan(3600);

  // Reading for long is told before it ends, because the program may end first.
  hasFocus.mockReturnValue(true);
  pass(LOOK_MS + 1000);
  expect(shownTimes(calls)).toHaveLength(2);
  pass(60_000);
  await next("Text of 4");
  expect(shownTimes(calls)).toHaveLength(2);
  expect(shownTimes(calls)[1]).toMatchObject({ id: 3, isNext: false, wasUnread: false });
  expect(shownTimes(calls)[1]?.milliseconds).toBeGreaterThanOrEqual(LOOK_MS);
  hasFocus.mockRestore();
});

test("a message that is only shown because the one before was deleted is told as such", async () => {
  const unread = { seen: false };
  const calls = serve({
    messages: {
      10: [message(1, "One", unread), message(2, "Two", unread), message(3, "Three", unread)],
    },
  });
  render(<App client={client()} />);
  await messageOptions();
  stopClock();
  const hasFocus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const clock = vi.spyOn(performance, "now");
  let now = 0;
  clock.mockImplementation(() => now);
  const wait = (ms: number) => {
    now += ms;
    pass(ms);
  };
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Text of 1")).toBeTruthy());
  wait(1500);
  fireEvent.keyDown(window, { key: "Delete" });
  await untilThen(() => expect(screen.getByText("Text of 2")).toBeTruthy());
  wait(1500);
  // The user chooses this one.
  fireEvent.keyDown(window, { key: "j" });
  await untilThen(() => expect(screen.getByText("Text of 3")).toBeTruthy());
  wait(1500);
  fireEvent.keyDown(window, { key: "k" });
  await untilThen(() => expect(shownTimes(calls)).toHaveLength(3));
  expect(shownTimes(calls).map(({ id, isNext }) => [id, isNext])).toEqual([
    [1, false],
    [2, true],
    [3, false],
  ]);
  hasFocus.mockRestore();
  clock.mockRestore();
});
