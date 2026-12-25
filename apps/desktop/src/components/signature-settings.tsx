// The signatures of the accounts. What is changed counts at once, as for the folders.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";

import { actionSetSignature, apiError, querySignatures } from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import type { SignatureView } from "@/bindings/SignatureView";
import { Check } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { keys } from "@/queries";

import { Problem } from "./account-form";
import { Actions, Dialog, useOnLeave } from "./dialog";

const SAVE_DELAY_MS = 500;

type Editor = typeof import("@/compose/signature-editor").default;

/**
 * Loads the editor, which most of the time nobody needs here. Not with `Suspense`: that hides and shows
 * what is in it again, and the editor would lose its place in the page for a moment.
 */
function useEditorModule(): Editor | null {
  const [editor, setEditor] = useState<{ component: Editor } | null>(null);
  useEffect(() => {
    let isGone = false;
    void import("@/compose/signature-editor").then((module) => {
      if (!isGone) {
        setEditor({ component: module.default });
      }
    });
    return () => {
      isGone = true;
    };
  }, []);
  return editor?.component ?? null;
}

const useSignatures = () => useQuery({ queryKey: keys.signatures, queryFn: querySignatures });

/** The words of a signature in one line, or `null` if there is none. */
function signatureText(html: string | undefined): string | null {
  if (!html) {
    return null;
  }
  // Nothing in such a document is loaded or run.
  const { body } = new DOMParser().parseFromString(html, "text/html");
  for (const line of body.querySelectorAll("p, br, li, h1, h2, h3, tr, pre, td, th")) {
    line.after(" ");
  }
  // It can consist of a line or an empty table.
  return body.textContent.replace(/\s+/g, " ").trim() || "…";
}

/** What the signature of an account says, and the button that opens it, for a row of settings. */
export function useSignatureRow({ id, email }: Pick<AccountView, "id" | "email">, onEdit: (accountId: number) => void) {
  const { t } = useI18n();
  const { data, error } = useSignatures();
  const text = signatureText(data?.find(({ accountId }) => accountId === id)?.html);
  const label = t(text === null ? "signature.add" : "signature.change", { email });
  return {
    error,
    text: data && (
      <p className="truncate text-xs text-muted-foreground" title={text ?? undefined}>
        {text ?? t("signature.none")}
      </p>
    ),
    button: (
      <Button variant="outline" aria-label={label} title={label} onClick={() => onEdit(id)}>
        {t(text === null ? "signature.addShort" : "settings.changeAccount")}
      </Button>
    ),
  };
}

/** The only place where a signature is written. The settings and windows for writing lead here. */
export function SignatureDialog({ account, onClose }: { account: AccountView; onClose: () => void }) {
  const { t } = useI18n();
  const all = useSignatures();
  const found = all.data?.find((signature) => signature.accountId === account.id);
  const none = { accountId: account.id, html: "", inNew: true, inAnswers: true };
  return (
    <Dialog kind="form" title={t("signature.title")} onClose={onClose}>
      {(close) => (
        <>
          <p className="font-semibold">{account.email}</p>
          {all.data && <Form initial={found ?? none} />}
          <Problem error={all.error && apiError(all.error)} />
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("shortcuts.close")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}

/** It starts with what was true when it opened. */
function Form({ initial }: { initial: SignatureView }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const SignatureEditor = useEditorModule();
  const [value, setValue] = useState(initial);
  const [error, setError] = useState<ApiError | null>(null);
  const saved = useRef(initial);
  const latest = useRef(value);
  latest.current = value;
  const save = () => {
    const signature = latest.current;
    if (signature === saved.current) {
      return;
    }
    saved.current = signature;
    // The settings behind it show it at once.
    client.setQueryData<SignatureView[]>(keys.signatures, (all) => [
      ...(all ?? []).filter(({ accountId }) => accountId !== signature.accountId),
      signature,
    ]);
    actionSetSignature(signature)
      .then(
        () => setError(null),
        (reason: unknown) => setError(apiError(reason)),
      )
      .finally(() => void client.invalidateQueries({ queryKey: keys.signatures }));
  };
  useEffect(() => {
    const timer = setTimeout(save, SAVE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [value]);
  // The last words were typed just before.
  useOnLeave(save);
  const latestSave = useRef(save);
  latestSave.current = save;
  // Another one can take its place, when a window for writing asks for that.
  useEffect(() => () => latestSave.current(), []);
  const change = (part: Partial<SignatureView>) => setValue((before) => ({ ...before, ...part }));
  return (
    <>
      <div className="rounded-group border bg-background focus-within:border-ring">
        {SignatureEditor ? (
          <SignatureEditor
            label={t("signature.text")}
            html={initial.html}
            onChange={(html) => change({ html })}
          />
        ) : (
          <div className="h-28" />
        )}
      </div>
      <div className="divide-y rounded-group border">
        <Check
          label={t("signature.inNew")}
          checked={value.inNew}
          onChange={(inNew) => change({ inNew })}
        />
        <Check
          label={t("signature.inAnswers")}
          checked={value.inAnswers}
          onChange={(inAnswers) => change({ inAnswers })}
        />
      </div>
      <Problem error={error} />
    </>
  );
}
