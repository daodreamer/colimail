// What the dialogs for adding and for changing an account have in common.
import {
  useEffect,
  useId,
  useRef,
  useState,
  type ComponentProps,
  type ReactNode,
} from "react";

import { actionCancelAttempt, apiError } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import type { Encryption } from "@/bindings/Encryption";
import type { OAuthProvider } from "@/bindings/OAuthProvider";
import type { ServerSettings } from "@/bindings/ServerSettings";
import { Actions, Dialog, useFocusBack, useInView, useOnLeave } from "@/components/dialog";
import { PrivacyPolicy } from "@/components/privacy-policy";
import { Button } from "@/components/ui/button";
import { Select, TextInput } from "@/components/ui/input";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

export const providerNames: Record<OAuthProvider, string> = {
  gmail: "Google",
  outlook: "Microsoft",
};

/**
 * Whether IMAP may be turned off for the account, as by default at Outlook.com: the browser
 * login works, but the mail server refuses it. Only a hint, because there can be other reasons.
 */
export function mayLackImap({ provider, status }: AccountView): boolean {
  return (
    provider === "outlook" &&
    status.state === "login_required" &&
    status.code === "login_refused"
  );
}

/** Says where to turn on IMAP, for accounts that {@link mayLackImap}. */
export function ImapHint({ className }: { className?: string }) {
  const { t } = useI18n();
  return (
    <p className={cn("rounded-notice border bg-muted p-3 text-balance", className)}>
      {t("account.imapHint")}
    </p>
  );
}

/** Nothing typed into it outlives it. */
export function AccountDialog(props: Omit<ComponentProps<typeof Dialog>, "kind">) {
  return <Dialog kind="form" {...props} />;
}

/**
 * Runs an attempt to sign in somewhere, such as to add or change an account. It is cancelled when the
 * component or its dialog closes. `giveUp` tells Rust so.
 */
