// The Colimail account of the user, which is not one for mail. Nothing else depends on it, and it is
// only mentioned in the settings.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type FormEvent } from "react";

import {
  actionCancelSignIn,
  actionDeleteUser,
  actionOpenLink,
  actionRequestCode,
  actionSignInWithCode,
  actionSignInWithGoogle,
  actionSignOut,
  apiError,
  queryUserSession,
} from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import { Field, Problem, useAttempt } from "@/components/account-form";
import { Actions, Dialog, ErrorText, useFocusBack } from "@/components/dialog";
import { ErrorRow, Group, Hint, Row } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { useSecondsUntil } from "@/countdown";
import { errorMessage, useI18n, type Locale } from "@/i18n";
import { keys } from "@/queries";

/** Sent when somebody may have signed in or out. */
export const USER_EVENT = "user-session";

const PRIVACY: Record<Locale, string> = {
  en: "https://colimail.net/privacy/",
  zh: "https://colimail.net/cn/privacy/",
};

const CODE_LENGTH = 6;
/** The server sends one code per minute to an address, and takes it for an hour. */
const RESEND_SECONDS = 60;
const CODE_LIFETIME_MS = 60 * 60 * 1000;

/** What a dialog is open about. */
export type UserQuestion = { kind: "sign-in" } | { kind: "delete"; email: string };

type Sent = { email: string; at: number };

/**
 * The codes that were sent and not used, the last one at the end. They outlive the dialog, because
 * the message may have to be read in the window behind it.
 */
const codes = new Map<string, Sent>();

const sameFor = (email: string) => email.trim().toLowerCase();

function remember(email: string): Sent {
  const sent = { email: email.trim(), at: Date.now() };
  codes.delete(sameFor(email));
  codes.set(sameFor(email), sent);
  return sent;
}

function lastCode(): Sent | null {
  const last = [...codes.values()].at(-1);
  return last && Date.now() - last.at < CODE_LIFETIME_MS ? last : null;
}

/** After this, the next sign-in starts with the address. */
export function forgetCodes(): void {
  codes.clear();
}

