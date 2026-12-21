// Changes or removes an account: signing in again, the password, the servers.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import {
  actionChangePasswordAccount,
  actionReauthorize,
  actionRemoveAccount,
  apiError,
  queryAccountSettings,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { keys } from "@/queries";

import {
  AccountDialog,
  Actions,
  BrowserLogin,
  PasswordForm,
  Problem,
  providerNames,
} from "./account-form";

export function AccountSettings({
  account,
  onClose,
}: {
  account: AccountView;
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
        const address = <p className="mb-3 font-medium break-all">{account.email}</p>;
        return (
          <>
            {!data && address}
            {settings.isError && <Problem error={apiError(settings.error)} />}
            {data?.kind === "oauth" && (
              <BrowserLogin
                provider={data.provider}
                signIn={() => actionReauthorize(account.id)}
                onDone={done}
                leave={leave}
              >
                {address}
                <p className="mb-3">
                  {t("account.browser", { provider: providerNames[data.provider] })}
                </p>
              </BrowserLogin>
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
                labels={{
                  submit: t("account.save"),
                  skipOutgoing: t("account.anyway"),
                  skipOutgoingHint: t("account.anywayHint"),
                }}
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
            <div className="mt-6">
              <Button variant="destructive" size="sm" onClick={() => setRemoving(true)}>
                {t("account.remove")}
              </Button>
            </div>
          </>
        );
      }}
    </AccountDialog>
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
    <div>
      <p className="mb-3">{t("account.removeQuestion", { email: account.email })}</p>
      <p className="text-muted-foreground">{t("account.removeHint")}</p>
      <Problem error={error} />
      <Actions>
        {isBusy && (
          <span role="status" className="mr-auto self-center text-muted-foreground">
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
    </div>
  );
}
