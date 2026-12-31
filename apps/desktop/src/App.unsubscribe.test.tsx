// Leaving mailing lists from the message that is read.
import { emit } from "@tauri-apps/api/event";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test } from "vitest";

import { App } from "./App";
import type { Opened } from "./bindings/Opened";
import type { UnsubscribeState } from "./bindings/UnsubscribeState";
import type { UnsubscribeWay } from "./bindings/UnsubscribeWay";
import { MAIL_EVENT } from "./queries";
import { account, client, folder, message, messageOptions, serve } from "./test-app";

const SITE = "list.garden.example";
const PAGE = `https://${SITE}/leave?id=1`;
const MAIL = "mailto:leave@garden.example?subject=bye";
/** December 31, 2026, at noon in any time zone that people live in. */
const DAY = Date.UTC(2026, 11, 31, 12) / 1000;

/** Two messages of a mailing list, 1 and 2, and message 3 that is not of any. */
async function start(way: UnsubscribeWay, first: UnsubscribeState = { kind: "ready" }) {
  const list = { state: first, fails: null as string | null };
  const isMail = way === "mail";
  const link = isMail
    ? { address: MAIL, target: "leave@garden.example", isMail }
    : { address: PAGE, target: SITE, isMail };
  const calls = serve({
    // The second one, so that it is not the account by default.
    accounts: [account("up_to_date"), account("up_to_date", null, 2)],
    folders: [folder(20, "INBOX", { role: "inbox", accountId: 2 })],
    messages: {
      20: [1, 2, 3].map((id) =>
        message(id, `Mail ${id}`, {
          accountId: 2,
          from: [{ name: "Garden Letter", email: "news@garden.example" }],
        }),
      ),
    },
    opened: (id): Opened => ({
      kind: "ready",
      text: `Text of ${id}`,
      hasHtml: false,
      remotePictures: { kind: "none" },
      attachments: [],
      recipients: { to: [], cc: [], bcc: [] },
      ...(id !== 3 && { unsubscribe: { way, link, state: list.state } }),
    }),
    unsubscribe: () => {
      if (list.fails) {
        throw { code: list.fails };
      }
      list.state = { kind: "sending" };
    },
  });
  render(<App client={client()} />);
  await messageOptions();
  await read(1);
  return {
    calls,
    list,
    sent: () => calls.filter(({ command }) => command === "action_unsubscribe").map(({ args }) => args),
    /** What Rust does when the server has answered, or not. */
    end: async (state: UnsubscribeState, messageId = 1) => {
      list.state = state;
      await act(() => emit(MAIL_EVENT, { kind: "unsubscribe_ended", messageId }));
    },
  };
}

async function read(id: number) {
  const rows = await messageOptions();
  fireEvent.click(rows.find((row) => row.textContent?.includes(`Mail ${id}`)) as HTMLElement);
  await screen.findByText(`Text of ${id}`);
}

const card = () => within(screen.getByRole("article"));
const button = (name: string) => card().queryByRole("button", { name });
const leave = () => fireEvent.click(button("Unsubscribe") as HTMLElement);
const status = () => card().queryByRole("status")?.textContent;
const confirm = () =>
  fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Unsubscribe" }));
const noDialog = () => waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());

test("a request is only sent after a question that says who gets it", async () => {
  const { sent, end } = await start("one_click");
  leave();
  const dialog = screen.getByRole("dialog", { name: "Unsubscribe from “Garden Letter”?" });
  expect(dialog.textContent).toContain(SITE);
  // Enter does no harm.
  const cancel = within(dialog).getByRole("button", { name: "Cancel" });
  expect(document.activeElement).toBe(cancel);
  fireEvent.click(cancel);
  await noDialog();
  expect(sent()).toEqual([]);

  leave();
  confirm();
  await noDialog();
  const sending = await waitFor(() => card().getByRole("button", { name: "Requesting…" }));
  expect(status()).toBe("Requesting…");
  expect(sending.getAttribute("aria-disabled")).toBe("true");
  sending.focus();
  fireEvent.click(sending);
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(sent()).toEqual([{ messageId: 1 }]);

  await end({ kind: "requested", at: DAY, again: false });
  await waitFor(() => expect(status()).toBe("Unsubscribe requested: December 31, 2026"));
  expect(button("Unsubscribe")).toBeNull();
  // The button that had the focus is gone.
  expect(document.activeElement).toBe(screen.getByRole("article"));
});

