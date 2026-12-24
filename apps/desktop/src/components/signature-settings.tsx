// The signature of an account, in its settings. What is changed counts at once, as for the folders.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";

import { actionSetSignature, apiError, querySignatures } from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import type { SignatureView } from "@/bindings/SignatureView";
import { Check } from "@/components/setting-rows";
import { useI18n } from "@/i18n";
import { keys } from "@/queries";

import { Problem } from "./account-form";
import { useOnLeave } from "./dialog";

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

export function SignatureSettings({ accountId }: { accountId: number }) {
  const { t } = useI18n();
  const [isOpen, setOpen] = useState(false);
  return (
    <details
      className="rounded-group border px-4 py-2"
      onToggle={({ currentTarget }) => setOpen((was) => was || currentTarget.open)}
    >
      <summary className="cursor-pointer rounded-item">{t("signature.title")}</summary>
      {isOpen && <Fields accountId={accountId} />}
    </details>
  );
}

function Fields({ accountId }: { accountId: number }) {
  const all = useQuery({
    queryKey: keys.signatures,
    queryFn: querySignatures,
    // The editor starts with what is true when it opens.
    gcTime: 0,
    staleTime: Infinity,
  });
  const found = all.data?.find((signature) => signature.accountId === accountId);
  if (all.isError) {
    return <Problem error={apiError(all.error)} />;
  }
  const none = { accountId, html: "", inNew: true, inAnswers: true };
  return all.data && <Form initial={found ?? none} />;
}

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
    actionSetSignature(signature).then(
      () => {
        setError(null);
        void client.invalidateQueries({ queryKey: keys.signatures, refetchType: "none" });
      },
      (reason: unknown) => setError(apiError(reason)),
    );
  };
  useEffect(() => {
    const timer = setTimeout(save, SAVE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [value]);
  // The last words were typed just before.
  useOnLeave(save);
  const change = (part: Partial<SignatureView>) => setValue((before) => ({ ...before, ...part }));
  return (
    <div className="mt-2 space-y-2">
      <div className="-mx-2 rounded-group border bg-background focus-within:border-ring">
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
      <div className="-mx-4 divide-y">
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
    </div>
  );
}
