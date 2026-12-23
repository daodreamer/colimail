// What a search found, in the middle pane.
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { SearchX } from "lucide-react";
import { useCallback, useMemo, useState, type Ref } from "react";

import { querySearch } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";
import { useFoundRows } from "@/search";

import { Empty } from "./Empty";
import type { AccountLabel } from "./ListRow";
import { MessageList, type ListHandle, type ListState, type MarkRows } from "./MessageList";

type ListProps = {
  accountLabels?: ReadonlyMap<number, AccountLabel>;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  onEdit: (messageId: number) => void;
};

export function SearchResults({
  query,
  accounts,
  accountId,
  onAccountId,
  onClear,
  hidden,
  ...list
}: {
  query: string;
  accounts: readonly AccountView[];
  /** Only in this account. */
  accountId: number | null;
  onAccountId: (id: number | null) => void;
  /** Ends the search. */
  onClear: () => void;
  /** Messages that were deleted here. They still exist, in the trash, but the user is done. */
  hidden: ReadonlySet<number>;
} & ListProps) {
  const { t, locale } = useI18n();
  const search = JSON.stringify([query, accountId]);
  const found = useQuery({
    queryKey: keys.search(query, accountId),
    queryFn: async () => ({ search, ...(await querySearch(query, accountId)) }),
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
  const isSearching = data === undefined || found.isPlaceholderData;
  const count = ids.length.toLocaleString(locale);
  const isEmpty = !isSearching && ids.length === 0 && !found.isError;
  return (
    <>
      <div className="space-y-1 px-4 pb-2 text-xs text-muted-foreground">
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
        {!isEmpty && !found.isError && <p>{t("search.scope")}</p>}
      </div>
      {data && (
        <Found key={data.search} search={data.search} ids={ids} onClear={onClear} {...list} />
      )}
    </>
  );
}

/** Starts at the top, with nothing chosen, for every search. */
function Found({
  search,
  ids,
  onClear,
  ...list
}: { search: string; ids: readonly number[]; onClear: () => void } & ListProps) {
  const { t } = useI18n();
  const [pages, setPages] = useState<readonly number[]>([0]);
  const data = useFoundRows(search, ids, pages);
  const readIds = useCallback(
    async (offset: number, limit: number) => ids.slice(offset, offset + limit),
    [ids],
  );
  return (
    <MessageList
      data={data}
      conversations={false}
      onShowPages={setPages}
      readIds={readIds}
      empty={
        <Empty icon={SearchX}>
          <p className="text-foreground">{t("search.empty")}</p>
          <p className="text-xs">{t("search.scope")}</p>
          <Button variant="outline" onClick={onClear}>
            {t("search.clear")}
          </Button>
        </Empty>
      }
      {...list}
    />
  );
}