test("what comes of it is said at the messages of that list, wherever the user is", async () => {
  const { end } = await start("one_click");
  leave();
  confirm();
  await noDialog();
  await read(3);
  expect(status()).toBeUndefined();
  expect(button("Unsubscribe")).toBeNull();
  await end({ kind: "failed", error: { code: "unsubscribe_unreachable" } });
  expect(status()).toBeUndefined();
  await read(1);
  const text = "Unsubscribe failed: Cannot reach unsubscribe server";
  await waitFor(() => expect(status()).toBe(text));
});

test("a failed request can be sent again, or its address opened in the browser", async () => {
  const { sent, calls } = await start("one_click", {
    kind: "failed",
    error: { code: "unsubscribe_refused" },
  });
  expect(status()).toBe("Unsubscribe failed: Request refused by unsubscribe server");
  expect(button("Unsubscribe")).toBeNull();
  fireEvent.click(button("Open in browser") as HTMLElement);
  const link = screen.getByRole("dialog", { name: "Open link?" });
  expect(link.textContent).toContain(PAGE);
  fireEvent.click(within(link).getByRole("button", { name: "Open" }));
  await noDialog();
  const opened = calls.filter(({ command }) => command === "action_open_link");
  expect(opened.map(({ args }) => args)).toEqual([{ address: PAGE }]);
  expect(sent()).toEqual([]);

  const retry = button("Retry") as HTMLElement;
  retry.focus();
  fireEvent.click(retry);
  confirm();
  await noDialog();
  expect(sent()).toEqual([{ messageId: 1 }]);
  await waitFor(() => expect(status()).toBe("Requesting…"));
  // The button that had the focus is gone.
  await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("article")));
});

test("mail that came after a request offers another one", async () => {
  const { sent } = await start("one_click", { kind: "requested", at: DAY, again: true });
  expect(status()).toBe(
    "Unsubscribe requested on December 31, 2026, more mail received since",
  );
  fireEvent.click(button("Unsubscribe again") as HTMLElement);
  confirm();
  await noDialog();
  expect(sent()).toEqual([{ messageId: 1 }]);
});

test("the question stays and says why if nothing could be sent", async () => {
  const { list, sent } = await start("one_click");
  list.fails = "unsubscribe_unavailable";
  leave();
  confirm();
  const alert = await within(screen.getByRole("dialog")).findByRole("alert");
  expect(alert.textContent).toBe("Message cannot be unsubscribed from");
  list.fails = null;
  await waitFor(() => confirm());
  await noDialog();
  expect(sent().length).toBe(2);
});

test("a list that wants a message gets one that the user has to send", async () => {
  const { calls, sent } = await start("mail");
  leave();
  expect(screen.queryByRole("dialog")).toBeNull();
  // From the account that gets the mail.
  await waitFor(() =>
    expect(calls).toContainEqual({
      command: "action_compose_link",
      args: { address: MAIL, accountId: 2 },
    }),
  );
  expect(sent()).toEqual([]);
});

test("a list with a page is left in the browser, after the usual question", async () => {
  const { calls, sent } = await start("page");
  leave();
  const link = screen.getByRole("dialog", { name: "Open link?" });
  expect(link.textContent).toContain(PAGE);
  expect(calls.some(({ command }) => command === "action_open_link")).toBe(false);
  fireEvent.click(within(link).getByRole("button", { name: "Open" }));
  await noDialog();
  expect(calls).toContainEqual({ command: "action_open_link", args: { address: PAGE } });
  expect(sent()).toEqual([]);
});
