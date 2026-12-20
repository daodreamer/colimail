import { QueryClient } from "@tanstack/react-query";
import { expect, test } from "vitest";

import { applyEvent, keys } from "./queries";

function filled(): QueryClient {
  const client = new QueryClient();
  for (const key of [
    keys.accounts,
    keys.folders(1),
    keys.messages(10),
    keys.messages(11),
    keys.search("x", null),
    keys.message(100),
    keys.message(101),
  ]) {
    client.setQueryData(key, "data");
  }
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
    '["folders",1]',
    '["message",100]',
    '["messages",10]',
    '["search","x",null]',
  ]);
});

test("too many changes refresh every message", () => {
  const client = filled();
  applyEvent(client, { kind: "changed", accounts: [1], folders: [], messages: null });
  expect(stale(client)).toEqual([
    '["accounts"]',
    '["message",100]',
    '["message",101]',
    '["search","x",null]',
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

test("forgets every download error when too much changed to list", () => {
  const client = filled();
  applyEvent(client, { kind: "download_failed", messageId: 100, error: { code: "server_error" } });
  applyEvent(client, { kind: "changed", accounts: [], folders: [], messages: null });
  expect(client.getQueryData(keys.downloadError(100))).toBeNull();
});
