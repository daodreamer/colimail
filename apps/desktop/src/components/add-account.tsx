// Adds an account: the address decides whether to sign in with the browser or with a password.
// Google and Microsoft never get a password field (D-12); Rust refuses one as well.
import { useQueryClient } from "@tanstack/react-query";
import {
  useEffect,
  useId,
  useRef,
  useState,
  type ComponentProps,
  type FormEvent,
  type ReactNode,
} from "react";

import {
  actionAddOAuthAccount,
  actionAddPasswordAccount,
  actionCancelAdding,
  apiError,
  queryAccountSetup,
} from "@/api";
import type { AccountSetup } from "@/bindings/AccountSetup";
import type { ApiError } from "@/bindings/ApiError";
import type { Encryption } from "@/bindings/Encryption";
import type { OAuthProvider } from "@/bindings/OAuthProvider";
import type { ServerSettings } from "@/bindings/ServerSettings";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";

const providerNames: Record<OAuthProvider, string> = { gmail: "Google", outlook: "Microsoft" };

type PasswordSetup = Extract<AccountSetup, { kind: "password" }>;

type Step =
  | { kind: "address" }
  /** `redirected` if the user entered a server of this provider by hand. */
  | { kind: "oauth"; provider: OAuthProvider; redirected: boolean }
  | { kind: "password"; setup: PasswordSetup };

