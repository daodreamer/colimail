// What is open in the folder pane. It does not depend on what of that pane is shown.
import { useQueries } from "@tanstack/react-query";
import { useCallback, useEffect, useState } from "react";

import { queryFolders } from "./api";
import type { AccountView } from "./bindings/AccountView";
import type { FolderView } from "./bindings/FolderView";
import { firstFolder, folderTree, type Place } from "./folders";
import { useI18n } from "./i18n";
import { keys } from "./queries";

/**
 * What should be open if `place` was: the same object if that is still possible. Otherwise, or if
 * nothing was open, it is an inbox. `foldersOf` returns nothing for folders that are not read yet.
 */
export function validPlace(
  place: Place | null,
  accounts: readonly { id: number }[],
  foldersOf: (accountId: number) => readonly FolderView[] | undefined,
  locale: string,
): Place | null {
  const first = (accountId: number): Place | null => {
    const folder = firstFolder(folderTree(foldersOf(accountId) ?? [], locale));
    return folder ? { kind: "folder", folder } : null;
  };
  if (place?.kind === "folder" && accounts.some(({ id }) => id === place.folder.accountId)) {
    const { id, accountId } = place.folder;
    const folders = foldersOf(accountId);
    const isGone = folders && !folders.some((folder) => folder.id === id && folder.selectable);
    return (isGone && first(accountId)) || place;
  }
  if (accounts.length > 1) {
    return place?.kind === "inboxes" ? place : { kind: "inboxes" };
  }
  return accounts[0] ? first(accounts[0].id) : null;
}

/** The inboxes of all accounts that are read already. */
export function useInboxes(accounts: readonly { id: number }[]): FolderView[] {
  // The same queries as those of the folder pane.
  const folders = useQueries({
    queries: accounts.map(({ id }) => ({
      queryKey: keys.folders(id),
      queryFn: () => queryFolders(id),
    })),
  });
  return folders.flatMap(({ data }) => data ?? []).filter(({ role }) => role === "inbox");
}

/**
 * The place that is open, and the one that opens by itself, `home`. An inbox opens by itself, also when what was open is gone. `onOpen` is
 * called whenever something else opens.
 */
export function usePlace(accounts: readonly AccountView[] | undefined, onOpen: () => void) {
  const { locale } = useI18n();
  const [chosen, setChosen] = useState<Place | null>(null);
  const open = useCallback(
    (next: Place) => {
      setChosen(next);
      onOpen();
    },
    [onOpen],
  );
  // The same queries as those of the folder pane.
  const lists = useQueries({
    queries: (accounts ?? []).map(({ id }) => ({
      queryKey: keys.folders(id),
      queryFn: () => queryFolders(id),
    })),
  });
  const foldersOf = (id: number) =>
    lists[accounts?.findIndex((account) => account.id === id) ?? -1]?.data;
  const place = accounts ? validPlace(chosen, accounts, foldersOf, locale) : chosen;
  const home = accounts ? validPlace(null, accounts, foldersOf, locale) : null;
  // Every time, because it only does something until both are the same.
  useEffect(() => {
    if (place === chosen) {
      return;
    }
    if (place) {
      open(place);
    } else {
      setChosen(null);
    }
  });
  return { place, home, open };
}
