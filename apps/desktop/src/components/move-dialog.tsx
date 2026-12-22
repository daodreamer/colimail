// Asks for the folder to move messages to.
import { useQuery } from "@tanstack/react-query";
import { useId, useMemo, useState, type KeyboardEvent } from "react";

import { queryFolders } from "@/api";
import type { FolderView } from "@/bindings/FolderView";
import { Button } from "@/components/ui/button";
import { folderTree, type FolderNode } from "@/folders";
import { useI18n, type Translate } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";

import { Dialog } from "./dialog";

type Choice = { folder: FolderView; label: string };

export function MoveDialog({
  accountId,
  currentId,
  onChoose,
  onClose,
}: {
  /** The account of the messages, or `undefined` if there are several. */
  accountId: number | undefined;
  /** The folder that they are in, which is not offered. */
  currentId: number | undefined;
  onChoose: (folderId: number) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  return (
    <Dialog title={t("move.title")} onClose={onClose}>
      {(close) =>
        accountId === undefined ? (
          <>
            <p>{t("move.severalAccounts")}</p>
            <div className="mt-4 flex justify-end">
              <Button variant="outline" onClick={close}>
                {t("move.close")}
              </Button>
            </div>
          </>
        ) : (
          <Picker
            accountId={accountId}
            currentId={currentId}
            onChoose={(id) => {
              onChoose(id);
              close();
            }}
          />
        )
      }
    </Dialog>
  );
}

function Picker({
  accountId,
  currentId,
  onChoose,
}: {
  accountId: number;
  currentId: number | undefined;
  onChoose: (folderId: number) => void;
}) {
  const { t, locale } = useI18n();
  const listId = useId();
  const [filter, setFilter] = useState("");
  const [active, setActive] = useState(0);
  const folders = useQuery({
    queryKey: keys.folders(accountId),
    queryFn: () => queryFolders(accountId),
  });
  const all = useMemo(
    () => choices(folderTree(folders.data ?? [], locale), t).filter((c) => c.folder.id !== currentId),
    [folders.data, locale, t, currentId],
  );
  const wanted = filter.trim().toLocaleLowerCase(locale);
  const shown = all.filter(({ label }) => label.toLocaleLowerCase(locale).includes(wanted));
  const index = Math.min(active, shown.length - 1);

  const onKeyDown = (event: KeyboardEvent) => {
    // The input method uses the same keys to choose characters.
    if (event.nativeEvent.isComposing) {
      return;
    }
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    const chosen = shown[index];
    if (step !== undefined) {
      event.preventDefault();
      const next = Math.min(Math.max(index + step, 0), shown.length - 1);
      setActive(next);
      document.getElementById(`${listId}-${next}`)?.scrollIntoView?.({ block: "nearest" });
    } else if (event.key === "Enter" && chosen) {
      event.preventDefault();
      onChoose(chosen.folder.id);
    }
  };
  return (
    <>
      <input
        type="text"
        role="combobox"
        autoFocus
        aria-label={t("move.filter")}
        aria-expanded
        aria-controls={listId}
        aria-activedescendant={shown.length > 0 ? `${listId}-${index}` : undefined}
        placeholder={t("move.filter")}
        className="h-8 w-full rounded-md border bg-background px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring"
        value={filter}
        onChange={(event) => {
          setFilter(event.target.value);
          setActive(0);
        }}
        onKeyDown={onKeyDown}
      />
      <ul
        id={listId}
        role="listbox"
        aria-label={t("move.title")}
        className="relative mt-2 h-64 overflow-y-auto"
      >
        {shown.map(({ folder, label }, position) => (
          <li
            key={folder.id}
            id={`${listId}-${position}`}
            role="option"
            aria-selected={position === index}
            title={folder.name}
            className={cn(
              "cursor-default truncate rounded-md px-2 py-1",
              position === index ? "bg-selected" : "hover:bg-accent",
            )}
            onClick={() => onChoose(folder.id)}
          >
            {label}
          </li>
        ))}
      </ul>
      {folders.isError && (
        <p role="alert" className="text-destructive">
          {t("folders.loadFailed")}
        </p>
      )}
      {folders.data && shown.length === 0 && (
        <p className="text-muted-foreground">{t("move.none")}</p>
      )}
    </>
  );
}

/** The folders in the order of the folder pane, with their whole names. */
function choices(nodes: readonly FolderNode[], t: Translate, above = ""): Choice[] {
  return nodes.flatMap((node) => {
    const name = node.folder?.role ? t(`role.${node.folder.role}`) : node.name;
    const label = `${above}${name}`;
    const own = node.folder?.selectable ? [{ folder: node.folder, label }] : [];
    return [...own, ...choices(node.children, t, `${label} / `)];
  });
}
