// The window for writing a message.
import { listen } from "@tauri-apps/api/event";
import { useQuery } from "@tanstack/react-query";
import { EditorContent } from "@tiptap/react";
import { Inbox, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";

import {
  actionDiscardComposition,
  actionSetUnfinished,
  actionShowMailbox,
  queryAccounts,
  queryComposition,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import { Dialog } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { keys } from "@/queries";
import { isMac, movePaneFocus, useShortcuts } from "@/shortcuts";

import { EditLink } from "./edit-link";
import { MAX_PICTURE_BYTES, MAX_TOTAL_BYTES } from "./images";
import { NO_RECIPIENTS, RecipientField, type RecipientDraft } from "./recipient-field";
import { Toolbar } from "./toolbar";
import { useBody, type PictureNotice } from "./use-body";

/** Sent by `compose_window.rs` when the window should close but something would be lost. */
export const CLOSE_EVENT = "compose-close";

const FIELDS = ["to", "cc", "bcc"] as const;
type Field = (typeof FIELDS)[number];

const isUsed = ({ list, text }: RecipientDraft) => list.length > 0 || text.trim() !== "";

export function Compose() {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts }).data;
  const start = useQuery({
    queryKey: ["composition"],
    queryFn: queryComposition,
    staleTime: Number.POSITIVE_INFINITY,
  }).data;
  /** The account that the user chose here. */
  const [chosenId, setChosenId] = useState<number | null>(null);
  const [recipients, setRecipients] = useState<Record<Field, RecipientDraft>>({
    to: NO_RECIPIENTS,
    cc: NO_RECIPIENTS,
    bcc: NO_RECIPIENTS,
  });
  const [showsCopies, setShowsCopies] = useState(false);
  const [subject, setSubject] = useState("");
  const body = useBody(t("compose.body"));
  const [isLinking, setLinking] = useState(false);
  const [isAsking, setAsking] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const ccField = useRef<HTMLInputElement>(null);
  const toField = useRef<HTMLInputElement>(null);

  const wantedId = chosenId ?? start?.accountId ?? null;
  const wanted = accounts?.find(({ id }) => id === wantedId);
  const account = wanted ?? accounts?.[0];
  const isAccountGone = accounts !== undefined && wantedId !== null && wanted === undefined;

  const isUnfinished =
    FIELDS.some((field) => isUsed(recipients[field])) || subject.trim() !== "" || !body.isEmpty;
  useEffect(() => {
    // Rust decides whether the window may close, even if this page does not respond.
    actionSetUnfinished(isUnfinished).catch(setError);
    if (!isUnfinished) {
      return;
    }
    // Rust does not see when the page is loaded again.
    const onLeave = (event: BeforeUnloadEvent) => event.preventDefault();
    window.addEventListener("beforeunload", onLeave);
    return () => window.removeEventListener("beforeunload", onLeave);
  }, [isUnfinished]);
  useEffect(() => {
    const unlisten = listen(CLOSE_EVENT, () => setAsking(true));
    unlisten.catch(setError);
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, []);

  const name = subject.trim() || t("compose.title");
  useEffect(() => {
    document.title = `${name} – Colimail`;
  }, [name]);
  useEffect(() => toField.current?.focus(), []);
  useEffect(() => {
    if (showsCopies) {
      ccField.current?.focus();
    }
  }, [showsCopies]);
  useOnlyEditorDrops();
  useShortcuts({
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
  });

  const discard = () => {
    // Nothing may ask again, neither Rust nor the browser.
    actionDiscardComposition().catch(setError);
  };
  const onKeyDown = (event: KeyboardEvent) => {
    const isLinkKey =
      event.key.toLowerCase() === "k" && (isMac ? event.metaKey : event.ctrlKey) && !event.altKey;
    if (isLinkKey && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      setLinking(true);
    }
  };
  const field = (id: Field) => (
    <RecipientField
      label={t(`compose.${id}`)}
      value={recipients[id]}
      input={id === "to" ? toField : id === "cc" ? ccField : undefined}
      onChange={(change) => setRecipients((all) => ({ ...all, [id]: change(all[id]) }))}
    />
  );

  return (
    <div className="flex h-full flex-col">
      {/* There is no way to send or save yet, which must not be a surprise at the end. */}
      <p role="note" className="border-b bg-muted px-4 py-1.5 text-muted-foreground">
        {t("compose.interim")}
      </p>
      {error !== null && (
        <p role="alert" className="border-b px-4 py-1.5 text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
      <header data-pane="" tabIndex={-1} aria-label={t("compose.fields")} className="outline-none">
        <div className="flex items-center gap-2 border-b px-4 py-1">
          <Sender
            accounts={accounts ?? []}
            account={account}
            isAccountGone={isAccountGone}
            onChange={setChosenId}
          />
          <Button
            variant="ghost"
            size="icon"
            aria-label={t("compose.showMailbox")}
            title={t("compose.showMailbox")}
            onClick={() => void actionShowMailbox().catch(setError)}
          >
            <Inbox />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label={t("compose.discard")}
            title={t("compose.discard")}
            onClick={() => (isUnfinished ? setAsking(true) : discard())}
          >
            <Trash2 />
          </Button>
        </div>
        <div className="relative">
          {field("to")}
          {!showsCopies && (
            <Button
              variant="ghost"
              size="sm"
              className="absolute top-1 right-4 bg-background"
              onClick={() => setShowsCopies(true)}
            >
              {t("compose.showCopies")}
            </Button>
          )}
        </div>
        {showsCopies && field("cc")}
        {showsCopies && field("bcc")}
        <label className="flex items-center gap-2 border-b px-4 py-1">
          <span className="w-14 shrink-0 text-muted-foreground">{t("compose.subject")}</span>
          <input
            type="text"
            value={subject}
            className="h-7 min-w-0 flex-1 bg-transparent outline-none"
            onChange={(event) => setSubject(event.target.value)}
          />
        </label>
      </header>
      <main
        data-pane=""
        tabIndex={-1}
        aria-label={t("compose.body")}
        className="flex min-h-0 flex-1 flex-col outline-none"
        onKeyDown={onKeyDown}
      >
        <Toolbar
          editor={body.editor}
          onLink={() => setLinking(true)}
          onPictures={body.addPictures}
        />
        {body.notice && <Notice notice={body.notice} onDismiss={body.dismissNotice} />}
        <EditorContent
          editor={body.editor}
          className="relative min-h-0 flex-1 overflow-y-auto"
        />
      </main>
      {isLinking && <EditLink editor={body.editor} onClose={() => setLinking(false)} />}
      {isAsking && (
        <Dialog title={t("discard.title")} onClose={() => setAsking(false)}>
          {(close) => (
            <>
              <p>{t("discard.text")}</p>
              <div className="mt-4 flex justify-end gap-2">
                {/* First, so that it has the focus and Enter does no harm. */}
                <Button variant="outline" onClick={close}>
                  {t("discard.cancel")}
                </Button>
                <Button variant="destructive" onClick={discard}>
                  {t("discard.confirm")}
                </Button>
              </div>
            </>
          )}
        </Dialog>
      )}
    </div>
  );
}

function Sender({
  accounts,
  account,
  isAccountGone,
  onChange,
}: {
  accounts: readonly AccountView[];
  account: AccountView | undefined;
  isAccountGone: boolean;
  onChange: (id: number) => void;
}) {
  const { t } = useI18n();
  return (
    <label className="flex min-w-0 flex-1 items-center gap-2">
      <span className="w-14 shrink-0 text-muted-foreground">{t("compose.from")}</span>
      <select
        value={account?.id ?? ""}
        className="h-7 min-w-0 rounded-md border bg-background px-1 outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onChange={(event) => onChange(Number(event.target.value))}
      >
        {accounts.map(({ id, email, displayName }) => (
          <option key={id} value={id}>
            {displayName ? `${displayName} <${email}>` : email}
          </option>
        ))}
      </select>
      {isAccountGone && (
        <span role="alert" className="text-destructive">
          {t("compose.accountGone")}
        </span>
      )}
    </label>
  );
}

const PICTURE_ERRORS: Record<string, MessageKey> = {
  not_a_picture: "error.not_a_picture",
  picture_too_large: "error.picture_too_large",
  pictures_too_large: "picture.totalTooLarge",
};

function Notice({ notice, onDismiss }: { notice: PictureNotice; onDismiss: () => void }) {
  const { t } = useI18n();
  let text: string;
  if (notice.kind === "dropped") {
    text = t("picture.dropped", { count: notice.count });
  } else {
    const key = PICTURE_ERRORS[notice.code];
    const megabytes = (bytes: number) => bytes / 1024 / 1024;
    const reason = key
      ? t(key, { max: megabytes(MAX_PICTURE_BYTES), total: megabytes(MAX_TOTAL_BYTES) })
      : errorMessage(t, notice.code);
    text = notice.name === "" ? reason : `${notice.name}: ${reason}`;
  }
  return (
    <div role="alert" className="flex items-center gap-2 border-b bg-muted px-4 py-1">
      <p className="min-w-0 flex-1 break-words">{text}</p>
      <Button
        variant="ghost"
        size="icon"
        aria-label={t("picture.dismiss")}
        title={t("picture.dismiss")}
        onClick={onDismiss}
      >
        <X />
      </Button>
    </div>
  );
}

/** Dropping a file next to the text must not open it instead of the page. */
function useOnlyEditorDrops() {
  useEffect(() => {
    const onDrag = (event: DragEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      const isField = target?.closest("input, .ProseMirror");
      const hasFiles = event.dataTransfer?.types.includes("Files");
      if (!isField || (hasFiles && !target?.closest(".ProseMirror"))) {
        event.preventDefault();
        if (event.dataTransfer) {
          event.dataTransfer.dropEffect = "none";
        }
      }
    };
    // The menu of the browser for the page itself can load it again.
    const onMenu = (event: MouseEvent) => {
      const target = event.target instanceof Element ? event.target : null;
      if (!target?.closest("input, .ProseMirror")) {
        event.preventDefault();
      }
    };
    window.addEventListener("dragover", onDrag);
    window.addEventListener("drop", onDrag);
    window.addEventListener("contextmenu", onMenu);
    return () => {
      window.removeEventListener("dragover", onDrag);
      window.removeEventListener("drop", onDrag);
      window.removeEventListener("contextmenu", onMenu);
    };
  }, []);
}
