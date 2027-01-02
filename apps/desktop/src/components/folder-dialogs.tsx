// Creating, renaming, emptying and deleting folders, and marking everything in them as read. The
// local database answers, and the server follows later.
import { useQuery } from "@tanstack/react-query";
import { useId, useState, type FormEvent } from "react";

import {
  actionCreateFolder,
  actionDeleteFolder,
  actionEmpty,
  actionReadAll,
  actionRenameFolder,
  queryAccounts,
  queryEmpty,
  queryFolderDeletion,
  queryReadAll,
} from "@/api";
import type { FolderView } from "@/bindings/FolderView";
import { Button } from "@/components/ui/button";
import { TextInput } from "@/components/ui/input";
import { mailboxOf, ownName, paneName, type Place } from "@/folders";
import { errorMessage, useI18n } from "@/i18n";
import { useFolders, useInboxes, usePromotions } from "@/place";
import { keys } from "@/queries";

import { Actions, Dialog, ErrorText, useFocusBack } from "./dialog";
import { MoveFolder } from "./move-dialog";

/** What can be read. */
type Mail = Exclude<Place, { kind: "scheduled" }>;

/** What the user wants to do. */
export type FolderQuestion =
  | { kind: "create"; accountId: number; parent: FolderView | null }
  | { kind: "rename"; folder: FolderView }
  | { kind: "move"; folder: FolderView }
  | { kind: "delete"; folder: FolderView }
  /** Only for the trash and the junk folder. */
  | { kind: "empty"; folder: FolderView }
  | { kind: "read"; place: Mail };

