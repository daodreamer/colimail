// Creating, renaming and deleting folders. The answer comes from the local database, and the server
// follows later. What it does not accept shows up in `failures.tsx`.
import { useQuery } from "@tanstack/react-query";
import { useState, type FormEvent } from "react";

import {
  actionCreateFolder,
  actionDeleteFolder,
  actionRenameFolder,
  queryFolderDeletion,
} from "@/api";
import type { FolderView } from "@/bindings/FolderView";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";

import { Dialog } from "./dialog";

/** What the user wants to do. */
export type FolderQuestion =
  | { kind: "create"; accountId: number; parent: FolderView | null }
  | { kind: "rename"; folder: FolderView }
  | { kind: "delete"; folder: FolderView };

/** The last level of the name, which is what the folder pane shows. */
const ownName = (folder: FolderView) => folder.path.at(-1) ?? folder.name;

export function FolderDialog({
  question,
  onClose,
}: {
  question: FolderQuestion;
  onClose: () => void;
}) {
  const { t } = useI18n();
  switch (question.kind) {
    case "create": {
      const { accountId, parent } = question;
      const parentName = parent && (parent.role ? t(`role.${parent.role}`) : ownName(parent));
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
  return (
    <Dialog title={title} onClose={onClose}>
      {(close) => (
        <form
          onSubmit={(event: FormEvent) => {
            event.preventDefault();
            setError(null);
            onSubmit(name).then(close, setError);
          }}
        >
          <input
            type="text"
            autoFocus
            autoComplete="off"
            aria-label={t("folder.name")}
            aria-invalid={error !== null}
            placeholder={t("folder.name")}
            className="h-8 w-full rounded-md border bg-background px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring"
            value={name}
            onFocus={(event) => event.target.select()}
            onChange={(event) => setName(event.target.value)}
          />
          {error !== null && (
            <p role="alert" className="mt-2 text-destructive">
              {errorMessage(t, error)}
            </p>
          )}
          <div className="mt-4 flex justify-end gap-2">
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button type="submit" disabled={name.trim() === ""}>
              {submit}
            </Button>
          </div>
        </form>
      )}
    </Dialog>
  );
}

function DeleteFolder({ folder, onClose }: { folder: FolderView; onClose: () => void }) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  // Read every time, because the answer depends on the folders that there are now.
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
                <p className="mb-2">
                  {t("folder.deleteInner", { count: data.subfolders.toLocaleString(locale) })}
                </p>
              )}
              <p>{t(`folder.messages.${data.messages}`)}</p>
            </>
          )}
          {problem !== null && (
            <p role="alert" className="mt-2 text-destructive">
              {errorMessage(t, problem)}
            </p>
          )}
          <div className="mt-4 flex justify-end gap-2">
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
          </div>
        </>
      )}
    </Dialog>
  );
}
