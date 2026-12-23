// The window for writing a message.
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
import { Dialog, useAsked } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { TopBar } from "@/components/window-chrome";
import { Select } from "@/components/ui/input";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { keys } from "@/queries";
import {
  ariaKey,
  attachKey,
  hasCommandKey,
  movePaneFocus,
  sendKey,
  useShortcuts,
} from "@/shortcuts";

import { Attachments, DropZone, SizeNotice, useFileDrops } from "./attachments";
import { EditLink } from "./edit-link";
import { useFiles } from "./files";
import { MAX_PICTURE_BYTES } from "./images";
import { mentionsAttachment } from "./mentions";
import { onClose } from "./closing";
import { NO_RECIPIENTS, RecipientField, type RecipientDraft } from "./recipient-field";
import { Quote, quoteIntro } from "./quote";
import { setRescue, type Rescue } from "./recovery";
import { Saver, type SaveStatus } from "./saver";
import { Toolbar } from "./toolbar";
import { EMPTY_BODY, useBody, type PictureNotice } from "./use-body";

/** While a draft is being downloaded, in case the event about it came too early. */
const ASK_AGAIN_MS = 2000;

const FIELDS = ["to", "cc", "bcc"] as const;
type Field = (typeof FIELDS)[number];
type Start = Exclude<ComposeStart, { kind: "downloading" }>;


