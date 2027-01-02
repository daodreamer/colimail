// What is open in the folder pane, whether the pane is shown or not.
import { useQueries, useQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useState } from "react";

import { queryFolderDestinations, queryFolders, queryPreferences, queryPromotions } from "./api";
import type { AccountView } from "./bindings/AccountView";
import type { FolderView } from "./bindings/FolderView";
import { firstFolder, folderTree, type Place } from "./folders";
import { useI18n } from "./i18n";
import { keys } from "./queries";

/** How messages leave their folder. */
export type Removal =
  | "archive"
  | "move"
  | "junk"
  | "not_junk"
  | "delete"
  /** To the promotions, or from there to the inbox. */
  | "promotion"
  | "not_promotion";

/**
 * What should be open if `place` was: the same object if that is still possible, or else an
 * inbox. `foldersOf` returns nothing for folders that are not read yet.
 */
export function validPlace(
  place: Place | null,
  accounts: readonly { id: number }[],
  foldersOf: (accountId: number) => readonly FolderView[] | undefined,
  locale: string,
  /** Not if promotions are in the inbox like everything else. */
  hasPromotions = true,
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
  if (place?.kind === "promotions" && accounts.length > 0 && hasPromotions) {
    return place;
  }
  if (place?.kind === "scheduled" && accounts.length > 0) {
    return place;
  }
  if (accounts.length > 1) {
    return place?.kind === "inboxes" ? place : { kind: "inboxes" };
  }
  return accounts[0] ? first(accounts[0].id) : null;
}

/**
 * Whether messages leave the list that shows them when they are moved. `from` is what the list
 * shows, or `null` for search results, and `to` the target folder. The engine decides what
 * really happens.
 */
export function leavesList(
  removal: Removal,
  from: Place | null,
  accounts: readonly { id: number; provider: AccountView["provider"] }[],
  to?: Pick<FolderView, "role">,
): boolean {
  if (removal === "delete" || removal === "junk" || removal === "not_junk") {
    // The results hide them as well, because the user is done with them.
    return true;
  }
  if (from === null || from.kind === "scheduled") {
    return false;
  }
  if (from.kind === "promotions" || removal === "promotion" || removal === "not_promotion") {
    return true;
  }
  if (from.kind === "inboxes") {
    return removal === "archive" || to?.role !== "inbox";
  }
  const { role, accountId } = from.folder;
  const isGmail = accounts.find(({ id }) => id === accountId)?.provider === "gmail";
  if (removal === "archive") {
    // At Gmail, archiving only takes messages out of the inbox.
    return isGmail ? role === "inbox" : role !== "archive";
  }
  // These two are no labels, so moving a message replaces another one.
  return !(isGmail && (role === "all" || role === "flagged"));
}

/**
 * Whether archiving can do anything with messages in `from`, or in search results if that is
 * `null`. Not in the archive, nor at Gmail in the trash or the junk folder, where no label
 * could be removed.
 */
export function canArchive(
  from: Place | null,
  accounts: readonly { id: number; provider: AccountView["provider"] }[],
): boolean {
  if (from?.kind !== "folder") {
    return true;
  }
  const { role, accountId } = from.folder;
  const isGmail = accounts.find(({ id }) => id === accountId)?.provider === "gmail";
  return isGmail ? role !== "trash" && role !== "junk" : role !== "archive";
}

/** The folders of an account, as the folder pane shows them. */
export function useFolders(accountId: number | null) {
  return useQuery({
    queryKey: keys.folders(accountId ?? 0),
    queryFn: () => queryFolders(accountId ?? 0),
    enabled: accountId !== null,
  });
}

/**
 * Where a folder can be moved, which changes with the other folders. The dialog and dragging both
 * ask this.
 */
export function useFolderDestinations(folderId: number | null) {
  return useQuery({
    queryKey: keys.folderDestinations(folderId ?? 0),
    queryFn: () => queryFolderDestinations(folderId ?? 0),
    enabled: folderId !== null,
    gcTime: 0,
    staleTime: 0,
  });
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
 * Whether promotions are kept apart, `undefined` until that is known, and how many there are in all
 * accounts.
 */
export function usePromotions() {
  const { data } = useQuery({ queryKey: keys.preferences, queryFn: queryPreferences });
  const count = useQuery({ queryKey: keys.promotions, queryFn: queryPromotions }).data;
  const { messages = 0, unread = 0 } = (data?.sortPromotions && count) || {};
  return { areApart: data?.sortPromotions, messages, unread };
}

/**
 * The open place, and the one that opens by itself, `home`: an inbox, also when the open place
 * is gone. `onOpen` is called whenever something else opens.
 */
export function usePlace(accounts: readonly AccountView[] | undefined, onOpen: () => void) {
  const { locale } = useI18n();
  const { areApart } = usePromotions();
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
  const place = accounts ? validPlace(chosen, accounts, foldersOf, locale, areApart) : chosen;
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
