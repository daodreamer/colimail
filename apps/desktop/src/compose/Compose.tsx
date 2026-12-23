// The window for writing a message.
import { listen } from "@tauri-apps/api/event";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { EditorContent } from "@tiptap/react";
import { Inbox, Paperclip, Send, Trash2, X } from "lucide-react";
import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { flushSync } from "react-dom";

import {
  actionCloseComposition,
  actionDiscardComposition,
  actionSaveDraft,
  actionSendComposition,
  actionShowMailbox,
  queryAccounts,
  queryComposition,
  queryDraftState,
  queryQuote,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import type { ComposeStart } from "@/bindings/ComposeStart";
import type { DraftAttachment } from "@/bindings/DraftAttachment";
import type { DraftContent } from "@/bindings/DraftContent";
import type { DraftState } from "@/bindings/DraftState";
import { Dialog } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { fileSize } from "@/format";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { keys } from "@/queries";
import { isMac, movePaneFocus, useShortcuts } from "@/shortcuts";

import { EditLink } from "./edit-link";
import { MAX_PICTURE_BYTES, MAX_TOTAL_BYTES } from "./images";
import { NO_RECIPIENTS, RecipientField, type RecipientDraft } from "./recipient-field";
import { Quote, quoteIntro } from "./quote";
import { Saver, type SaveStatus } from "./saver";
import { Toolbar } from "./toolbar";
import { EMPTY_BODY, useBody, type PictureNotice } from "./use-body";

/** Sent by `compose_window.rs` when the window should close. */
export const CLOSE_EVENT = "compose-close";
/** While a draft is being downloaded, in case the event about it came too early. */
const ASK_AGAIN_MS = 2000;

const FIELDS = ["to", "cc", "bcc"] as const;
type Field = (typeof FIELDS)[number];
type Start = Exclude<ComposeStart, { kind: "downloading" }>;

const SEND_KEY = isMac ? "⌘↩" : "Ctrl+Enter";

const isUsed = ({ list, text }: RecipientDraft) => list.length > 0 || text.trim() !== "";
const copy = ({ list, text }: RecipientDraft) => ({ list: [...list], text });

/** Shows the message once everything is known that it starts with. */
export function Compose() {
  const { t } = useI18n();
  const accounts = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts }).data;
  const composition = useQuery({
    queryKey: ["composition"],
    queryFn: queryComposition,
    staleTime: Number.POSITIVE_INFINITY,
    refetchInterval: ({ state }) => (state.data?.kind === "downloading" ? ASK_AGAIN_MS : false),
  });
  const start = composition.data;
  const messageId = start?.kind === "downloading" ? start.messageId : 0;
  // Set by `applyEvent`; never fetched.
  const failure = useQuery<ApiError | null>({
    queryKey: keys.downloadError(messageId),
    queryFn: () => null,
    enabled: false,
  }).data;
  const isReady = accounts !== undefined && start !== undefined && start.kind !== "downloading";
  useEffect(() => {
    if (isReady) {
      return;
    }
    // Nothing can be lost yet.
    return onClose(() => void actionCloseComposition().catch(() => {}));
  }, [isReady]);
  if (isReady) {
    return <Message start={start} accounts={accounts} />;
  }
  const error = composition.error ?? failure;
  return (
    <div className="p-4">
      {error ? (
        <p role="alert" className="text-destructive">
          {t("compose.openFailed", { reason: errorMessage(t, error) })}
        </p>
      ) : (
        <p role="status" className="text-muted-foreground">
          {t(start?.kind === "downloading" ? "reader.downloading" : "compose.opening")}
        </p>
      )}
    </div>
  );
}

/** Calls `work` when the window should close, until the returned function is called. */
function onClose(work: () => void): () => void {
  const unlisten = listen(CLOSE_EVENT, work);
  return () => {
    unlisten.then(
      (stop) => stop(),
      () => {},
    );
  };
}