/** The dialog is open as long as this is rendered, so nothing typed outlives it. */
export function AddAccount({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const dialog = useRef<HTMLDialogElement>(null);
  const [email, setEmail] = useState("");
  const [step, setStep] = useState<Step>({ kind: "address" });

  useEffect(() => {
    if (!dialog.current?.open) {
      dialog.current?.showModal();
    }
  }, []);

  const close = () => dialog.current?.close();
  const done = () => {
    void client.invalidateQueries({ queryKey: keys.accounts });
    close();
  };
  const back = () => setStep({ kind: "address" });
  return (
    <dialog
      ref={dialog}
      aria-labelledby="add-account-title"
      className="m-auto max-h-[90vh] w-[30rem] max-w-[90vw] overflow-y-auto rounded-lg border bg-background p-5 text-foreground shadow-xl backdrop:bg-black/40"
      onClose={onClose}
    >
      <h2 id="add-account-title" className="mb-4 text-base font-semibold">
        {t("add.title")}
      </h2>
      {step.kind === "address" && (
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
      )}
      {step.kind === "oauth" && (
        <OAuthStep
          email={email}
          provider={step.provider}
          redirected={step.redirected}
          onBack={back}
          onDone={done}
        />
      )}
      {step.kind === "password" && (
        <PasswordStep
          email={email}
          setup={step.setup}
          onBack={back}
          onDone={done}
          onOAuth={(provider, redirected) => setStep({ kind: "oauth", provider, redirected })}
        />
      )}
    </dialog>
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
  const submit = (event: FormEvent) => {
    event.preventDefault();
    queryAccountSetup(email).then(onSetup, (reason: unknown) => setError(apiError(reason)));
  };
  return (
    // Rust checks the address, with a message in the language of the interface.
    <form noValidate onSubmit={submit}>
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
        <Button type="submit">{t("add.continue")}</Button>
      </Actions>
    </form>
  );
}

/**
 * Runs an attempt to add an account. It ends when the component goes away, because then nobody
 * would see whether it worked.
 */
function useAttempt(onDone: () => void) {
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  // Counts attempts, so that an older one that ends late does not count any more.
  const current = useRef(0);
  const running = useRef(false);
  const cancel = () => {
    current.current += 1;
    if (running.current) {
      running.current = false;
      void actionCancelAdding().catch(() => {});
    }
    setBusy(false);
  };
  useEffect(() => cancel, []);

  const run = (attempt: () => Promise<number>, onError?: (error: ApiError) => boolean) => {
    const number = ++current.current;
    running.current = true;
    setBusy(true);
    setError(null);
    const end = (then: () => void) => {
      if (number === current.current) {
        running.current = false;
        setBusy(false);
        then();
      }
    };
    attempt().then(
      () => end(onDone),
      (reason: unknown) =>
        end(() => {
          const failure = apiError(reason);
          if (!onError?.(failure)) {
            setError(failure);
          }
        }),
    );
  };
  return { isBusy, error, run, cancel };
}

function OAuthStep({
  email,
  provider,
  redirected,
  onBack,
  onDone,
}: {
  email: string;
  provider: OAuthProvider;
  redirected: boolean;
  onBack: () => void;
  onDone: () => void;
}) {
  const { t } = useI18n();
  const { isBusy, error, run } = useAttempt(onDone);
  const name = providerNames[provider];
  // While waiting, this starts over, for a browser window that was closed.
  const signIn = () => run(() => actionAddOAuthAccount(provider, email.trim() || null));
  return (
    <div>
      <p className="mb-3 font-medium break-all">{email.trim()}</p>
      {redirected && <p className="mb-3">{t("add.redirected", { provider: name })}</p>}
      <p className="text-muted-foreground" role={isBusy ? "status" : undefined}>
        {isBusy ? t("add.waiting") : t("add.browserHint", { provider: name })}
      </p>
      <Problem error={error} />
      <Actions>
        <Button variant="outline" onClick={onBack}>
          {t("add.back")}
        </Button>
        <Button autoFocus variant={isBusy ? "outline" : "default"} onClick={signIn}>
          {isBusy ? t("add.signInAgain") : t("add.signIn", { provider: name })}
        </Button>
      </Actions>
    </div>
  );
}

function PasswordStep({
  email,
  setup,
  onBack,
  onDone,
  onOAuth,
}: {
  email: string;
  setup: PasswordSetup;
  onBack: () => void;
  onDone: () => void;
  onOAuth: (provider: OAuthProvider, redirected: boolean) => void;
}) {
  const { t } = useI18n();
  const { isBusy, error, run, cancel } = useAttempt(onDone);
  const [password, setPassword] = useState("");
  const [name, setName] = useState("");
  const [loginName, setLoginName] = useState("");
  const [imap, setImap] = useState(setup.imap);
  const [smtp, setSmtp] = useState(setup.smtp);
  // Also shown once something might be wrong with them.
  const [showServers, setShowServers] = useState(!setup.known);

  const add = (checkOutgoing: boolean) =>
    run(
      () =>
        actionAddPasswordAccount({
          email,
          displayName: name.trim() || null,
          loginName: loginName.trim() || null,
          password,
          imap,
          smtp,
          checkOutgoing,
        }),
      (failure) => {
        if (failure.code === "oauth_required" && failure.provider) {
          onOAuth(failure.provider, true);
          return true;
        }
        if (hint(failure.code) === "add.hintServer") {
          setShowServers(true);
        }
        return false;
      },
    );
  const isOutgoing = error?.code.startsWith("outgoing_") ?? false;
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        add(true);
      }}
    >
      <p className="mb-3 font-medium break-all">{email.trim()}</p>
      <fieldset disabled={isBusy} className="space-y-3">
        {!setup.known && (
          <div className="rounded-md bg-muted p-3">
            <p className="mb-2">{t("add.organization")}</p>
            <div className="flex flex-wrap gap-2">
              {(["gmail", "outlook"] as const).map((provider) => (
                <Button
                  key={provider}
                  variant="outline"
                  size="sm"
                  onClick={() => onOAuth(provider, false)}
                >
                  {t("add.signIn", { provider: providerNames[provider] })}
                </Button>
              ))}
            </div>
          </div>
        )}
        <Field
          label={t("add.password")}
          hint={t("add.passwordHint")}
          type="password"
          autoFocus
          required
          autoComplete="off"
          value={password}
          onChange={(event) => setPassword(event.target.value)}
        />
        <Field
          label={t("add.name")}
          hint={t("add.nameHint")}
          autoComplete="off"
          value={name}
          onChange={(event) => setName(event.target.value)}
        />
        <details
          open={showServers}
          onToggle={(event) => setShowServers(event.currentTarget.open)}
          // The browser cannot point at an empty field that is hidden.
          onInvalidCapture={() => setShowServers(true)}
          className="rounded-md border px-3 py-2"
        >
          <summary className="cursor-pointer">{t("add.servers")}</summary>
          <div className="mt-2 space-y-3">
            {!setup.known && <p className="text-muted-foreground">{t("add.unknown")}</p>}
            <ServerFields label={t("add.imap")} server={imap} onChange={setImap} />
            <ServerFields label={t("add.smtp")} server={smtp} onChange={setSmtp} />
            <Field
              label={t("add.loginName")}
              autoComplete="off"
              spellCheck={false}
              value={loginName}
              onChange={(event) => setLoginName(event.target.value)}
            />
          </div>
        </details>
      </fieldset>
      {/* Always in view, even if the fields do not fit: otherwise an error could go unnoticed. The
          margins make up for the padding of the dialog. */}
      <div className="sticky -bottom-5 -mx-5 -mb-5 bg-background px-5 pt-px pb-5">
        <Problem error={error} />
        {isOutgoing && !isBusy && (
          <div className="mt-2">
            <p className="mb-2">{t("add.anywayHint")}</p>
            <Button variant="outline" size="sm" onClick={() => add(false)}>
              {t("add.anyway")}
            </Button>
          </div>
        )}
        <Actions>
          {isBusy && (
            <span role="status" className="mr-auto self-center text-muted-foreground">
              {t("add.testing")}
            </span>
          )}
          {isBusy ? (
            <Button variant="outline" onClick={cancel}>
              {t("add.cancel")}
            </Button>
          ) : (
            <Button variant="outline" onClick={onBack}>
              {t("add.back")}
            </Button>
          )}
          <Button type="submit" disabled={isBusy}>
            {t("add.submit")}
          </Button>
        </Actions>
      </div>
    </form>
  );
}