function useUserSession() {
  const client = useQueryClient();
  useEffect(() => {
    const refresh = () => void client.invalidateQueries({ queryKey: keys.userSession });
    const unlisten = listen(USER_EVENT, refresh);
    // The window says so itself if it cannot listen.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [client]);
  return useQuery({ queryKey: keys.userSession, queryFn: queryUserSession });
}

/** The group in the settings. The parent renders the dialogs, on top of them. */
export function UserAccount({
  question,
  onAsk,
}: {
  question: UserQuestion | null;
  onAsk: (question: UserQuestion) => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const { data, error } = useUserSession();
  const [failure, setFailure] = useState<unknown>(null);
  const buttons = useRef<HTMLDivElement>(null);
  const state = data?.state;
  const before = useRef<typeof state>(undefined);
  const isAsking = question !== null;
  useEffect(() => {
    const isFirst = before.current === undefined;
    before.current = state;
    // The button that was used may have been replaced.
    if (!isFirst && !isAsking && document.activeElement === document.body) {
      buttons.current?.querySelector("button")?.focus();
    }
  }, [state, isAsking]);
  const signOut = () => {
    setFailure(null);
    actionSignOut()
      .catch(setFailure)
      .finally(() => void client.invalidateQueries({ queryKey: keys.userSession }));
  };
  const problem = failure ?? error;
  return (
    <Group title={t("user.title")}>
      <Row
        controls={buttons}
        text={data?.state === "signed_in" && <p>{data.email}</p>}
        hint={data?.state === "signed_out" && <Hint>{t("user.hint")}</Hint>}
      >
        {data?.state === "signed_out" && (
          <Button key="in" variant="outline" onClick={() => onAsk({ kind: "sign-in" })}>
            {t("user.signIn")}
          </Button>
        )}
        {data?.state === "signed_in" && (
          <>
            <Button key="out" variant="outline" onClick={signOut}>
              {t("user.signOut")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => onAsk({ kind: "delete", email: data.email })}
            >
              {t("user.delete")}
            </Button>
          </>
        )}
      </Row>
      <ErrorRow>{problem ? errorMessage(t, problem) : null}</ErrorRow>
    </Group>
  );
}

export function SignInDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  return (
    <Dialog kind="form" title={t("user.signInTitle")} onClose={onClose}>
      {(close) => <SignIn close={close} />}
    </Dialog>
  );
}

function SignIn({ close }: { close: () => void }) {
  const client = useQueryClient();
  const { data } = useUserSession();
  const [email, setEmail] = useState("");
  const [sent, setSent] = useState(lastCode);
  const isSignedIn = data?.state === "signed_in";
  const done = () => {
    forgetCodes();
    void client.invalidateQueries({ queryKey: keys.userSession });
    close();
  };
  // Also if that was too late to be cancelled.
  useEffect(() => {
    if (isSignedIn) {
      done();
    }
  }, [isSignedIn]);
  return sent ? (
    <CodeStep
      sent={sent}
      onSent={setSent}
      onChangeEmail={() => {
        setEmail(sent.email);
        setSent(null);
      }}
      onDone={done}
      onCancel={close}
    />
  ) : (
    <AddressStep email={email} onEmail={setEmail} onSent={setSent} onDone={done} onCancel={close} />
  );
}

/** Signs in, or sends a code. What was going on before is cancelled. */
function useSignIn(onSent: (sent: Sent) => void, onDone: () => void) {
  const { run, ...attempt } = useAttempt(
    (sent: Sent | null) => (sent ? onSent(sent) : onDone()),
    actionCancelSignIn,
  );
  const start = (work: () => Promise<Sent | null>, onError?: (error: ApiError) => boolean) =>
    run(async (isWanted) => {
      await actionCancelSignIn();
      // Nothing may begin after the dialog was closed.
      return isWanted() ? work() : null;
    }, onError);
  const requestCode = (email: string) =>
    start(async () => {
      try {
        await actionRequestCode(email);
      } catch (reason) {
        const error = apiError(reason);
        throw error.code === "sign_in_failed" ? { ...error, code: "sign_in_mail_not_sent" } : error;
      }
      return remember(email);
    });
  const signIn = (work: () => Promise<void>, onError?: (error: ApiError) => boolean) =>
    start(() => work().then(() => null), onError);
  return { ...attempt, requestCode, signIn };
}

function AddressStep({
  email,
  onEmail,
  onSent,
  onDone,
  onCancel,
}: {
  email: string;
  onEmail: (email: string) => void;
  onSent: (sent: Sent) => void;
  onDone: () => void;
  onCancel: () => void;
}) {
  const { t, locale } = useI18n();
  const { isBusy, error, requestCode, signIn } = useSignIn(onSent, onDone);
  const [inBrowser, setInBrowser] = useState(false);
  const [linkError, setLinkError] = useState<ApiError | null>(null);
  const formId = useId();
  const isWaiting = isBusy && inBrowser;
  const isSending = isBusy && !inBrowser;
  useFocusBack(isSending);
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (isSending) {
      return;
    }
    setLinkError(null);
    const known = codes.get(sameFor(email));
    if (known && Date.now() - known.at < RESEND_SECONDS * 1000) {
      // The server would not send another one yet.
      onSent(known);
      return;
    }
    setInBrowser(false);
    requestCode(email);
  };
  return (
    // Rust checks the address, with a message in the language of the interface.
    <form id={formId} noValidate className="space-y-3" aria-busy={isSending} onSubmit={submit}>
      <Button
        variant="outline"
        className="w-full"
        disabled={isSending}
        onClick={() => {
          setLinkError(null);
          setInBrowser(true);
          signIn(actionSignInWithGoogle);
        }}
      >
        {/* While waiting, this starts over, for a browser window that was closed. */}
        {isWaiting ? t("add.signInAgain") : t("user.google")}
      </Button>
      {isWaiting && (
        <p role="status" className="text-muted-foreground">
          {t("add.waiting")}
        </p>
      )}
      <Field
        label={t("add.address")}
        type="email"
        // After a code was sent to another one. At first, the dialog chooses.
        autoFocus
        autoComplete="off"
        spellCheck={false}
        readOnly={isSending}
        value={email}
        onChange={(event) => onEmail(event.target.value)}
      />
      <Problem error={error ?? linkError} />
      <Actions>
        <Button
          variant="ghost"
          className="mr-auto -ml-3.5"
          title={PRIVACY[locale]}
          onClick={() => {
            setLinkError(null);
            actionOpenLink(PRIVACY[locale]).catch((reason) => setLinkError(apiError(reason)));
          }}
        >
          {t("user.privacy")}
        </Button>
        <Button variant="outline" onClick={onCancel}>
          {t("confirm.cancel")}
        </Button>
        <Button type="submit" form={formId} disabled={isSending}>
          {t("user.sendCode")}
        </Button>
      </Actions>
    </form>
  );
}

/** What people copy can have spaces, hyphens or words around it, or the wide digits of Chinese. */
const digitsIn = (text: string) =>
  text.normalize("NFKC").replace(/\D/g, "").slice(0, CODE_LENGTH);

function CodeStep({
  sent,
  onSent,
  onChangeEmail,
  onDone,
  onCancel,
}: {
  sent: Sent;
  onSent: (sent: Sent) => void;
  onChangeEmail: () => void;
  onDone: () => void;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  const [code, setCode] = useState("");
  const field = useRef<HTMLDivElement>(null);
  const formId = useId();
  const select = () => {
    const input = field.current?.querySelector("input");
    input?.focus();
    input?.select();
  };
  const { isBusy, error, requestCode, signIn } = useSignIn((next) => {
    setCode("");
    onSent(next);
  }, onDone);
  const left = useSecondsUntil(sent.at + RESEND_SECONDS * 1000, RESEND_SECONDS);
  const send = (digits: string) => {
    if (digits.length === CODE_LENGTH && !isBusy) {
      signIn(
        () => actionSignInWithCode(sent.email, digits),
        () => {
          // What is typed next replaces it.
          select();
          return false;
        },
      );
    }
  };
  return (
    <form
      id={formId}
      noValidate
      className="space-y-3"
      aria-busy={isBusy}
      onSubmit={(event) => {
        event.preventDefault();
        send(code);
      }}
    >
      <p role="status">{t("user.sentTo", { email: sent.email })}</p>
      <div ref={field}>
        {/* No `maxLength`, which would cut off a pasted code with spaces. */}
        <Field
          label={t("user.code")}
          autoFocus
          inputMode="numeric"
          autoComplete="one-time-code"
          spellCheck={false}
          className="tracking-widest tabular-nums"
          readOnly={isBusy}
          value={code}
          onChange={(event) => {
            const digits = digitsIn(event.target.value);
            setCode(digits);
            if (digits !== code) {
              send(digits);
            }
          }}
        />
      </div>
      <div className="flex flex-wrap gap-2">
        <Button
          variant="outline"
          size="sm"
          className="tabular-nums"
          disabled={isBusy || left > 0}
          onClick={() => {
            // This button cannot be used for a while.
            select();
            requestCode(sent.email);
          }}
        >
          {left > 0 ? t("user.resendIn", { count: left }) : t("user.resend")}
        </Button>
        <Button variant="outline" size="sm" disabled={isBusy} onClick={onChangeEmail}>
          {t("user.changeEmail")}
        </Button>
      </div>
      <Problem error={error} />
      <Actions>
        <Button variant="outline" onClick={onCancel}>
          {t("confirm.cancel")}
        </Button>
        <Button type="submit" form={formId} disabled={isBusy || code.length < CODE_LENGTH}>
          {t("user.signIn")}
        </Button>
      </Actions>
    </form>
  );
}

export function DeleteUserDialog({ email, onClose }: { email: string; onClose: () => void }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | null>(null);
  useFocusBack(isBusy);
  // The server has ended the session, so it takes a new sign-in first.
  const isOver = error?.code === "signed_out";
  const remove = (close: () => void) => {
    setBusy(true);
    setError(null);
    actionDeleteUser()
      .then(close, (reason: unknown) => setError(apiError(reason)))
      .finally(() => {
        setBusy(false);
        void client.invalidateQueries({ queryKey: keys.userSession });
      });
  };
  return (
    <Dialog title={t("user.deleteTitle", { email })} onClose={onClose}>
      {(close) => (
        <>
          <p>{t("user.deleteHint")}</p>
          {error && (
            <ErrorText>
              {error.code === "sign_in_failed" ? t("user.deleteFailed") : errorMessage(t, error)}
            </ErrorText>
          )}
          <Actions>
            {isBusy && (
              <span role="status" className="mr-auto text-muted-foreground">
                {t("user.deleting")}
              </span>
            )}
            {/* The harmless button has the focus. It does not stop what has begun. */}
            <Button variant="outline" onClick={close}>
              {isBusy || isOver ? t("add.close") : t("confirm.cancel")}
            </Button>
            {!isOver && (
              <Button variant="destructive" disabled={isBusy} onClick={() => remove(close)}>
                {t("user.delete")}
              </Button>
            )}
          </Actions>
        </>
      )}
    </Dialog>
  );
}
