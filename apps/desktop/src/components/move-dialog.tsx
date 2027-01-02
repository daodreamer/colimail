// Asks for the folder to move messages or a folder to.
import { useQuery } from "@tanstack/react-query";
import { useId, useMemo, useRef, useState, type KeyboardEvent } from "react";

import { queryFolders } from "@/api";
import { Button } from "@/components/ui/button";
import { TextInput } from "@/components/ui/input";
import type { FolderView } from "@/bindings/FolderView";
import { canMoveInto, canMoveTo, folderTree, namedFolders, ownName } from "@/folders";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { useFolderDestinations, useFolders } from "@/place";
import { keys } from "@/queries";

import { Actions, Dialog, ErrorText } from "./dialog";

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
    <Dialog title={t("move.title")} hasOwnScroll={accountId !== undefined} onClose={onClose}>
      {(close) => (
        <>
          {accountId === undefined ? (
            <p>{t("move.severalAccounts")}</p>
          ) : (
            <MailPicker
              accountId={accountId}
              currentId={currentId}
              onChoose={(id) => {
                onChoose(id);
                close();
              }}
            />
          )}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("move.close")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}

/** Moves a folder with everything in it. */
export function MoveFolder({
  folder,
  onMove,
  onClose,
}: {
  folder: FolderView;
  /** With `null`, out of all others. */
  onMove: (parent: FolderView | null) => Promise<unknown>;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const title = t("folder.moveTitle", { name: ownName(folder) });
  const folders = useFolders(folder.accountId);
  const destinations = useFolderDestinations(folder.id);
  const [error, setError] = useState<unknown>(null);
  const isBusy = useRef(false);
  const options = useMemo(() => {
    const { data } = destinations;
    if (!data || !folders.data || destinations.isError) {
      return undefined;
    }
    const inside = namedFolders(folderTree(folders.data, locale), t, (one) => canMoveInto(one, data));
    return [
      ...(canMoveInto(null, data) ? [{ parent: null, label: t("folder.top") }] : []),
      ...inside.map(({ folder: parent, label }) => ({ parent, label, title: parent.name })),
    ];
  }, [destinations.data, destinations.isError, folders.data, locale, t]);
  const problem = error ?? destinations.error;
  return (
    <Dialog title={title} hasOwnScroll onClose={onClose}>
      {(close) => (
        <>
          <Picker
            title={title}
            options={options}
            idOf={({ parent }) => parent?.id ?? "top"}
            none={t("folder.moveNowhere")}
            onChoose={({ parent }) => {
              if (isBusy.current) {
                return;
              }
              isBusy.current = true;
              setError(null);
              onMove(parent).then(close, (reason: unknown) => {
                isBusy.current = false;
                setError(reason);
              });
            }}
          />
          {problem !== null ? (
            <ErrorText>{errorMessage(t, problem)}</ErrorText>
          ) : (
            folders.isError && <ErrorText>{t("folders.loadFailed")}</ErrorText>
          )}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("move.close")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}

function MailPicker({
  accountId,
  currentId,
  onChoose,
}: {
  accountId: number;
  currentId: number | undefined;
  onChoose: (folderId: number) => void;
}) {
  const { t, locale } = useI18n();
  const folders = useQuery({
    queryKey: keys.folders(accountId),
    queryFn: () => queryFolders(accountId),
  });
  const options = useMemo(
    () =>
      folders.data &&
      namedFolders(folderTree(folders.data, locale), t)
        .filter(({ folder }) => canMoveTo(folder, { accountId, currentId }))
        .map(({ folder: { id, name }, label }) => ({ id, label, title: name })),
    [folders.data, locale, t, accountId, currentId],
  );
  return (
    <>
      <Picker
        title={t("move.title")}
        options={options}
        idOf={({ id }) => id}
        none={t("move.none")}
        onChoose={({ id }) => onChoose(id)}
      />
      {folders.isError && <ErrorText>{t("folders.loadFailed")}</ErrorText>}
    </>
  );
}

/** A list with a field that filters it. */
function Picker<Option extends { label: string; title?: string }>({
  title,
  options,
  idOf,
  none,
  onChoose,
}: {
  title: string;
  /** `undefined` until they are known. */
  options: readonly Option[] | undefined;
  idOf: (option: Option) => number | string;
  /** What is said if there are no options at all. */
  none: string;
  onChoose: (option: Option) => void;
}) {
  const { t, locale } = useI18n();
  const listId = useId();
  const [filter, setFilter] = useState("");
  const [active, setActive] = useState(0);
  const all = options ?? [];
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
      onChoose(chosen);
    }
  };
  return (
    <>
      <TextInput
        type="text"
        role="combobox"
        autoFocus
        aria-label={t("move.filter")}
        aria-expanded
        aria-controls={listId}
        aria-activedescendant={shown.length > 0 ? `${listId}-${index}` : undefined}
        placeholder={t("move.filter")}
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
        aria-label={title}
        // The keys work in the field.
        tabIndex={-1}
        className="relative h-64 min-h-0 overflow-y-auto"
      >
        {shown.map((option, position) => (
          <li
            key={idOf(option)}
            id={`${listId}-${position}`}
            role="option"
            aria-selected={position === index}
            title={option.title}
            className={cn(
              "cursor-default truncate rounded-item px-3 py-1.5",
              position === index ? "bg-selected" : "hover:bg-accent",
            )}
            onClick={() => onChoose(option)}
          >
            {option.label}
          </li>
        ))}
      </ul>
      {options && shown.length === 0 && (
        <p className="text-muted-foreground">{all.length === 0 ? none : t("move.none")}</p>
      )}
    </>
  );
}
