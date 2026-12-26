import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, renderHook } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";

import type { Mailbox } from "./bindings/Mailbox";
import { useMailboxRows } from "./message-rows";
import { keys } from "./queries";

afterEach(() => {
  cleanup();
  clearMocks();
});

const mailbox: Mailbox = { kind: "folder", id: 10 };

// When rows leave one after the other, the pages are not read again at the same moment.
test("the count does not go back when only a page is shown that was read earlier", () => {
  mockIPC(() => new Promise(() => {}));
  const client = new QueryClient();
  const read = (page: number, total: number, updatedAt: number) =>
    client.setQueryData(
      keys.messagePage(mailbox, false, page),
      { offset: page * 100, rows: [], total },
      { updatedAt },
    );
  read(0, 102, 1000);
  read(1, 100, 2000);
  const { result, rerender } = renderHook(({ pages }) => useMailboxRows(mailbox, false, pages).rows, {
    initialProps: { pages: [0, 1] },
    wrapper: ({ children }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>,
  });
  expect(result.current.total).toBe(100);
  // With 100 rows, only the first page can be seen. It must not bring back the second one.
  rerender({ pages: [0] });
  expect(result.current.total).toBe(100);
  rerender({ pages: [0, 1] });
  expect(result.current.total).toBe(100);
  // What is read later counts, whether it is more or less.
  read(0, 103, 3000);
  rerender({ pages: [0] });
  expect(result.current.total).toBe(103);
});
