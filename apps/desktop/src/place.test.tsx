import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, expect, test, vi } from "vitest";

import type { AccountView } from "./bindings/AccountView";
import type { FolderView } from "./bindings/FolderView";
import type { Place } from "./folders";
import { usePlace, validPlace } from "./place";
import { keys } from "./queries";

afterEach(() => {
  cleanup();
  clearMocks();
});

const folder = (id: number, accountId: number, change: Partial<FolderView> = {}): FolderView => ({
  id,
  accountId,
  name: `F${id}`,
  path: [`F${id}`],
  role: null,
  selectable: true,
  canChange: true,
  canContain: true,
  unread: 0,
  ...change,
});
const at = (item: FolderView): Place => ({ kind: "folder", folder: item });
const inbox = (accountId: number) => folder(accountId * 10, accountId, { role: "inbox" });
const work = (accountId: number) => folder(accountId * 10 + 1, accountId);

test("something is always open if there is anything, and what is open stays if it can", () => {
  const lists: Record<number, FolderView[]> = { 1: [work(1), inbox(1)], 2: [inbox(2), work(2)] };
  const valid = (place: Place | null, ...ids: number[]) =>
    validPlace(place, ids.map((id) => ({ id })), (id) => lists[id], "en");
  const inboxes: Place = { kind: "inboxes" };
  expect(valid(null)).toBeNull();
  expect(valid(null, 1)).toEqual(at(inbox(1)));
  expect(valid(null, 1, 2)).toEqual(inboxes);
  expect(valid(inboxes, 1, 2)).toBe(inboxes);
  // Only one account is left, or none.
  expect(valid(inboxes, 2)).toEqual(at(inbox(2)));
  expect(valid(at(work(2)), 1)).toEqual(at(inbox(1)));
  expect(valid(at(work(2)))).toBeNull();

  const open = at(work(2));
  expect(valid(open, 1, 2)).toBe(open);
  // Its folders are not read yet.
  expect(valid(at(work(3)), 1, 3)).toEqual(at(work(3)));
  expect(valid(null, 3)).toBeNull();
  // It is gone, or cannot be opened anymore.
  lists[2] = [inbox(2)];
  expect(valid(open, 1, 2)).toEqual(at(inbox(2)));
  lists[2] = [inbox(2), { ...work(2), selectable: false }];
  expect(valid(open, 1, 2)).toEqual(at(inbox(2)));
});

test("an inbox opens without a folder pane, and another one when a folder is gone", async () => {
  let list = [inbox(1), work(1)];
  mockIPC((command) => (command === "query_folders" ? list : null));
  const client = new QueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  const account = { id: 1, email: "a@example.com" } as AccountView;
  const onOpen = vi.fn();
  const { result, rerender } = renderHook(({ accounts }) => usePlace(accounts, onOpen), {
    wrapper,
    initialProps: { accounts: undefined as AccountView[] | undefined },
  });
  expect(result.current.place).toBeNull();
  rerender({ accounts: [account] });
  await waitFor(() => expect(result.current.place).toEqual(at(inbox(1))));
  expect(onOpen).toHaveBeenCalledTimes(1);
  act(() => result.current.open(at(work(1))));
  expect(result.current.place).toEqual(at(work(1)));
  expect(onOpen).toHaveBeenCalledTimes(2);

  list = [inbox(1)];
  await act(() => client.invalidateQueries({ queryKey: keys.folders(1) }));
  await waitFor(() => expect(result.current.place).toEqual(at(inbox(1))));
  rerender({ accounts: [] });
  expect(result.current.place).toBeNull();
});
