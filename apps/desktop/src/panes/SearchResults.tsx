// What a search found, in the middle pane.
import { keepPreviousData, useQueries, useQuery } from "@tanstack/react-query";
import { SearchX } from "lucide-react";
import { useCallback, useMemo, useState, type Ref } from "react";

import { queryFolders, queryMissing, queryRows, querySearch } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { MessageRow } from "@/bindings/MessageRow";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { folderNames, mostTelling, type NamedFolder } from "@/folders";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { firstPages, useStart, type Lookup, type Remembered } from "@/list-memory";
import { useVersion } from "@/message-rows";
import { keys } from "@/queries";
import { searchName, useFoundRows } from "@/search";

import { Empty } from "./Empty";
import type { AccountLabel } from "./ListRow";
import {
  MessageList,
  type ListHandle,
  type ListState,
  type MarkRows,
  type RowCommands,
} from "./MessageList";

type ListProps = {
  accountLabels?: ReadonlyMap<number, AccountLabel>;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  onEdit: (messageId: number) => void;
  /** Whether a message is shown together with its conversation. */
  readsConversations: boolean;
} & RowCommands &
  Remembered;

export function SearchResults({
  query,
  text,
  accounts,
  accountId,
  onAccountId,
  onClear,
  hidden,
  ...list
}: {
  query: string;
  /** What is in the search box, which `query` follows. */
  text: string;
  accounts: readonly AccountView[];
  /** Only in this account. */
  accountId: number | null;
  onAccountId: (id: number | null) => void;
  /** Ends the search. */
  onClear: () => void;
  /** Messages that were deleted here. They still exist in the trash, but the user is done. */
  hidden: ReadonlySet<number>;
} & ListProps) {
  const { t, locale } = useI18n();
  const search = searchName(query, accountId);
  const found = useQuery({
    queryKey: keys.search(query, accountId),
    queryFn: async () => ({ search, query, ...(await querySearch(query, accountId)) }),
    staleTime: Infinity,
    // Every pause while typing leaves one behind.
    gcTime: 10_000,
    // The last results stay until the next ones are here.
    placeholderData: keepPreviousData,
  });
  const data = found.data;
  const ids = useMemo(
    () => (hidden.size > 0 ? data?.ids.filter((id) => !hidden.has(id)) : data?.ids) ?? [],
    [data?.ids, hidden],
  );
  // The same queries as those of the folder pane, so a new name shows without reading the rows
  // again.
  const folders = useQueries({
    queries: accounts.map(({ id }) => ({
      queryKey: keys.folders(id),
      queryFn: () => queryFolders(id),
    })),
    combine: (lists) => lists.map((list) => list.data ?? []),
  });
  const names = useMemo(
    () => new Map(folders.flatMap((list) => [...folderNames(list, locale, t)])),
    [folders, locale, t],
  );
  const folderOf = useCallback(
    (row: MessageRow) => {
      const telling = mostTelling(row.folders, names);
      const name = t("promotions.name");
      return telling?.folder.role === "inbox" && row.isPromotion
        ? { ...telling, name, label: name }
        : telling;
    },
    [names, t],
  );
  const isSearching = data === undefined || found.isPlaceholderData;
  const count = ids.length.toLocaleString(locale);
  const isEmpty = !isSearching && ids.length === 0 && !found.isError;
  return (
    <>
      <div className="px-4 pb-2 text-xs text-muted-foreground">
        <div className="flex min-h-7.5 items-center gap-2">
          {found.isError ? (
            <p role="alert" className="min-w-0 flex-1 text-destructive">
              {t("search.failed")}
            </p>
          ) : (
            <p role="status" className="min-w-0 flex-1">
              {/* The middle of the list says that there is nothing. This is what is read aloud. */}
              <span className={cn(isEmpty && "sr-only")}>
                {isSearching
                  ? t("search.running")
                  : t(data.hasMore ? "search.newest" : "search.count", { count })}
              </span>
            </p>
          )}
          {accounts.length > 1 && (
            <Select
              size="sm"
              aria-label={t("search.account")}
              className="-mr-1.5 max-w-3/5 shrink-0"
              value={accountId ?? ""}
              onChange={(event) =>
                onAccountId(event.target.value === "" ? null : Number(event.target.value))
              }
            >
              <option value="">{t("search.allAccounts")}</option>
              {accounts.map((account) => (
                <option key={account.id} value={account.id}>
                  {account.email}
                </option>
              ))}
            </Select>
          )}
        </div>
      </div>
      {data && (
        <Found
          key={data.search}
          search={data.search}
          query={data.query}
          // The last results are still here while the user types something else.
          showsMatches={data.query === text.trim()}
          ids={ids}
          onClear={onClear}
          folderOf={folderOf}
          {...list}
        />
      )}
    </>
  );
}

/** Results stay chosen as long as they are in any folder. */
const findMissing = (ids: number[]) => queryMissing(null, false, ids);

/** Starts at the top, with nothing chosen, for every search, or where that was left. */
function Found({
  search,
  query,
  ids,
  onClear,
  readsConversations,
  memory,
  isGoing,
  onChange,
  ...list
}: {
  search: string;
  query: string;
  ids: readonly number[];
  onClear: () => void;
  showsMatches: boolean;
  folderOf: (row: MessageRow) => NamedFolder | undefined;
} & ListProps) {
  const { t } = useI18n();
  const [place] = useState(() => memory.get(search));
  const report = useCallback((state: ListState) => onChange({ ...state, query }), [onChange, query]);
  const [pages, setPages] = useState(() => firstPages(place));
  const paged = useFoundRows(search, query, ids, pages);
  const readIds = useCallback(
    async (offset: number, limit: number) => ids.slice(offset, offset + limit),
    [ids],
  );
  const version = useVersion(keys.searchVersion(search));
  const lookup = useMemo<Lookup>(
    () => ({
      find: async (messageId) => {
        const index = ids.indexOf(messageId);
        return index === -1 ? null : index;
      },
      rowAt: async (index) => (await queryRows(ids.slice(index, index + 1), query))[0],
    }),
    [ids, query],
  );
  const { data, start, showPages } = useStart({
    place,
    paged,
    onShowPages: setPages,
    lookup,
    conversations: false,
    readsConversations,
    isGoing,
  });
  return (
    <MessageList
      onChange={report}
      start={start}
      onLeave={(view) => memory.keep(search, view)}
      data={data}
      conversations={false}
      onShowPages={showPages}
      readIds={readIds}
      version={version}
      findMissing={findMissing}
      isGoing={isGoing}
      leaving={memory.leaving(search)}
      empty={
        <Empty icon={SearchX}>
          <p className="text-foreground">{t("search.empty")}</p>
          <Button variant="outline" onClick={onClear}>
            {t("search.clear")}
          </Button>
        </Empty>
      }
      {...list}
    />
  );
}
