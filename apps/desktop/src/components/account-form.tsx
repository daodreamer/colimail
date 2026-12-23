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
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

export const providerNames: Record<OAuthProvider, string> = {
  gmail: "Google",
  outlook: "Microsoft",
};

/**
 * Whether IMAP may be turned off for the account, as it is by default at Outlook.com. The browser
 * login works then, but the mail server refuses it. There can be other reasons for that, so this is
 * only worth a hint.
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
  return <p className={cn("rounded-md border bg-muted p-3", className)}>{t("account.imapHint")}</p>;
}

/**
 * A modal dialog that is open as long as it is rendered, so nothing typed into it outlives it.
 * The children get a function that closes it.
 */
export function AccountDialog({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose: () => void;
  children: (close: () => void) => ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    if (!dialog.current?.open) {
      dialog.current?.showModal();
    }
  }, []);
  return (
    <dialog
      ref={dialog}
      aria-labelledby={titleId}
      className="m-auto max-h-[90vh] w-[30rem] max-w-[90vw] overflow-y-auto rounded-lg border bg-background p-5 text-foreground shadow-xl backdrop:bg-black/40"
      onClose={(event) => {
        // React also reports it for a dialog that was opened from this one.
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <h2 id={titleId} className="mb-4 text-base font-semibold">
        {title}
      </h2>
      {children(() => dialog.current?.close())}
    </dialog>
  );
}

/**
 * Runs an attempt to add or change an account. It ends when the component goes away, because then nobody
 * would see whether it worked.
 */
export function useAttempt<T>(onDone: (result: T) => void) {
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  // Counts attempts, so that an older one that ends late does not count any more.
  const current = useRef(0);
  const running = useRef(false);
  const cancel = () => {
    current.current += 1;
    if (running.current) {
      running.current = false;
      void actionCancelAttempt().catch(() => {});
    }
    setBusy(false);
  };
  useEffect(() => cancel, []);

  const run = (attempt: () => Promise<T>, onError?: (error: ApiError) => boolean) => {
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
  const name = providerNames[provider];
  return (
    <div>
      {children}
      <p className="text-muted-foreground" role={isBusy ? "status" : undefined}>
        {isBusy ? t("add.waiting") : t("add.browserHint", { provider: name })}
      </p>
      <Problem error={error} />
      <Actions>
        <Button variant="outline" onClick={leave.onClick}>
          {leave.label}
        </Button>
        {/* While waiting, this starts over, for a browser window that was closed. */}
        <Button
          autoFocus
          variant={isBusy ? "outline" : "default"}
          onClick={() => run(signIn)}
        >
          {isBusy ? t("add.signInAgain") : t("add.signIn", { provider: name })}
        </Button>
      </Actions>
    </div>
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
  serversHint,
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
  serversHint?: string;
  /** Whether the password must be entered, given the chosen servers. */
  needsPassword: (imap: ServerSettings, smtp: ServerSettings) => boolean;
  passwordHint: (isNeeded: boolean) => string;
  labels: { submit: string; skipOutgoing: string; skipOutgoingHint: string };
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
        start(true);
      }}
    >
      <fieldset disabled={isBusy} className="space-y-3">
        {children}
        <Field
          label={t("add.password")}
          hint={passwordHint(isNeeded)}
          type="password"
          autoFocus
          required={isNeeded}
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
            {serversHint && <p className="text-muted-foreground">{serversHint}</p>}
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
            <p className="mb-2">{labels.skipOutgoingHint}</p>
            <Button variant="outline" size="sm" onClick={() => start(false)}>
              {labels.skipOutgoing}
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
            <Button variant="outline" onClick={leave.onClick}>
              {leave.label}
            </Button>
          )}
          <Button type="submit" disabled={isBusy}>
            {labels.submit}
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

export const inputClass =
  "h-8 w-full min-w-0 rounded-md border bg-background px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50";

export function Field({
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

export function Problem({ error }: { error: ApiError | null }) {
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

export function Actions({ children }: { children: ReactNode }) {
  return <div className="mt-5 flex justify-end gap-2">{children}</div>;
}
