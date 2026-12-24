// Adds an account: the address decides whether to sign in with the browser or with a password.
// Google and Microsoft never get a password field (D-12); Rust refuses one as well.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useState, type FormEvent } from "react";

import {
  actionAddOAuthAccount,
  actionAddPasswordAccount,
  actionReauthorize,
  apiError,
  queryAccounts,
  queryAccountSetup,
} from "@/api";
import type { AccountSetup } from "@/bindings/AccountSetup";
import type { ApiError } from "@/bindings/ApiError";
import type { OAuthProvider } from "@/bindings/OAuthProvider";
import { Actions } from "@/components/dialog";
import { Button } from "@/components/ui/button";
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
  providerNames,
} from "./account-form";

type PasswordSetup = Extract<AccountSetup, { kind: "password" }>;

type Step =
  | { kind: "address" }
  /** `redirected` if the user entered a server of this provider by hand. */
  | { kind: "oauth"; provider: OAuthProvider; redirected: boolean }
  | { kind: "password"; setup: PasswordSetup }
  /** The account was added, but its mail server may still refuse it. */
  | { kind: "added"; accountId: number };

export function AddAccount({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [email, setEmail] = useState("");
  const [step, setStep] = useState<Step>({ kind: "address" });
  const back = { label: t("add.back"), onClick: () => setStep({ kind: "address" }) };
  const address = <p className="font-semibold">{email.trim()}</p>;
  return (
    <AccountDialog title={t("add.title")} onClose={onClose}>
      {(close) => {
        const done = () => {
          void client.invalidateQueries({ queryKey: keys.accounts });
          close();
        };
        switch (step.kind) {
          case "address":
            return (
              <AddressStep
                email={email}
                onEmail={setEmail}
                onCancel={close}
                onSetup={(setup) =>
                  setStep(
                    setup.kind === "oauth"
                      ? { kind: "oauth", provider: setup.provider, redirected: false }
                      : { kind: "password", setup },
                  )
                }
              />
            );
          case "oauth":
            return (
              <BrowserLogin
                provider={step.provider}
                signIn={() => actionAddOAuthAccount(step.provider, email.trim() || null)}
                onDone={(accountId) => {
                  if (step.provider === "outlook") {
                    void client.invalidateQueries({ queryKey: keys.accounts });
                    setStep({ kind: "added", accountId });
                  } else {
                    done();
                  }
                }}
                leave={back}
              >
                {address}
                {step.redirected && (
                  <p>{t("add.redirected", { provider: providerNames[step.provider] })}</p>
                )}
              </BrowserLogin>
            );
          case "password":
            return (
              <PasswordForm
                initial={{ displayName: null, loginName: null, ...step.setup }}
                serversOpen={!step.setup.known}
                serversHint={step.setup.known ? undefined : t("add.unknown")}
                needsPassword={() => true}
                passwordHint={() => t("add.passwordHint")}
                labels={{
                  submit: t("add.submit"),
                  skipOutgoing: t("add.anyway"),
                  skipOutgoingHint: t("add.anywayHint"),
                }}
                submit={(values) => actionAddPasswordAccount({ email, ...values })}
                onError={({ code, provider }) => {
                  if (code !== "oauth_required" || !provider) {
                    return false;
                  }
                  setStep({ kind: "oauth", provider, redirected: true });
                  return true;
                }}
                onDone={done}
                leave={back}
              >
                {address}
                {!step.setup.known && (
                  <Organization
                    onChoose={(provider) =>
                      setStep({ kind: "oauth", provider, redirected: false })
                    }
                  />
                )}
              </PasswordForm>
            );
          case "added":
            return <Added accountId={step.accountId} onDone={done} />;
        }
      }}
    </AccountDialog>
  );
}

/**
 * Waits for the first answer of the mail server, because a hint about a new account is easily missed
 * at the end of the sidebar. Closing this changes nothing about the account.
 */
function Added({ accountId, onDone }: { accountId: number; onDone: () => void }) {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  const account = accounts.data?.find(({ id }) => id === accountId);
  const isRefused = account !== undefined && mayLackImap(account);
  // Anything else that goes wrong is shown in the sidebar.
  const isOver = account !== undefined && account.status.state !== "starting" && !isRefused;
  useEffect(() => {
    if (isOver) {
      onDone();
    }
  }, [isOver, onDone]);
  const close = { label: t("add.close"), onClick: onDone };
  if (isRefused) {
    return (
      <BrowserLogin
        provider="outlook"
        signIn={() => actionReauthorize(accountId)}
        onDone={onDone}
        leave={close}
      >
        <p className="font-semibold">{account.email}</p>
        <ImapHint />
      </BrowserLogin>
    );
  }
  return (
    <>
      <p role="status" className="text-muted-foreground">
        {t("add.checking")}
      </p>
      <Actions>
        <Button autoFocus variant="outline" onClick={close.onClick}>
          {close.label}
        </Button>
      </Actions>
    </>
  );
}

/** Google and Microsoft also host the mail of companies, which the address does not show. */
function Organization({ onChoose }: { onChoose: (provider: OAuthProvider) => void }) {
  const { t } = useI18n();
  return (
    <div className="rounded-notice bg-muted p-3">
      <p className="mb-2">{t("add.organization")}</p>
      <div className="flex flex-wrap gap-2">
        {(["gmail", "outlook"] as const).map((provider) => (
          <Button key={provider} variant="outline" size="sm" onClick={() => onChoose(provider)}>
            {t("add.signIn", { provider: providerNames[provider] })}
          </Button>
        ))}
      </div>
    </div>
  );
}

function AddressStep({
  email,
  onEmail,
  onCancel,
  onSetup,
}: {
  email: string;
  onEmail: (email: string) => void;
  onCancel: () => void;
  onSetup: (setup: AccountSetup) => void;
}) {
  const { t } = useI18n();
  const [error, setError] = useState<ApiError | null>(null);
  const formId = useId();
  const submit = (event: FormEvent) => {
    event.preventDefault();
    queryAccountSetup(email).then(onSetup, (reason: unknown) => setError(apiError(reason)));
  };
  return (
    // Rust checks the address, with a message in the language of the interface.
    <form id={formId} noValidate className="space-y-3" onSubmit={submit}>
      <Field
        label={t("add.address")}
        type="email"
        autoFocus
        autoComplete="off"
        spellCheck={false}
        value={email}
        onChange={(event) => {
          onEmail(event.target.value);
          setError(null);
        }}
      />
      <Problem error={error} />
      <Actions>
        <Button variant="outline" onClick={onCancel}>
          {t("add.cancel")}
        </Button>
        <Button type="submit" form={formId}>
          {t("add.continue")}
        </Button>
      </Actions>
    </form>
  );
}
