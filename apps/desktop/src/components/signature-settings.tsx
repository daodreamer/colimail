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
import { TextField, wordsOf } from "./text-field";

const SAVE_DELAY_MS = 500;

const useSignatures = () => useQuery({ queryKey: keys.signatures, queryFn: querySignatures });

/** A row of settings with the signature of an account and the button that opens it. */
export function useSignatureRow({ id, email }: Pick<AccountView, "id" | "email">, onEdit: (accountId: number) => void) {
  const { t } = useI18n();
  const { data, error } = useSignatures();
  const text = wordsOf(data?.find(({ accountId }) => accountId === id)?.html);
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

/** The only place where a signature is written. */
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
      <TextField
        label={t("signature.text")}
        html={initial.html}
        takesFocus
        onChange={(html) => change({ html })}
      />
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
