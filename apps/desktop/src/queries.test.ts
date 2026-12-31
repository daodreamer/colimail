import { QueryClient } from "@tanstack/react-query";
import { expect, test, vi } from "vitest";

import { applyEvent, keys, SEARCH_AGAIN_MS } from "./queries";

function filled(): QueryClient {
  const client = new QueryClient();
  for (const key of [
    keys.accounts,
    keys.messages({ kind: "folder", id: 10 }),
    keys.messages({ kind: "folder", id: 11 }),
    keys.messages({ kind: "inboxes" }),
    keys.messagePage({ kind: "folder", id: 12 }, true, 0),
    keys.messagePage({ kind: "folder", id: 12 }, false, 0),
    keys.conversation(200),
    keys.search("x", null),
    keys.searchRows("x", 0),
    keys.message(100),
    keys.message(101),
  ]) {
    client.setQueryData(key, "data");
  }
  client.setQueryData(keys.folders(1), [
    { id: 10, role: null },
    { id: 11, role: "inbox" },
  ]);
  return client;
}

/** The queries that would be read again. */
function stale(client: QueryClient): string[] {
  const queries = client.getQueryCache().getAll();
  return queries
    .filter((query) => query.state.isInvalidated)
    .map((query) => JSON.stringify(query.queryKey))
    .sort();
}

test("only what changed is read again", () => {
  const client = filled();
  applyEvent(client, { kind: "changed", accounts: [], folders: [10], messages: [100] });
  expect(stale(client)).toEqual([
    '["conversation",200]',
    '["folders",1]',
    '["message",100]',
    '["messages",10]',
    // It counts messages in all folders.
    '["messages",12,"conversations",0]',
    '["search-rows","x",0]',
  ]);
});

test("the inboxes together are read again when one of them changes, or a new folder", () => {
  for (const [folder, expected] of [
    [10, false],
    [11, true],
    [12, true],
  ] as const) {
    const client = filled();
    applyEvent(client, { kind: "changed", accounts: [], folders: [folder], messages: [] });
    expect(stale(client).includes('["messages","inboxes"]')).toBe(expected);
  }
});

test("a sync does not search again for every change", () => {
  vi.useFakeTimers();
  try {
    const client = filled();
    const again = vi.spyOn(client, "invalidateQueries");
    const searches = () =>
      again.mock.calls.filter(([filters]) => filters?.queryKey?.[0] === "search").length;
    for (let time = 0; time < 2 * SEARCH_AGAIN_MS; time += 100) {
      applyEvent(client, { kind: "changed", accounts: [], folders: [], messages: [100] });
      vi.advanceTimersByTime(100);
    }
    expect(searches()).toBe(2);
    // The last change is never missed.
    applyEvent(client, { kind: "changed", accounts: [], folders: [], messages: [101] });
    vi.advanceTimersByTime(SEARCH_AGAIN_MS);
    expect(searches()).toBe(3);
    expect(stale(client)).toContain('["search","x",null]');
  } finally {
    vi.useRealTimers();
  }
});

test("too many changes refresh every message", () => {
  const client = filled();
  applyEvent(client, { kind: "changed", accounts: [1], folders: [], messages: null });
  expect(stale(client)).toEqual([
    '["accounts"]',
    '["conversation",200]',
    '["message",100]',
    '["message",101]',
    '["search-rows","x",0]',
  ]);
});

test("download failures are kept until the message changes", () => {
  const client = filled();
  const error = { code: "server_unreachable" };
  applyEvent(client, { kind: "download_failed", messageId: 100, error });
  expect(client.getQueryData(keys.downloadError(100))).toEqual(error);
  applyEvent(client, { kind: "changed", accounts: [], folders: [], messages: [100] });
  expect(client.getQueryData(keys.downloadError(100))).toBeNull();
  // Messages that never failed get no entry.
  expect(client.getQueryData(keys.downloadError(101))).toBeUndefined();
});

test("the end of a request to unsubscribe concerns every open message", () => {
  const client = filled();
  const [message, folders] = [keys.message(100), keys.folders(1)];
  client.setQueryData(message, {});
  client.setQueryData(folders, []);
  applyEvent(client, { kind: "unsubscribe_ended", messageId: 101 });
  expect(client.getQueryState(message)?.isInvalidated).toBe(true);
  expect(client.getQueryState(folders)?.isInvalidated).toBe(false);
});

test("forgets every download error when too much changed to list", () => {
  const client = filled();
  applyEvent(client, { kind: "download_failed", messageId: 100, error: { code: "server_error" } });
  applyEvent(client, { kind: "changed", accounts: [], folders: [], messages: null });
  expect(client.getQueryData(keys.downloadError(100))).toBeNull();
});
