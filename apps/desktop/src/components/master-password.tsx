// The master password: the forms that take it (DESIGN.md section 7). What is typed is only in the
// input elements, never in the state of React or in a query, and they are emptied when it is sent.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";

import {
  actionChangeMasterPassword,
  actionRemoveMasterPassword,
  actionSetMasterPassword,
  apiError,
  queryProtection,
} from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import { Field } from "@/components/account-form";
import { Actions, Dialog, ErrorText } from "@/components/dialog";
import { ErrorRow, Row } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";

/** The same as in `vault.rs`, which checks it again. */
const SHORTEST = 8;

export function useProtection() {
  return useQuery({ queryKey: keys.protection, queryFn: queryProtection, staleTime: Infinity });
}

/** How many seconds the user has to wait after wrong passwords, counted down. */
function useWait(): number {
  const { data, dataUpdatedAt } = useProtection();
  const end = data?.waitSeconds ? dataUpdatedAt + data.waitSeconds * 1000 : 0;
  const [now, setNow] = useState(() => Date.now());
  const isWaiting = end > now;
  useEffect(() => {
    if (end <= Date.now()) {
      return;
    }
    const timer = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(timer);
  }, [end, isWaiting]);
  // Until the next tick, `now` can be older than the answer.
  return Math.min(Math.max(0, Math.ceil((end - now) / 1000)), data?.waitSeconds ?? 0);
}

/**
 * A form with fields for passwords. `submit` gets what is in them, in their order.
 *
 * The fields are not controlled, so that React never has the passwords.
 */
export function PasswordForm({
  id,
  fields,
  check,
  submit,
  onDone,
  onRefused,
  children,
}: {
  /** For buttons that are not inside of the form in the page. */
  id?: string;
  fields: { label: string; hint?: string; isNew?: boolean }[];
  /** Says what is wrong before anything is sent. */
  check?: (values: string[]) => string | null;
  submit: (values: string[]) => Promise<void>;
  onDone: () => void;
  /** Called after everything else when `submit` has failed. */
  onRefused?: (error: ApiError) => void;
  /** The buttons. */
  children: (isBusy: boolean) => ReactNode;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const form = useRef<HTMLFormElement>(null);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<ApiError | string | null>(null);
  const wait = useWait();

  const inputs = () => [...(form.current?.querySelectorAll("input") ?? [])];
  const start = () => {
    if (isBusy || wait > 0) {
      return;
    }
    const all = inputs();
    const values = all.map((input) => input.value);
    const problem = values.includes("") ? t("error.empty_password") : (check?.(values) ?? null);
    if (problem !== null) {
      setError(problem);
      all[Math.max(0, values.indexOf(""))]?.focus();
      return;
    }
    for (const input of all) {
      input.value = "";
    }
    setError(null);
    setBusy(true);
    submit(values).then(
      () => {
        setBusy(false);
        onDone();
      },
      (reason: unknown) => {
        setBusy(false);
        setError(apiError(reason));
        // It knows how long to wait now.
        void client.invalidateQueries({ queryKey: keys.protection });
        inputs()[0]?.focus();
        onRefused?.(apiError(reason));
      },
    );
  };

  return (
    <form
      ref={form}
      id={id}
      className="space-y-3"
      aria-busy={isBusy}
      onSubmit={(event) => {
        event.preventDefault();
        start();
      }}
    >
      {fields.map(({ label, hint, isNew }, index) => (
        <Field
          key={label}
          type="password"
          label={label}
          hint={hint}
          autoFocus={index === 0}
          readOnly={isBusy}
          autoComplete={isNew ? "new-password" : "current-password"}
        />
      ))}
      {error !== null && (
        <ErrorText>{typeof error === "string" ? error : errorMessage(t, error)}</ErrorText>
      )}
      {/* Not announced every second. */}
      {wait > 0 && <p>{t("master.wait", { count: wait })}</p>}
      {children(isBusy || wait > 0)}
    </form>
  );
}

type Change = "set" | "change" | "remove";

/** The rows about the password in the settings. The dialogs forget everything when they close. */
export function MasterPassword() {
  const { t } = useI18n();
  const client = useQueryClient();
  const [change, setChange] = useState<Change | null>(null);
  const { data, error } = useProtection();
  const has = data?.hasPassword;
  // The button that has opened the dialog may be another one now.
  const buttons = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (document.activeElement === document.body) {
      buttons.current?.querySelector("button")?.focus();
    }
  }, [has]);
  return (
    <>
      <Row
        controls={buttons}
        text={has !== undefined && <p>{t(has ? "master.isSet" : "master.isNotSet")}</p>}
      >
        {has === false && (
          <Button variant="outline" onClick={() => setChange("set")}>
            {t("master.set")}
          </Button>
        )}
        {has === true && (
          <>
            <Button variant="outline" onClick={() => setChange("change")}>
              {t("master.change")}
            </Button>
            <Button variant="outline" onClick={() => setChange("remove")}>
              {t("master.remove")}
            </Button>
          </>
        )}
        {change !== null && (
          <ChangeDialog
            change={change}
            onClose={() => {
              setChange(null);
              void client.invalidateQueries({ queryKey: keys.protection });
            }}
          />
        )}
      </Row>
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </>
  );
}

function ChangeDialog({ change, onClose }: { change: Change; onClose: () => void }) {
  const { t } = useI18n();
  const formId = useId();
  const current = { label: t("master.current") };
  const chosen = [
    { label: t("master.new"), hint: t("master.newHint"), isNew: true },
    { label: t("master.repeat"), isNew: true },
  ];
  const checkNew = (values: string[]) => {
    const [first = "", second] = values.slice(-2);
    // As Rust counts them.
    if ([...first.normalize("NFC")].length < SHORTEST) {
      return t("error.password_too_short");
    }
    return first === second ? null : t("master.mismatch");
  };
  const forms = {
    set: {
      title: t("master.setTitle"),
      confirm: t("master.setConfirm"),
      fields: chosen,
      check: checkNew,
      submit: ([password = ""]: string[]) => actionSetMasterPassword(password),
    },
    change: {
      title: t("master.changeTitle"),
      confirm: t("master.changeConfirm"),
      fields: [current, ...chosen],
      check: checkNew,
      submit: ([old = "", password = ""]: string[]) => actionChangeMasterPassword(old, password),
    },
    remove: {
      title: t("master.removeTitle"),
      confirm: t("master.removeConfirm"),
      fields: [current],
      check: undefined,
      submit: ([old = ""]: string[]) => actionRemoveMasterPassword(old),
    },
  };
  const { title, confirm, fields, check, submit } = forms[change];
  return (
    <Dialog title={title} onClose={onClose}>
      {(close) => (
        <>
          {change === "set" && (
            <ul className="list-disc space-y-1 pl-5">
              <li>{t("master.warnStart")}</li>
              <li>{t("master.warnForgotten")}</li>
              <li>{t("master.warnCopies")}</li>
            </ul>
          )}
          {change === "remove" && <p>{t("master.removeText")}</p>}
          <PasswordForm id={formId} fields={fields} check={check} submit={submit} onDone={close}>
            {(isBusy) => (
              <Actions>
                <Button variant="outline" onClick={close}>
                  {t("confirm.cancel")}
                </Button>
                <Button type="submit" form={formId} disabled={isBusy}>
                  {confirm}
                </Button>
              </Actions>
            )}
          </PasswordForm>
        </>
      )}
    </Dialog>
  );
}