/** What the user is asked. Before sending, everything that may be missing is one question. */
type Question = { kind: "discard" | "close" } | { kind: "send"; missing: readonly Missing[] };
type Missing = "subject" | "attachment";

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
    <>
      <TopBar />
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
    </>
  );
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
  /** All files that the message ever had here. */
  const [everAttached, setEverAttached] = useState<readonly DraftAttachment[]>(
    draft?.attachments ?? [],
  );
  const attachments = everAttached.filter(({ id }) => !removedFiles.includes(id));
  const removeFile = (id: string) => setRemovedFiles((removed) => [...removed, id]);
  const files = useFiles((file) => setEverAttached((all) => [...all, file]), removeFile);
  const dragged = useFileDrops(files.add);
  const attachButton = useRef<HTMLButtonElement>(null);
  // Counts the changes of the text, which the editor keeps.
  const [textVersion, setTextVersion] = useState(0);
  const body = useBody(
    t("compose.body"),
    draft
      ? { html: draft.content.html, isRaw: draft.isRaw, pictures: draft.pictures }
      : EMPTY_BODY,
    () => setTextVersion((version) => version + 1),
    files.add,
  );
  const [isLinking, setLinking] = useState(false);
  // Closing the window can come up with one while another one is answered.
  const { asked: question, key: questionKey, ask, done } = useAsked<Question>();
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
  // Rust knows about files that were added, but a save has to follow, as after any change.
  const readAll = () => ({ content: read(), files: everAttached.map(({ id }) => id) });
  const latestAll = useRef(readAll);
  latestAll.current = readAll;
  const [status, setStatus] = useState<SaveStatus>({ kind: "unchanged" });
  const state = useQuery({ queryKey: keys.draftState, queryFn: queryDraftState }).data;
  const [saver] = useState(
    () =>
      new Saver(
        readAll(),
        async ({ content }: { content: DraftContent; files: string[] }) => {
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
      saver.changed(() => latestAll.current());
    }
  }, [
    saver,
    isWorthSaving,
    accountId,
    recipients,
    subject,
    textVersion,
    intro,
    removedFiles,
    everAttached,
  ]);
  /** Saves everything now. Returns whether that has worked. */
  const saveNow = () => {
    // The editor may have changed since the last effect. If it has not, this does nothing.
    if (isWorthSaving || !body.editor.isEmpty) {
      saver.changed(() => latestAll.current());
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

  /** Takes everything out of this component, which is about to be gone after an error. */
  const rescue = (): Rescue => {
    const isAdding = files.isAdding();
    try {
      // Now, because the editor will not exist much longer.
      const all = readAll();
      if (isWorthSaving || !body.editor.isEmpty) {
        saver.changed(() => all);
      }
      return {
        save: async () => {
          if (isAdding && !files.isAdding()) {
            // Rust has them, but a save has to follow.
            saver.changed(() => ({ ...all, files: [...all.files, "added"] }));
          }
          return saver.flush();
        },
        settled: async () => void (await files.settled()),
        failure: () => saver.failure,
      };
    } catch (reason) {
      // It must not save what is left of the editor over what was saved before.
      void saver.stop();
      throw reason;
    }
  };
  const latestRescue = useRef(rescue);
  latestRescue.current = rescue;
  useEffect(() => setRescue(() => latestRescue.current()), []);

  const close = async () => {
    await body.settled();
    if (!(await files.settled())) {
      // The list says which file is missing. Otherwise nobody would notice.
      return;
    }
    // What was added last has to be shown before it is saved.
    await new Promise((done) => setTimeout(done));
    if (await latestSaveNow.current()) {
      await actionCloseComposition();
    } else {
      ask({ kind: "close" });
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
  useShortcuts({
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
  });

  const discard = async () => {
    files.dismissAll();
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
        // A question returns the focus to where it was, and the keys only work there.
        activeElement.focus();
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
      // Rust would refuse it as well.
      if (files.isAdding()) {
        throw { code: "files_pending" } satisfies ApiError;
      }
      const missing: Missing[] = [];
      if (content.subject.trim() === "") {
        missing.push("subject");
      }
      const hasFile = latestAll.current().files.some((id) => !content.removedFiles.includes(id));
      if (!hasFile && mentionsAttachment(content.subject, content.html)) {
        missing.push("attachment");
      }
      if (missing.length > 0 && !isAgreed) {
        ask({ kind: "send", missing });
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
  const attach = () => void files.pick().catch(setError);
  const editQuote = async () => {
    const isAnswered = draft?.quote?.isAnswered ?? true;
    await body.addQuote(intro ?? "", await queryQuote(), isAnswered);
    setIntro(null);
  };
  /** Nobody would miss it if it was gone. */
  const isUntouched = !isKept && draft?.isNew === true && status.kind === "unchanged";
  const onKeyDown = (event: KeyboardEvent) => {
    const isLinkKey =
      event.key.toLowerCase() === "k" && hasCommandKey(event) && !event.altKey;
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
      <TopBar takesFiles={dragged !== null} />
      <div
        className="relative flex min-h-0 flex-1 flex-col"
        inert={isSending}
        onKeyDownCapture={(event) => {
          const isSendKey = event.key === "Enter" && hasCommandKey(event);
          // Before the editor, which would start a new line, and not behind a question.
          if (isSendKey && !event.nativeEvent.isComposing && question === null && !isLinking) {
            event.preventDefault();
            event.stopPropagation();
            if (!event.repeat) {
              void send(false);
            }
          }
          const isAttachKey =
            event.key.toLowerCase() === "a" &&
            event.shiftKey &&
            !event.altKey &&
            hasCommandKey(event);
          if (isAttachKey && !event.nativeEvent.isComposing && question === null && !isLinking) {
            event.preventDefault();
            event.stopPropagation();
            if (!event.repeat) {
              attach();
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
        {state && isKept && <SizeNotice size={state.size} maxSize={state.maxSize} />}
        {state?.isDetached && <Hint text={t("draft.detached")} />}
        {draft?.isRaw && draft.isForeign && <Hint text={t("draft.foreign")} />}
        <header data-pane="" tabIndex={-1} aria-label={t("compose.fields")} className="relative -outline-offset-2">
          {dragged === "pictures" && <DropZone text={t("files.dropToAttach")} />}
          <div className="flex items-center gap-2 border-b px-4 py-1">
            <Sender
              accounts={accounts}
              account={account}
              isAccountGone={isAccountGone}
              onChange={setChosenId}
            />
            <Button
              size="sm"
              title={t("compose.sendHint", { key: sendKey() })}
              onClick={() => void send(false)}
            >
              <Send aria-hidden />
              {t("compose.send")}
            </Button>
            <Button
              ref={attachButton}
              variant="ghost"
              size="icon"
              aria-label={t("files.attach")}
              aria-keyshortcuts={ariaKey(attachKey())}
              title={t("files.attachHint", { key: attachKey() })}
              onClick={attach}
            >
              <Paperclip />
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
                isWorthSaving && !isUntouched ? ask({ kind: "discard" }) : run(discard())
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
                className="absolute top-0.5 right-4 bg-background text-link"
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
          <label className="flex items-center gap-2 border-b px-4 py-1 focus-within:border-ring focus-within:shadow-[inset_0_-1px_0_var(--ring)]">
            <span className="w-14 shrink-0 text-muted-foreground">{t("compose.subject")}</span>
            <input
              type="text"
              value={subject}
              className="h-7 min-w-0 flex-1 bg-transparent outline-none"
              onChange={(event) => setSubject(event.target.value)}
            />
          </label>
          <Attachments
            items={attachments}
            added={files.list}
            onRemove={(id) => {
              removeFile(id);
              // The button that had the focus is gone.
              attachButton.current?.focus();
            }}
            onDismiss={(key) => {
              files.dismiss(key);
              attachButton.current?.focus();
            }}
            onError={setError}
          />
        </header>
        <main
          data-pane=""
          tabIndex={-1}
          aria-label={t("compose.body")}
          className="group/body relative flex min-h-0 flex-1 flex-col -outline-offset-2"
          onKeyDown={onKeyDown}
        >
          <Toolbar
            editor={body.editor}
            onLink={() => setLinking(true)}
            onPictures={body.addPictures}
          />
          {body.notice && <Notice notice={body.notice} onDismiss={body.dismissNotice} />}
          <div className="relative flex min-h-0 flex-1 flex-col">
            {dragged === "pictures" && <DropZone text={t("files.dropIntoText")} isPassive />}
            <EditorContent
              editor={body.editor}
              className="relative min-h-0 flex-1 overflow-y-auto"
            />
          </div>
        </main>
        {dragged === "files" && <DropZone text={t("files.dropToAttach")} />}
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
          >
            {dragged === "pictures" && <DropZone text={t("files.dropToAttach")} />}
          </Quote>
        )}
      </div>
      {/* Outside of what cannot be used while the message is sent: a dialog has the buttons of the
          window. */}
      {isLinking && <EditLink editor={body.editor} onClose={() => setLinking(false)} />}
      {question?.kind === "send" && (
        <MissingParts
          key={questionKey}
          missing={question.missing}
          onClose={done}
          onAttach={attach}
          onSend={() => void send(true)}
        />
      )}
      {question !== null && question.kind !== "send" && (
        <Dialog key={questionKey} title={t(`${question.kind}.title`)} onClose={done}>
          {(closeDialog) => (
            <>
              <p>{t(`${question.kind}.text`)}</p>
              <div className="mt-4 flex justify-end gap-2">
                {/* First, so that it has the focus and Enter does no harm. */}
                <Button variant="outline" onClick={closeDialog}>
                  {t("discard.cancel")}
                </Button>
                <Button
                  variant="destructive"
                  onClick={() =>
                    run(question.kind === "discard" ? discard() : actionCloseComposition())
                  }
                >
                  {t(`${question.kind}.confirm`)}
                </Button>
              </div>
            </>
          )}
        </Dialog>
      )}
    </div>
  );
}

/** Asks once about everything that the user may have forgotten. */
function MissingParts({
  missing,
  onClose,
  onAttach,
  onSend,
}: {
  missing: readonly Missing[];
  onClose: () => void;
  onAttach: () => void;
  onSend: () => void;
}) {
  const { t } = useI18n();
  const only = missing.length === 1 ? missing[0] : undefined;
  return (
    <Dialog title={t(only ? `missing.${only}Title` : "missing.title")} onClose={onClose}>
      {(closeDialog) => {
        const andThen = (work: () => void) => () => {
          closeDialog();
          work();
        };
        return (
          <>
            {missing.map((part) => (
              <p key={part}>{t(`missing.${part}`)}</p>
            ))}
            <div className="mt-4 flex flex-wrap justify-end gap-2">
              {/* First, so that it has the focus and Enter does no harm. */}
              <Button variant="outline" onClick={closeDialog}>
                {t("discard.cancel")}
              </Button>
              {missing.includes("attachment") && (
                <Button variant="outline" onClick={andThen(onAttach)}>
                  {t("files.attach")}
                </Button>
              )}
              <Button onClick={andThen(onSend)}>{t("missing.confirm")}</Button>
            </div>
          </>
        );
      }}
    </Dialog>
  );
}

const UPLOADS = {
  waiting: "draft.waiting",
  after_closing: "draft.afterClosing",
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
      <Select
        size="sm"
        value={account?.id ?? ""}
        onChange={(event) => onChange(Number(event.target.value))}
      >
        {accounts.map(({ id, email, displayName }) => (
          <option key={id} value={id}>
            {displayName ? `${displayName} <${email}>` : email}
          </option>
        ))}
      </Select>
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
};

function Notice({ notice, onDismiss }: { notice: PictureNotice; onDismiss: () => void }) {
  const { t } = useI18n();
  let text: string;
  if (notice.kind !== "error") {
    text = t(`picture.${notice.kind}`, { count: notice.count });
  } else {
    const key = PICTURE_ERRORS[notice.code];
    const reason = key
      ? t(key, { max: MAX_PICTURE_BYTES / 1024 / 1024 })
      : errorMessage(t, notice.code);
    text = notice.name === "" ? reason : `${notice.name}: ${reason}`;
  }
  return (
    <div role="alert" className="flex items-center gap-2 border-b bg-muted px-4 py-1">
      <p className="min-w-0 flex-1 break-words">{text}</p>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={t("picture.dismiss")}
        title={t("picture.dismiss")}
        onClick={onDismiss}
      >
        <X />
      </Button>
    </div>
  );
}
