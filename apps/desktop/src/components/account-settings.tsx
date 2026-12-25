// Changes or removes an account: signing in again, the password, the servers, the special folders.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useId, useState, type FormEvent } from "react";

import {
  actionChangePasswordAccount,
  actionChooseFolder,
  actionReauthorize,
  actionRemoveAccount,
  actionRenameAccount,
  apiError,
  queryAccountSettings,
  queryFolderChoices,
  queryFolders,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import type { FolderChoice } from "@/bindings/FolderChoice";
import type { FolderView } from "@/bindings/FolderView";
import { Actions, ErrorText, useFocusBack } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { useI18n } from "@/i18n";
import { keys } from "@/queries";

import {
  AccountDialog,
  BrowserLogin,
  Field,
  ImapHint,
  mayLackImap,
  PasswordForm,
  Problem,
} from "./account-form";
import { useSignatureRow } from "./signature-settings";

export function AccountSettings({
  account,
  onEditSignature,
  onClose,
}: {
  account: AccountView;
  onEditSignature: (accountId: number) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [isRemoving, setRemoving] = useState(false);
  const settings = useQuery({
    queryKey: keys.accountSettings(account.id),
    queryFn: () => queryAccountSettings(account.id),
    // The dialog starts with what is true when it opens.
    gcTime: 0,
    staleTime: Infinity,
  });
  const data = settings.data;
  return (
    <AccountDialog
      title={isRemoving ? t("account.remove") : t("account.settings")}
      onClose={onClose}
    >
      {(close) => {
        const done = () => {
          void client.invalidateQueries({ queryKey: keys.accounts });
          close();
        };
        if (isRemoving) {
          return <Remove account={account} onBack={() => setRemoving(false)} onDone={done} />;
        }
        const leave = { label: t("add.cancel"), onClick: close };
        const address = <p className="font-semibold">{account.email}</p>;
        return (
          <>
            {!data && (
              <>
                {address}
                <Actions>
                  <Button autoFocus variant="outline" onClick={close}>
                    {t("add.cancel")}
                  </Button>
                </Actions>
              </>
            )}
            {settings.isError && <Problem error={apiError(settings.error)} />}
            {data?.kind === "oauth" && (
              <>
                {address}
                {mayLackImap(account) && <ImapHint />}
                <Name accountId={account.id} initial={data.displayName ?? ""} onDone={done} />
                <BrowserLogin
                  provider={data.provider}
                  signIn={() => actionReauthorize(account.id)}
                  onDone={done}
                  leave={leave}
                />
              </>
            )}
            {data?.kind === "password" && (
              <PasswordForm
                initial={data}
                serversOpen={false}
                // Rust insists on this: the saved password only goes to the servers it is for.
                needsPassword={(imap, smtp) =>
                  imap.host !== data.imap.host || smtp.host !== data.smtp.host
                }
                passwordHint={(isNeeded) =>
                  t(isNeeded ? "account.passwordNeeded" : "account.passwordKept")
                }
                labels={{ submit: t("account.save"), skipOutgoing: t("account.anyway") }}
                submit={({ password, ...values }) =>
                  actionChangePasswordAccount(account.id, {
                    ...values,
                    password: password || null,
                  })
                }
                onDone={done}
                leave={leave}
              >
                {address}
              </PasswordForm>
            )}
            <Signature account={account} onEdit={onEditSignature} />
            <SpecialFolders accountId={account.id} />
            {/* Not at first, when Enter is still for what has opened this. */}
            {(data || settings.failureCount > 0) && (
              <Button variant="destructive" size="sm" onClick={() => setRemoving(true)}>
                {t("account.remove")}
              </Button>
            )}
          </>
        );
      }}
    </AccountDialog>
  );
}

/** The name of an account that signs in with the browser. Others have it in their form. */
function Name({
  accountId,
  initial,
  onDone,
}: {
  accountId: number;
  initial: string;
  onDone: () => void;
}) {
  const { t } = useI18n();
  const [name, setName] = useState(initial);
  const [error, setError] = useState<ApiError | null>(null);
  const save = (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    actionRenameAccount(accountId, name.trim() || null).then(onDone, (reason: unknown) =>
      setError(apiError(reason)),
    );
  };
  return (
    <form className="space-y-2 pb-2" onSubmit={save}>
      <Field
        label={t("add.name")}
        autoComplete="off"
        value={name}
        onChange={(event) => setName(event.target.value)}
      />
      <Problem error={error} />
      <Button
        type="submit"
        variant="outline"
        size="sm"
        disabled={name.trim() === initial}
      >
        {t("account.saveName")}
      </Button>
    </form>
  );
}

function Signature({ account, onEdit }: { account: AccountView; onEdit: (accountId: number) => void }) {
  const { t } = useI18n();
  const { text, button, error } = useSignatureRow(account, onEdit);
  return (
    <div className="flex items-center gap-4 rounded-group border py-1.5 pr-1.5 pl-4">
      <div className="min-w-0 flex-1">
        <p>{t("signature.title")}</p>
        {text}
        <Problem error={error && apiError(error)} />
      </div>
      {button}
    </div>
  );
}

/** Which folders are the archive, the trash and so on. A choice counts at once. */
function SpecialFolders({ accountId }: { accountId: number }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const choicesKey = keys.folderChoices(accountId);
  const choices = useQuery({
    queryKey: choicesKey,
    queryFn: () => queryFolderChoices(accountId),
  });
  const folders = useQuery({
    queryKey: keys.folders(accountId),
    queryFn: () => queryFolders(accountId),
  });
  const [error, setError] = useState<ApiError | null>(null);
  const failure = error ?? choices.error ?? folders.error;
  const choose = ({ role }: FolderChoice, chosen: number | null) => {
    setError(null);
    // Shown before it is read again, so that the field does not jump back meanwhile.
    client.setQueryData<FolderChoice[]>(choicesKey, (all) =>
      all?.map((choice) => (choice.role === role ? { ...choice, chosen } : choice)),
    );
    void actionChooseFolder(accountId, role, chosen)
      .catch((reason: unknown) => setError(apiError(reason)))
      .then(() => {
        void client.invalidateQueries({ queryKey: choicesKey });
        void client.invalidateQueries({ queryKey: keys.folders(accountId) });
      });
  };
  return (
    <details className="rounded-group border px-4 py-2">
      <summary className="cursor-pointer rounded-item">{t("account.folders")}</summary>
      <div className="mt-2 space-y-3">
        {choices.data && folders.data && (
          <>
            {choices.data.length === 0 && (
              <p className="text-muted-foreground">{t("account.foldersFixed")}</p>
            )}
            {choices.data.map((choice) => (
              <FolderSelect
                key={choice.role}
                choice={choice}
                folders={folders.data}
                onChoose={(id) => choose(choice, id)}
              />
            ))}
          </>
        )}
        <Problem error={failure && apiError(failure)} />
      </div>
    </details>
  );
}

function FolderSelect({
  choice,
  folders,
  onChoose,
}: {
  choice: FolderChoice;
  folders: readonly FolderView[];
  onChoose: (folderId: number | null) => void;
}) {
  const { t, locale } = useI18n();
  const id = useId();
  // The names on the server, because all folders with a role would be called like the role here.
  const name = (folder: FolderView) => folder.path.join(" / ");
  const found = folders.find((folder) => folder.id === choice.found);
  const possible = folders
    .filter(
      ({ id, role, selectable }) =>
        id === choice.chosen || (selectable && (role === null || role === choice.role)),
    )
    .sort((a, b) => name(a).localeCompare(name(b), locale, { numeric: true }));
  return (
    <div className="grid grid-cols-[7rem_1fr] items-center gap-2">
      <label htmlFor={id}>{t(`role.${choice.role}`)}</label>
      <Select
        id={id}
        value={choice.chosen ?? ""}
        onChange={({ target }) => onChoose(target.value === "" ? null : Number(target.value))}
      >
        <option value="">
          {found ? t("account.folderFound", { name: name(found) }) : t("account.folderNotFound")}
        </option>
        {possible.map((folder) => (
          <option key={folder.id} value={folder.id}>
            {name(folder)}
          </option>
        ))}
      </Select>
    </div>
  );
}

function Remove({
  account,
  onBack,
  onDone,
}: {
  account: AccountView;
  onBack: () => void;
  onDone: () => void;
}) {
  const { t } = useI18n();
  const [isBusy, setBusy] = useState(false);
  useFocusBack(isBusy);
  const [error, setError] = useState<ApiError | null>(null);
  const remove = () => {
    setBusy(true);
    setError(null);
    actionRemoveAccount(account.id).then(onDone, (reason: unknown) => {
      setBusy(false);
      setError(apiError(reason));
    });
  };
  return (
    <>
      <p>{t("account.removeQuestion", { email: account.email })}</p>
      <p className="text-muted-foreground">{t("account.removeHint")}</p>
      {error?.code === "draft_open" ? (
        // Its own text is for somebody who is looking at the draft.
        <ErrorText>{t("account.removeDraftOpen")}</ErrorText>
      ) : (
        <Problem error={error} />
      )}
      <Actions>
        {isBusy && (
          <span role="status" className="mr-auto text-muted-foreground">
            {t("account.removing")}
          </span>
        )}
        {/* The harmless button has the focus. */}
        <Button autoFocus variant="outline" disabled={isBusy} onClick={onBack}>
          {t("add.back")}
        </Button>
        <Button variant="destructive" disabled={isBusy} onClick={remove}>
          {t("account.removeNow")}
        </Button>
      </Actions>
    </>
  );
}