function ServerFields({
  label,
  server,
  onChange,
}: {
  label: string;
  server: ServerSettings;
  onChange: (server: ServerSettings) => void;
}) {
  const { t } = useI18n();
  const id = useId();
  return (
    <fieldset>
      <legend className="mb-1 font-medium">{label}</legend>
      <div className="grid grid-cols-[1fr_5rem_7rem] gap-2">
        <Field
          label={t("add.host")}
          required
          autoComplete="off"
          spellCheck={false}
          value={server.host}
          onChange={(event) => onChange({ ...server, host: event.target.value })}
        />
        <Field
          label={t("add.port")}
          type="number"
          required
          min={1}
          max={65535}
          // An empty field is 0 here, which `min` refuses.
          value={server.port || ""}
          onChange={(event) => onChange({ ...server, port: Number(event.target.value) })}
        />
        <div>
          <label htmlFor={id} className="mb-1 block text-xs text-muted-foreground">
            {t("add.encryption")}
          </label>
          <select
            id={id}
            className={inputClass}
            value={server.tls}
            onChange={(event) => onChange({ ...server, tls: event.target.value as Encryption })}
          >
            {/* Names of protocols, the same in every language. */}
            <option value="implicit">TLS</option>
            <option value="starttls">STARTTLS</option>
          </select>
        </div>
      </div>
    </fieldset>
  );
}

const inputClass =
  "h-8 w-full min-w-0 rounded-md border bg-background px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50";

function Field({
  label,
  hint,
  className,
  ...props
}: ComponentProps<"input"> & { label: string; hint?: string }) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-xs text-muted-foreground">
        {label}
      </label>
      <input
        id={id}
        aria-describedby={hint ? `${id}-hint` : undefined}
        className={cn(inputClass, className)}
        {...props}
      />
      {hint && (
        <p id={`${id}-hint`} className="mt-1 text-xs text-muted-foreground">
          {hint}
        </p>
      )}
    </div>
  );
}

/** What to check after an error, if there is something in particular. */
function hint(code: string): "add.hintLogin" | "add.hintServer" | null {
  switch (code) {
    case "login_refused":
    case "outgoing_login_refused":
      return "add.hintLogin";
    case "server_unreachable":
    case "server_unsupported":
    case "server_error":
    case "certificate_not_trusted":
    case "invalid_server":
    case "outgoing_unreachable":
    case "outgoing_unsupported":
    case "outgoing_error":
    case "outgoing_certificate_not_trusted":
      return "add.hintServer";
    default:
      return null;
  }
}

function Problem({ error }: { error: ApiError | null }) {
  const { t } = useI18n();
  if (!error) {
    return null;
  }
  const advice = hint(error.code);
  return (
    <div role="alert" className="mt-3 space-y-1">
      <p className="text-destructive">{errorMessage(t, error)}</p>
      {error.serverText && (
        <p className="break-words">{t("add.serverSays", { text: error.serverText })}</p>
      )}
      {advice && <p className="text-muted-foreground">{t(advice)}</p>}
    </div>
  );
}

function Actions({ children }: { children: ReactNode }) {
  return <div className="mt-5 flex justify-end gap-2">{children}</div>;
}