function Message({ start, accounts }: { start: Start; accounts: readonly AccountView[] }) {
  const { t, locale } = useI18n();
  const client = useQueryClient();
  const draft = start.kind === "draft" ? start : null;
  /** The account that the user chose here. */
  const [chosenId, setChosenId] = useState<number | null>(null);
  const [recipients, setRecipients] = useState<Record<Field, RecipientDraft>>({
    to: draft?.content.to ?? NO_RECIPIENTS,
    cc: draft?.content.cc ?? NO_RECIPIENTS,
    bcc: draft?.content.bcc ?? NO_RECIPIENTS,
  });
  const [showsCopies, setShowsCopies] = useState(
    draft !== null && (isUsed(draft.content.cc) || isUsed(draft.content.bcc)),
  );
  const [subject, setSubject] = useState(draft?.content.subject ?? "");
  /** What is said about the quoted message, or `null` to leave that message out. */
  const [intro, setIntro] = useState(() =>
    draft?.isNew && draft.origin
      ? quoteIntro(draft.origin, locale)
      : (draft?.content.quoteIntro ?? null),
  );
  /** What it was before the user has left the message out. */
  const lastIntro = useRef(intro);
  const [removedFiles, setRemovedFiles] = useState<readonly string[]>([]);
  const attachments = (draft?.attachments ?? []).filter(({ id }) => !removedFiles.includes(id));
  // Counts the changes of the text, which the editor keeps.
  const [textVersion, setTextVersion] = useState(0);
  const body = useBody(
    t("compose.body"),
    draft
      ? { html: draft.content.html, isRaw: draft.isRaw, pictures: draft.pictures }
      : EMPTY_BODY,
    () => setTextVersion((version) => version + 1),
  );
  const [isLinking, setLinking] = useState(false);
  const [question, setQuestion] = useState<"discard" | "close" | "subject" | null>(null);
  const [isSending, setSending] = useState(false);
  const isBusy = useRef(false);
  const [error, setError] = useState<unknown>(null);
  const ccField = useRef<HTMLInputElement>(null);
  const toField = useRef<HTMLInputElement>(null);
  const hasAskedForCopies = useRef(false);

  const startId = start.kind === "draft" ? start.content.accountId : start.accountId;
  const wantedId = chosenId ?? startId;
  const wanted = accounts.find(({ id }) => id === wantedId);
  const account = wanted ?? accounts[0];
  const isAccountGone = wantedId !== null && wanted === undefined;
  const accountId = account?.id ?? 0;

  const read = (): DraftContent => ({
    accountId,
    to: copy(recipients.to),
    cc: copy(recipients.cc),
    bcc: copy(recipients.bcc),
    subject,
    html: body.editor.getHTML(),
    quoteIntro: intro,
    removedFiles: [...removedFiles],
  });
  const latest = useRef(read);
  latest.current = read;
  const [status, setStatus] = useState<SaveStatus>({ kind: "unchanged" });
  const state = useQuery({ queryKey: keys.draftState, queryFn: queryDraftState }).data;
  const [saver] = useState(
    () =>
      new Saver(
        read(),
        async (content: DraftContent) => {
          const saved = await actionSaveDraft(content);
          await client.cancelQueries({ queryKey: keys.draftState });
          client.setQueryData<DraftState>(keys.draftState, saved);
        },
        setStatus,
      ),
  );
  const isEmpty =
    !FIELDS.some((field) => isUsed(recipients[field])) &&
    subject.trim() === "" &&
    body.isEmpty &&
    intro === null &&
    attachments.length === 0;
  /** Whether there is a draft, so that also deleting everything from it has to be saved. */
  const isKept = (draft !== null && !draft.isNew) || (state?.messageId ?? null) !== null;
  const isWorthSaving = !isEmpty || isKept;
  const isFirst = useRef(true);
  useEffect(() => {
    if (isFirst.current) {
      isFirst.current = false;
    } else if (isWorthSaving) {
      saver.changed(() => latest.current());
    }
  }, [saver, isWorthSaving, accountId, recipients, subject, textVersion, intro, removedFiles]);
  /** Saves everything now. Returns whether that has worked. */
  const saveNow = () => {
    // The editor may have changed since the last effect. If it has not, this does nothing.
    if (isWorthSaving || !body.editor.isEmpty) {
      saver.changed(() => latest.current());
    }
    return saver.flush();
  };
  const latestSaveNow = useRef(saveNow);
  latestSaveNow.current = saveNow;
  // Soon, the system may end the application without asking.
  useEffect(() => {
    const save = () => void latestSaveNow.current();
    window.addEventListener("blur", save);
    return () => window.removeEventListener("blur", save);
  }, []);

  const close = async () => {
    await body.settled();
    if (await latestSaveNow.current()) {
      await actionCloseComposition();
    } else {
      setQuestion("close");
    }
  };
  const latestClose = useRef(close);
  latestClose.current = close;
  useEffect(() => onClose(() => void latestClose.current().catch(setError)), []);

  const name = subject.trim() || t("compose.title");
  useEffect(() => {
    document.title = `${name} – Colimail`;
  }, [name]);
  const isAnswer = draft?.isNew && draft.origin !== null && draft.origin.kind !== "forward";
  useEffect(() => {
    if (isAnswer) {
      // Everybody is there already.
      body.editor.commands.focus("start");
    } else {
      toField.current?.focus();
    }
    // Only at the start.
  }, []);
  useEffect(() => {
    if (showsCopies && hasAskedForCopies.current) {
      ccField.current?.focus();
    }
  }, [showsCopies]);
  useOnlyEditorDrops();
  useShortcuts({
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
  });

  const discard = async () => {
    // Otherwise a save could bring it back.
    await saver.stop();
    await actionDiscardComposition();
  };
  const run = (action: Promise<void>) => void action.catch(setError);
  /** Puts the message into the outbox, unless something is missing. */
  const send = async (isAgreed: boolean) => {
    if (isBusy.current) {
      return;
    }
    isBusy.current = true;
    try {
      setError(null);
      const { activeElement } = document;
      if (activeElement instanceof HTMLInputElement) {
        // What was typed becomes an address then.
        flushSync(() => activeElement.blur());
      }
      await body.settled();
      const content = latest.current();
      const all = FIELDS.flatMap((id) => content[id].list);
      const isUnfinished = FIELDS.some((id) => content[id].text.trim() !== "");
      if (isUnfinished || all.some(({ isValid }) => !isValid)) {
        throw { code: "invalid_recipients" } satisfies ApiError;
      }
      if (all.length === 0) {
        toField.current?.focus();
        throw { code: "no_recipients" } satisfies ApiError;
      }
      if (content.subject.trim() === "" && !isAgreed) {
        setQuestion("subject");
        return;
      }
      setSending(true);
      // One that is still running must not be the last one.
      await saver.flush();
      await actionSendComposition(content);
    } catch (reason) {
      setSending(false);
      setError(reason);
    } finally {
      isBusy.current = false;
    }
  };
  const editQuote = async () => {
    const isAnswered = draft?.quote?.isAnswered ?? true;
    await body.addQuote(intro ?? "", await queryQuote(), isAnswered);
    setIntro(null);
  };
  /** Nobody would miss it if it was gone. */
  const isUntouched = !isKept && draft?.isNew === true && status.kind === "unchanged";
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
    <div
      className="flex h-full flex-col"
      inert={isSending}
      onKeyDownCapture={(event) => {
        const isSendKey = event.key === "Enter" && (isMac ? event.metaKey : event.ctrlKey);
        // Before the editor, which would start a new line, and not behind a question.
        if (isSendKey && !event.nativeEvent.isComposing && question === null && !isLinking) {
          event.preventDefault();
          event.stopPropagation();
          if (!event.repeat) {
            void send(false);
          }
        }
      }}
    >
      <Progress status={status} state={state} isKept={isKept} />
      {error !== null && (
        <p role="alert" className="border-b px-4 py-1.5 text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
      {state?.isDetached && <Hint text={t("draft.detached")} />}
      {draft?.isRaw && draft.isForeign && <Hint text={t("draft.foreign")} />}
      <header data-pane="" tabIndex={-1} aria-label={t("compose.fields")} className="outline-none">
        <div className="flex items-center gap-2 border-b px-4 py-1">
          <Sender
            accounts={accounts}
            account={account}
            isAccountGone={isAccountGone}
            onChange={setChosenId}
          />
          <Button
            size="sm"
            title={t("compose.sendHint", { key: SEND_KEY })}
            onClick={() => void send(false)}
          >
            <Send aria-hidden />
            {t("compose.send")}
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label={t("compose.showMailbox")}
            title={t("compose.showMailbox")}
            onClick={() => run(actionShowMailbox())}
          >
            <Inbox />
          </Button>
          <Button
            variant="ghost"
            size="icon"
            aria-label={t("compose.discard")}
            title={t("compose.discard")}
            onClick={() =>
              isWorthSaving && !isUntouched ? setQuestion("discard") : run(discard())
            }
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
              onClick={() => {
                hasAskedForCopies.current = true;
                setShowsCopies(true);
              }}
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
        {attachments.length > 0 && (
          <Attachments
            items={attachments}
            onRemove={(id) => setRemovedFiles((removed) => [...removed, id])}
          />
        )}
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
      {draft?.quote && (
        <Quote
          quote={draft.quote}
          intro={intro}
          onEdit={() => run(editQuote())}
          onRemove={() => {
            lastIntro.current = intro;
            setIntro(null);
          }}
          onRestore={() => setIntro(lastIntro.current ?? "")}
        />
      )}
      {isLinking && <EditLink editor={body.editor} onClose={() => setLinking(false)} />}
      {question !== null && (
        <Dialog title={t(`${question}.title`)} onClose={() => setQuestion(null)}>
          {(closeDialog) => (
            <>
              <p>{t(`${question}.text`)}</p>
              <div className="mt-4 flex justify-end gap-2">
                {/* First, so that it has the focus and Enter does no harm. */}
                <Button variant="outline" onClick={closeDialog}>
                  {t("discard.cancel")}
                </Button>
                <Button
                  variant={question === "subject" ? "default" : "destructive"}
                  onClick={() => {
                    if (question === "subject") {
                      closeDialog();
                      void send(true);
                    } else {
                      run(question === "discard" ? discard() : actionCloseComposition());
                    }
                  }}
                >
                  {t(`${question}.confirm`)}
                </Button>
              </div>
            </>
          )}
        </Dialog>
      )}
    </div>
  );
}

const UPLOADS = {
  waiting: "draft.waiting",
  done: "draft.uploaded",
  refused: "draft.refused",
  no_folder: "draft.noFolder",
} as const satisfies Record<DraftState["upload"], MessageKey>;

/** Says honestly where the message is. */
function Progress({
  status,
  state,
  isKept,
}: {
  status: SaveStatus;
  state: DraftState | undefined;
  isKept: boolean;
}) {
  const { t } = useI18n();
  let text = t("draft.none");
  if (status.kind === "failed") {
    text = t("draft.failed", { reason: errorMessage(t, status.error) });
  } else if (status.kind === "saving") {
    text = t("draft.saving");
  } else if (isKept && state) {
    text = t(UPLOADS[state.upload], { reason: errorMessage(t, state.code ?? "unknown") });
  }
  const isFailure = status.kind === "failed";
  return (
    <div className="flex flex-wrap gap-x-4 border-b bg-muted px-4 py-1.5 text-muted-foreground">
      <p
        // Reading out every save would disturb.
        role={isFailure ? "alert" : undefined}
        data-save-status={status.kind}
        className={isFailure ? "text-destructive" : undefined}
      >
        {text}
      </p>
    </div>
  );
}

function Hint({ text }: { text: string }) {
  return (
    <p role="status" className="border-b px-4 py-1.5">
      {text}
    </p>
  );
}

/** Files that belong to the message. More cannot be added yet. */
function Attachments({
  items,
  onRemove,
}: {
  items: readonly DraftAttachment[];
  onRemove: (id: string) => void;
}) {
  const { t, locale } = useI18n();
  return (
    <ul
      aria-label={t("reader.attachments")}
      className="flex max-h-20 flex-wrap gap-2 overflow-y-auto border-b px-4 py-1"
    >
      {items.map(({ id, name, size }) => (
        <li key={id} className="flex max-w-full items-center gap-1 rounded-md border px-2 py-0.5">
          <Paperclip aria-hidden className="size-3.5 shrink-0" />
          <span className="truncate">{name ?? t("reader.unnamed")}</span>
          <span className="shrink-0 text-muted-foreground">{fileSize(size, locale)}</span>
          <button
            type="button"
            aria-label={t("compose.removeFile", { name: name ?? t("reader.unnamed") })}
            title={t("compose.removeFile", { name: name ?? t("reader.unnamed") })}
            className="shrink-0 rounded-sm outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => onRemove(id)}
          >
            <X aria-hidden className="size-3.5" />
          </button>
        </li>
      ))}
    </ul>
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
  if (notice.kind !== "error") {
    text = t(`picture.${notice.kind}`, { count: notice.count });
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
