// What a search found, in the middle pane.
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useCallback, useMemo, useState, type Ref } from "react";

import { querySearch } from "@/api";
import { useI18n } from "@/i18n";
import { keys } from "@/queries";
import { useFoundRows } from "@/search";

import { MessageList, type ListHandle, type ListState, type MarkRows } from "./MessageList";

type ListProps = {
  accountNames?: ReadonlyMap<number, string>;
  handle?: Ref<ListHandle>;
  onChange: (state: ListState) => void;
  onMark: MarkRows;
  onEdit: (messageId: number) => void;
};

export function SearchResults({
  query,
  accountId,
  hidden,
  ...list
}: {
  query: string;
  accountId: number | null;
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
  return (
    <>
      {found.isError ? (
        <p role="alert" className="border-b px-3 py-1.5 text-xs text-destructive">
          {t("search.failed")}
        </p>
      ) : (
        <div className="border-b px-3 py-1.5 text-xs text-muted-foreground">
          <p role="status">
            {isSearching
              ? t("search.running")
              : t(data.hasMore ? "search.newest" : "search.count", { count })}
          </p>
          <p>{t("search.scope")}</p>
        </div>
      )}
      {data && <Found key={data.search} search={data.search} ids={ids} {...list} />}
    </>
  );
}

/** Starts at the top, with nothing chosen, for every search. */
function Found({
  search,
  ids,
  ...list
}: { search: string; ids: readonly number[] } & ListProps) {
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
      emptyText={t("search.empty")}
      {...list}
    />
  );
}