export function FolderDialog({
  question,
  onEmptied,
  onMove,
  onClose,
}: {
  question: FolderQuestion;
  /** Moves a folder into another one, or with `null` out of all of them. */
  onMove: (folder: FolderView, parent: FolderView | null) => Promise<unknown>;
  /** Everything in the folder is about to go. */
  onEmptied?: (folder: FolderView) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  switch (question.kind) {
    case "create": {
      const { accountId, parent } = question;
      const parentName = parent && paneName(parent, t);
      return (
        <NameFolder
          title={
            parentName === null ? t("folder.create") : t("folder.createIn", { name: parentName })
          }
          initial=""
          submit={t("folder.createNow")}
          onSubmit={(name) => actionCreateFolder(accountId, parent?.id ?? null, name)}
          onClose={onClose}
        />
      );
    }
    case "rename": {
      const { folder } = question;
      return (
        <NameFolder
          title={t("folder.renameTitle", { name: ownName(folder) })}
          initial={ownName(folder)}
          submit={t("folder.renameNow")}
          onSubmit={(name) => actionRenameFolder(folder.id, name)}
          onClose={onClose}
        />
      );
    }
    case "move": {
      const { folder } = question;
      return (
        <MoveFolder
          folder={folder}
          onMove={(parent) => onMove(folder, parent)}
          onClose={onClose}
        />
      );
    }
    case "read":
      return <ReadAll place={question.place} onClose={onClose} />;
    case "empty":
      return <EmptyFolder folder={question.folder} onEmptied={onEmptied} onClose={onClose} />;
    case "delete":
      return <DeleteFolder folder={question.folder} onClose={onClose} />;
  }
}

function NameFolder({
  title,
  initial,
  submit,
  onSubmit,
  onClose,
}: {
  title: string;
  initial: string;
  submit: string;
  onSubmit: (name: string) => Promise<unknown>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(initial);
  const [error, setError] = useState<unknown>(null);
  const formId = useId();
  return (
    <Dialog title={title} onClose={onClose}>
      {(close) => (
        <form
          id={formId}
          className="space-y-3"
          onSubmit={(event: FormEvent) => {
            event.preventDefault();
            setError(null);
            onSubmit(name).then(close, setError);
          }}
        >
          <TextInput
            type="text"
            autoFocus
            autoComplete="off"
            aria-label={t("folder.name")}
            aria-invalid={error !== null}
            placeholder={t("folder.name")}
            value={name}
            onFocus={(event) => event.target.select()}
            onChange={(event) => setName(event.target.value)}
          />
          {error !== null && <ErrorText>{errorMessage(t, error)}</ErrorText>}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button type="submit" form={formId} disabled={name.trim() === ""}>
              {submit}
            </Button>
          </Actions>
        </form>
      )}
    </Dialog>
  );
}

function ReadAll({ place, onClose }: { place: Mail; onClose: () => void }) {
  const folder = place.kind === "folder" ? place.folder : null;
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  /** Also when it is done, so that the text does not change while this closes. */
  const [isBusy, setBusy] = useState(false);
  useFocusBack(isBusy);
  // Only once, because the user is not asked about what arrives later.
  const asked = useQuery({
    queryKey: ["read-all", folder?.id ?? place.kind],
    queryFn: () => queryReadAll(mailboxOf(place)),
    gcTime: 0,
    staleTime: Infinity,
  });
  // Meanwhile, somebody else can read them or delete the folder.
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts }).data ?? [];
  const inboxes = useInboxes(place.kind === "inboxes" ? accounts : []);
  const own = useFolders(folder?.accountId ?? null).data;
  const promotions = usePromotions();
  const now = folder
    ? own?.filter(({ id }) => id === folder.id)
    : place.kind === "promotions"
      ? [promotions]
      : inboxes;
  const isGone = !isBusy && folder !== null && now?.length === 0;
  const isEmpty =
    !isBusy && (asked.data?.messages === 0 || now?.every(({ unread }) => unread === 0));
  const email = accounts.length > 1 && accounts.find(({ id }) => id === folder?.accountId)?.email;
  const problem = error ?? asked.error ?? (isGone ? "folder_not_found" : null);
  const name = folder
    ? paneName(folder, t)
    : t(place.kind === "promotions" ? "promotions.name" : "accounts.allInboxes");
  return (
    <Dialog title={t("folder.readAllTitle", { name })} onClose={onClose}>
      {(close) => (
        <>
          {email && <p className="text-muted-foreground wrap-anywhere">{email}</p>}
          {asked.data && !isGone && (
            <p>
              {isEmpty
                ? t("folder.noneUnread")
                : t("folder.readAllCount", { count: asked.data.messages.toLocaleString(locale) })}
            </p>
          )}
          {problem !== null && <ErrorText>{errorMessage(t, problem)}</ErrorText>}
          <Actions>
            {/* First, so that it has the focus and Enter does nothing that cannot be undone. */}
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button
              disabled={!asked.data || isGone || isEmpty || isBusy}
              onClick={() => {
                setError(null);
                setBusy(true);
                actionReadAll(asked.data?.id ?? 0).then(close, (reason: unknown) => {
                  setError(reason);
                  setBusy(false);
                });
              }}
            >
              {t("mark.read")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}

function EmptyFolder({
  folder,
  onEmptied,
  onClose,
}: {
  folder: FolderView;
  onEmptied: ((folder: FolderView) => void) | undefined;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  /** Also when it is done, so that the text does not change while this closes. */
  const [isBusy, setBusy] = useState(false);
  useFocusBack(isBusy);
  // Only once, because the user is not asked about what arrives later.
  const asked = useQuery({
    queryKey: ["empty", folder.id],
    queryFn: () => queryEmpty(folder.id),
    gcTime: 0,
    staleTime: Infinity,
  });
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts }).data;
  const own = useFolders(folder.accountId).data;
  const now = own?.find(({ id }) => id === folder.id);
  // Meanwhile, the user can choose another folder for this, or somebody else can delete it.
  const isGone = !isBusy && own !== undefined && now?.role !== folder.role;
  const isEmpty = !isBusy && (asked.data?.messages === 0 || now?.messages === 0);
  const email = accounts?.find(({ id }) => id === folder.accountId)?.email;
  const problem = error ?? asked.error ?? (isGone ? "folder_not_found" : null);
  const count = (number: number) => number.toLocaleString(locale);
  return (
    <Dialog
      title={t("folder.emptyTitle", { name: folder.role ? t(`role.${folder.role}`) : folder.name })}
      onClose={onClose}
    >
      {(close) => (
        <>
          {/* Always, and with its real name: the user can have chosen any folder for this. */}
          {email && (
            <p className="text-muted-foreground wrap-anywhere">
              {t("folder.emptyWhere", { email, name: folder.name })}
            </p>
          )}
          {asked.data && !isGone && (
            <>
              <p>
                {isEmpty
                  ? t("list.empty")
                  : t("folder.emptyCount", { count: count(asked.data.messages) })}
              </p>
              {asked.data.kept > 0 && (
                <p>{t("folder.emptyKept", { count: count(asked.data.kept) })}</p>
              )}
              {asked.data.hasOlder && <p>{t("folder.emptyOlder")}</p>}
            </>
          )}
          {problem !== null && <ErrorText>{errorMessage(t, problem)}</ErrorText>}
          <Actions>
            {/* First, so that it has the focus and Enter does no harm. */}
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={!asked.data || !email || isGone || isEmpty || isBusy}
              onClick={() => {
                setError(null);
                setBusy(true);
                actionEmpty(asked.data?.id ?? 0).then(
                  () => {
                    onEmptied?.(folder);
                    close();
                  },
                  (reason: unknown) => {
                    setError(reason);
                    setBusy(false);
                  },
                );
              }}
            >
              {t("folder.deleteForGood")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}

function DeleteFolder({ folder, onClose }: { folder: FolderView; onClose: () => void }) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  // Read every time, because the answer depends on the current folders.
  const deletion = useQuery({
    queryKey: ["folder-deletion", folder.id],
    queryFn: () => queryFolderDeletion(folder.id),
    gcTime: 0,
    staleTime: 0,
  });
  const problem = error ?? deletion.error;
  const data = deletion.data;
  return (
    <Dialog title={t("folder.deleteTitle", { name: ownName(folder) })} onClose={onClose}>
      {(close) => (
        <>
          {data && (
            <>
              {data.subfolders > 0 && (
                <p>
                  {t("folder.deleteInner", { count: data.subfolders.toLocaleString(locale) })}
                </p>
              )}
              {data.messages !== "kept" && <p>{t(`folder.messages.${data.messages}`)}</p>}
            </>
          )}
          {problem !== null && <ErrorText>{errorMessage(t, problem)}</ErrorText>}
          <Actions>
            {/* First, so that it has the focus and Enter does no harm. */}
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={!data}
              onClick={() => {
                setError(null);
                // The user has just read what happens to the messages.
                actionDeleteFolder(folder.id, data?.messages === "gone").then(close, setError);
              }}
            >
              {t(data?.messages === "gone" ? "folder.deleteForGood" : "folder.deleteNow")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}