export function useAttempt<T>(onDone: (result: T) => void, giveUp = actionCancelAttempt) {
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  // Lets an older attempt that ends late be ignored.
  const current = useRef(0);
  const running = useRef(false);
  const cancel = () => {
    current.current += 1;
    if (running.current) {
      running.current = false;
      void giveUp().catch(() => {});
    }
    setBusy(false);
  };
  useEffect(() => cancel, []);
  // The user has decided, so it must not still work while the dialog fades.
  useOnLeave(cancel);

  /** The attempt can ask whether it is still wanted. */
  const run = (attempt: (isWanted: () => boolean) => Promise<T>, onError?: (error: ApiError) => boolean) => {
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
    attempt(() => number === current.current).then(
      (result) => end(() => onDone(result)),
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

/** Signing in with the browser. There is deliberately no field for a password. */
export function BrowserLogin<T>({
  provider,
  signIn,
  onDone,
  leave,
  children,
}: {
  provider: OAuthProvider;
  signIn: () => Promise<T>;
  onDone: (result: T) => void;
  /** The button next to the one that signs in. */
  leave: { label: string; onClick: () => void };
  children?: ReactNode;
}) {
  const { t } = useI18n();
  const { isBusy, error, run } = useAttempt(onDone);
  const [linkError, setLinkError] = useState<ApiError | null>(null);
  const accessId = useId();
  const name = providerNames[provider];
  return (
    <>
      {children}
      {isBusy && (
        <p role="status" className="text-muted-foreground">
          {t("add.waiting")}
        </p>
      )}
      <Problem error={error ?? linkError} />
      <Actions>
        {/* With the buttons, because the content above them can be scrolled. */}
        <p id={accessId} className="basis-full pb-1 text-balance text-muted-foreground">
          {t("add.access")}
        </p>
        <PrivacyPolicy onError={setLinkError} />
        <Button variant="outline" onClick={leave.onClick}>
          {leave.label}
        </Button>
        {/* While waiting, this starts over, for a browser window that was closed. */}
        <Button
          autoFocus
          aria-describedby={accessId}
          variant={isBusy ? "outline" : "default"}
          onClick={() => {
            setLinkError(null);
            run(signIn);
          }}
        >
          {isBusy ? t("add.signInAgain") : t("add.signIn", { provider: name })}
        </Button>
      </Actions>
    </>
  );
}

export type PasswordValues = {
  displayName: string | null;
  loginName: string | null;
  password: string;
  imap: ServerSettings;
  smtp: ServerSettings;
  /** Whether to try the outgoing server. */
  checkOutgoing: boolean;
};

export function PasswordForm({
  initial,
  serversOpen,
  needsPassword,
  passwordHint,
  labels,
  submit,
  onError,
  onDone,
  leave,
  children,
}: {
  initial: Pick<PasswordValues, "displayName" | "loginName" | "imap" | "smtp">;
  serversOpen: boolean;
  /** Whether the password must be entered, given the chosen servers. */
  needsPassword: (imap: ServerSettings, smtp: ServerSettings) => boolean;
  passwordHint?: (isNeeded: boolean) => string;
  labels: { submit: string; skipOutgoing: string };
  submit: (values: PasswordValues) => Promise<unknown>;
  /** Returns whether the error was dealt with. */
  onError?: (error: ApiError) => boolean;
  onDone: () => void;
  /** The button next to the one that submits. */
  leave: { label: string; onClick: () => void };
  /** Shown above the fields, and disabled with them. */
  children?: ReactNode;
}) {
  const { t } = useI18n();
  const { isBusy, error, run, cancel } = useAttempt(onDone);
  const [password, setPassword] = useState("");
  const [name, setName] = useState(initial.displayName ?? "");
  const [loginName, setLoginName] = useState(initial.loginName ?? "");
  const [imap, setImap] = useState(initial.imap);
  const [smtp, setSmtp] = useState(initial.smtp);
  // Also shown once something might be wrong with them.
  const [showServers, setShowServers] = useState(serversOpen);
  const isNeeded = needsPassword(imap, smtp);
  const formId = useId();
  useFocusBack(isBusy);

  const start = (checkOutgoing: boolean) =>
    run(
      () =>
        submit({
          displayName: name.trim() || null,
          loginName: loginName.trim() || null,
          password,
          imap,
          smtp,
          checkOutgoing,
        }),
      (failure) => {
        if (onError?.(failure)) {
          return true;
        }
        if (mayBeWrongServer(failure.code)) {
          setShowServers(true);
        }
        return false;
      },
    );
  const isOutgoing = error?.code.startsWith("outgoing_") ?? false;
  return (
    <form
      id={formId}
      className="space-y-3"
      onSubmit={(event) => {
        event.preventDefault();
        start(true);
      }}
    >
      <fieldset disabled={isBusy} className="space-y-3">
        {children}
        <Field
          label={t("add.password")}
          hint={passwordHint?.(isNeeded)}
          type="password"
          autoFocus
          required={isNeeded}
          autoComplete="off"
          value={password}
          onChange={(event) => setPassword(event.target.value)}
        />
        <Field
          label={t("add.name")}
          autoComplete="off"
          value={name}
          onChange={(event) => setName(event.target.value)}
        />
        <details
          open={showServers}
          onToggle={(event) => setShowServers(event.currentTarget.open)}
          // The browser cannot point at an empty field that is hidden.
          onInvalidCapture={() => setShowServers(true)}
          className="rounded-group border px-4 py-2"
        >
          <summary className="cursor-pointer rounded-item">{t("add.servers")}</summary>
          <div className="mt-2 space-y-3">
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
      <Problem error={error}>
        {isOutgoing && (
          <Button variant="outline" size="sm" onClick={() => start(false)}>
            {labels.skipOutgoing}
          </Button>
        )}
      </Problem>
      <Actions>
        {isBusy && (
          <span role="status" className="mr-auto text-muted-foreground">
            {t("add.testing")}
          </span>
        )}
        {isBusy ? (
          <Button variant="outline" onClick={cancel}>
            {t("add.cancel")}
          </Button>
        ) : (
          <Button variant="outline" onClick={leave.onClick}>
            {leave.label}
          </Button>
        )}
        <Button type="submit" form={formId} disabled={isBusy}>
          {labels.submit}
        </Button>
      </Actions>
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
      <legend className="mb-1 font-semibold">{label}</legend>
      {/* Names of servers are long, and have to be compared with what the provider says. */}
      <div className="grid grid-cols-2 gap-2 *:first:col-span-2">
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
          <Select
            id={id}
            className="w-full"
            value={server.tls}
            onChange={(event) => onChange({ ...server, tls: event.target.value as Encryption })}
          >
            {/* Names of protocols, the same in every language. */}
            <option value="implicit">TLS</option>
            <option value="starttls">STARTTLS</option>
          </Select>
        </div>
      </div>
    </fieldset>
  );
}

export function Field({
  label,
  hint,
  ...props
}: ComponentProps<"input"> & { label: string; hint?: string }) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-xs text-muted-foreground">
        {label}
      </label>
      <TextInput id={id} aria-describedby={hint ? `${id}-hint` : undefined} {...props} />
      {hint && (
        <p id={`${id}-hint`} className="mt-1 text-xs text-muted-foreground">
          {hint}
        </p>
      )}
    </div>
  );
}

/** Whether the settings of the servers are what to check after an error. */
function mayBeWrongServer(code: string): boolean {
  switch (code) {
    case "server_unreachable":
    case "server_unsupported":
    case "server_error":
    case "certificate_not_trusted":
    case "invalid_server":
    case "outgoing_unreachable":
    case "outgoing_unsupported":
    case "outgoing_error":
    case "outgoing_certificate_not_trusted":
      return true;
    default:
      return false;
  }
}

/** The children are what can be done about it. */
export function Problem({
  error,
  children,
}: {
  error: ApiError | null;
  children?: ReactNode;
}) {
  const { t } = useI18n();
  const element = useInView<HTMLDivElement>(error?.code ?? null);
  if (!error) {
    return null;
  }
  const isRefused = error.code === "login_refused" || error.code === "outgoing_login_refused";
  return (
    <div ref={element} className="space-y-2">
      <div role="alert" className="space-y-1">
        <p className="text-destructive">{errorMessage(t, error)}</p>
        {isRefused && <p className="text-muted-foreground">{t("add.hintLogin")}</p>}
      </div>
      {children}
    </div>
  );
}
