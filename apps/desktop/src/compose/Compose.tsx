// The window for writing a message.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { EditorContent } from "@tiptap/react";
import { CalendarClock, Inbox, Paperclip, Send, Trash2 } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { flushSync } from "react-dom";

import {
  actionCloseComposition,
  actionNameWindow,
  actionDiscardComposition,
  actionEditSignature,
  actionManageTemplates,
  actionSaveDraft,
  actionScheduleComposition,
  actionSendComposition,
  actionShowMailbox,
  queryAccounts,
  queryComposition,
  queryDraftState,
  queryPreferences,
  queryQuote,
  querySignatures,
  queryTemplates,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { ApiError } from "@/bindings/ApiError";
import type { ComposeStart } from "@/bindings/ComposeStart";
import type { DraftAttachment } from "@/bindings/DraftAttachment";
import type { DraftContent } from "@/bindings/DraftContent";
import type { DraftState } from "@/bindings/DraftState";
import type { SignatureView } from "@/bindings/SignatureView";
import { Actions, Dialog, useAsked } from "@/components/dialog";
import { ScheduleMenu } from "@/components/schedule";
import { NewTemplate, useTemplates } from "@/components/templates";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { DragArea } from "@/components/window-chrome";
import { errorMessage, useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";
import { platform } from "@/platform";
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
import { useFonts } from "./fonts";
import { showStacks, valueIn } from "./formats";
import { Hint } from "./hint";
import { MAX_PICTURE_BYTES } from "./images";
import { mentionsAttachment } from "./mentions";
import { onClose } from "./closing";
import { PictureSize } from "./picture-size";
import { usePile } from "./pile";
import { Quote, QuoteRemoved, quoteIntro } from "./quote";
import {
  LINE,
  LINE_LABEL,
  NO_RECIPIENTS,
  RecipientField,
  type RecipientDraft,
} from "./recipient-field";
import { setRescue, type Rescue } from "./recovery";
import { Saver, type SaveStatus } from "./saver";
import { insertSignature, isBlank, replaceSignature, signed } from "./signature";
import { stepSize } from "./sizes";
import { TemplatePanel } from "./template-panel";
import { insertTemplate, selectedText } from "./templates";
import { Toolbar } from "./toolbar";
import { afterComposition, EMPTY_BODY, useBody, type PictureNotice } from "./use-body";

/** While a draft is being downloaded, in case the event about it came too early. */
const ASK_AGAIN_MS = 2000;

const FIELDS = ["to", "cc", "bcc"] as const;
type Field = (typeof FIELDS)[number];
type Start = Exclude<ComposeStart, { kind: "downloading" }>;

const WINDOW = "on-ground flex h-full flex-col overflow-clip bg-ground";
const BAR = "flex h-14 shrink-0 items-center";
/** Room for the buttons of the window. */
const BESIDE_BUTTONS = {
  windows: "pr-37 pl-2.5",
  macos: "pr-5 pl-22",
  linux: "pr-5 pl-2.5",
} as const;
const SHEET = "on-card relative rounded-card bg-background";

/** What the user is asked. Before sending, everything that may be missing is one question. */
type Question = { kind: "discard" | "close" } | { kind: "send"; missing: readonly Missing[]; at: number | undefined };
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
  // Without them, everything else still works.
  const { data: signatures, isError: hasNoSignatures } = useQuery({
    queryKey: keys.signatures,
    queryFn: querySignatures,
    staleTime: Number.POSITIVE_INFINITY,
  });
  const client = useQueryClient();
  // Read in advance, so that their list opens at once.
  useTemplates();
  // The user may have written something in the main window meanwhile.
  useEffect(() => {
    const refresh = () => {
      void client.invalidateQueries({ queryKey: keys.signatures });
      void client.invalidateQueries({ queryKey: keys.templates });
    };
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [client]);
  const areSignaturesKnown = signatures !== undefined || hasNoSignatures;
  const messageId = start?.kind === "downloading" ? start.messageId : 0;
  // Set by `applyEvent`; never fetched.
  const failure = useQuery<ApiError | null>({
    queryKey: keys.downloadError(messageId),
    queryFn: () => null,
    enabled: false,
  }).data;
  const isReady =
    areSignaturesKnown && accounts !== undefined && start !== undefined && start.kind !== "downloading";
  useEffect(() => {
    if (isReady) {
      return;
    }
    // Nothing can be lost yet.
    return onClose(() => void actionCloseComposition().catch(() => {}));
  }, [isReady]);
  if (isReady) {
    return <Message start={start} accounts={accounts} signatures={signatures ?? []} />;
  }
  const error = composition.error ?? failure;
  return (
    <div className={WINDOW}>
      <DragArea className={BAR} />
      <div className={cn(SHEET, "mx-2.5 mb-2.5 min-h-0 flex-1 overflow-y-auto p-5.5")}>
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
    </div>
  );
}

function Message({
  start,
  accounts,
  signatures,
}: {
  start: Start;
  accounts: readonly AccountView[];
  signatures: readonly SignatureView[];
}) {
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
  /** The lines that can be missing. */
  const [shows, setShows] = useState({
    cc: draft !== null && isUsed(draft.content.cc),
    bcc: draft !== null && isUsed(draft.content.bcc),
  });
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
  const startId = start.kind === "draft" ? start.content.accountId : start.accountId;
  const wantedId = chosenId ?? startId;
  const wanted = accounts.find(({ id }) => id === wantedId);
  const account = wanted ?? accounts[0];
  const isAccountGone = wantedId !== null && wanted === undefined;
  const accountId = account?.id ?? 0;

  /** Nobody has seen this message before. */
  const isNew = draft === null || draft.isNew;
  const isAboutAnother = draft !== null && (draft.origin !== null || draft.quote !== null);
  /** The user has asked for one, so another account brings its own. */
  const wantsSignature = useRef(false);
  const signatureOf = (id: number) => {
    const signature = signatures.find((one) => one.accountId === id);
    const isWanted =
      wantsSignature.current || (isAboutAnother ? signature?.inAnswers : signature?.inNew);
    return (isWanted && signature?.html) || null;
  };
  const [firstText] = useState(() => {
    const html = draft?.content.html ?? "";
    return isNew ? signed(html, signatureOf(accountId)) : html;
  });
  // Counts the changes of the text, which the editor keeps.
  const [textVersion, setTextVersion] = useState(0);
  const body = useBody(
    t("compose.body"),
    draft
      ? { html: firstText, isRaw: draft.isRaw, pictures: draft.pictures }
      : { ...EMPTY_BODY, html: firstText },
    () => setTextVersion((version) => version + 1),
    files.add,
  );
  // What Rust uses for the message. Read again on focus, because another window can change it.
  const preferences = useQuery({ queryKey: keys.preferences, queryFn: queryPreferences }).data;
  const base = { font: preferences?.composeFont ?? "Arial", size: preferences?.composeSize ?? 14 };
  const fonts = useFonts();
  const { editor } = body;
  useEffect(() => showStacks(fonts, editor), [fonts, editor]);
  const baseStack =
    fonts.find(({ family }) => family === base.font)?.stack ??
    `"${base.font}", ${preferences?.composeFontKind ?? "sans-serif"}`;
  const signedAs = useRef(accountId);
  useEffect(() => {
    if (signedAs.current !== accountId) {
      const before = signatureOf(signedAs.current);
      signedAs.current = accountId;
      afterComposition(editor.view, () =>
        replaceSignature(editor, before, signatureOf(accountId), isNew),
      );
    }
  }, [accountId]);
  const addSignature = async () => {
    // It may have been written a moment ago.
    const all = await client.fetchQuery({ queryKey: keys.signatures, queryFn: querySignatures });
    const html = all.find((one) => one.accountId === accountId)?.html;
    if (html) {
      wantsSignature.current = true;
      afterComposition(editor.view, () => insertSignature(editor, html));
    } else {
      await actionEditSignature(accountId);
    }
  };
  const addTemplate = async (id: number) => {
    setError(null);
    // It may have been changed or deleted in the main window a moment ago.
    const all = await client.fetchQuery({ queryKey: keys.templates, queryFn: queryTemplates });
    const template = all.find((one) => one.id === id);
    if (!template) {
      throw { code: "template_gone" } satisfies ApiError;
    }
    afterComposition(editor.view, () => insertTemplate(editor, template.html));
  };
  /** What becomes a template once it has a name. */
  const [newTemplate, setNewTemplate] = useState<ReturnType<typeof selectedText>>(null);
  /** The button whose menu is open. */
  const [scheduler, setScheduler] = useState<Element | null>(null);
  const [isLinking, setLinking] = useState(false);
  // Closing the window can come up with one while another one is answered.
  const { asked: question, key: questionKey, ask, done } = useAsked<Question>();
  const isAsking = question !== null || isLinking || newTemplate !== null;
  const [isSending, setSending] = useState(false);
  const isBusy = useRef(false);
  const [error, setError] = useState<unknown>(null);
  const inputs = {
    to: useRef<HTMLInputElement>(null),
    cc: useRef<HTMLInputElement>(null),
    bcc: useRef<HTMLInputElement>(null),
  };
  const subjectInput = useRef<HTMLInputElement>(null);
  /** The line that was asked for last. */
  const [askedFor, setAskedFor] = useState<"cc" | "bcc" | null>(null);
  /** Whether the user has removed the original, or put it back, so that its button is gone. */
  const [hasTurned, setTurned] = useState(false);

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
  // Rust knows about added files, but a save has to follow, as after any change.
  const readAll = () => ({ content: read(), files: everAttached.map(({ id }) => id) });
  const latestAll = useRef(readAll);
  latestAll.current = readAll;
  const [status, setStatus] = useState<SaveStatus>({ kind: "unchanged" });
  /** Until a save has worked again, also while the next one is on its way. */
  const [saveFailure, setSaveFailure] = useState<{ error: unknown } | null>(null);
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
        (news) => {
          setStatus(news);
          if (news.kind !== "saving") {
            setSaveFailure(news.kind === "failed" ? { error: news.error } : null);
          }
        },
      ),
  );
  const isEmpty =
    !FIELDS.some((field) => isUsed(recipients[field])) &&
    subject.trim() === "" &&
    body.isEmpty &&
    intro === null &&
    attachments.length === 0;
  /** Whether there is a draft, so that deleting everything from it is saved too. */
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
  /** Saves everything. Returns whether that has worked. */
  const saveNow = () => {
    // The editor may have changed since the last effect.
    if (isWorthSaving || !isBlank(body.editor.state.doc)) {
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
      // The editor will not exist much longer.
      const all = readAll();
      if (isWorthSaving || !isBlank(body.editor.state.doc)) {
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
    // The page keeps its own title, because the browser writes that to its history on the disk.
    void actionNameWindow(`${name} – Colimail`).catch(() => {});
  }, [name]);
  const isAnswer = draft?.isNew && draft.origin !== null && draft.origin.kind !== "forward";
  useEffect(() => {
    if (isAnswer) {
      // Everybody is there already.
      body.editor.commands.focus("start");
    } else if (draft?.isNew && recipients.to.list.length > 0) {
      // A link has filled them in.
      if (subject === "") {
        subjectInput.current?.focus();
      } else {
        body.editor.commands.focus("start");
      }
    } else {
      inputs.to.current?.focus();
    }
    // Only at the start.
  }, []);
  useEffect(() => {
    if (askedFor !== null) {
      inputs[askedFor].current?.focus();
    }
  }, [askedFor]);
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
  /** Puts the message into the outbox, unless something is missing. It is sent `at` that time, or now. */
  const send = async (isAgreed: boolean, at?: number) => {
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
        inputs.to.current?.focus();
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
        ask({ kind: "send", missing, at });
        return;
      }
      setSending(true);
      // One that is still running must not be the last one.
      await saver.flush();
      await (at === undefined
        ? actionSendComposition(content)
        : actionScheduleComposition(content, at));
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
    // The text has the focus.
    setTurned(false);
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
    // The names of the keys depend on the keyboard.
    const step = /^[+=]$/.test(event.key) ? 1 : /^[-_]$/.test(event.key) ? -1 : null;
    if (step !== null && event.shiftKey && hasCommandKey(event) && !event.altKey) {
      event.preventDefault();
      const size = stepSize(valueIn<number>(editor.state, "size", "size") ?? base.size, step);
      afterComposition(editor.view, () =>
        size === base.size
          ? editor.commands.unsetMark("size")
          : editor.commands.setMark("size", { size }),
      );
    }
  };
  const everybody = FIELDS.flatMap((id) => recipients[id].list.map(({ address }) => address));
  const field = (id: Field, atEnd?: ReactNode) => (
    <RecipientField
      label={t(`compose.${id}`)}
      value={recipients[id]}
      accountId={accountId}
      others={everybody}
      input={inputs[id]}
      onChange={(change) => setRecipients((all) => ({ ...all, [id]: change(all[id]) }))}
    >
      {atEnd}
    </RecipientField>
  );
  const missingLine = shows.cc ? (shows.bcc ? null : "bcc") : "cc";
  const quote = draft?.quote ?? null;
  const pile = usePile(
    quote === null ? "nothing" : intro === null ? "bar" : "quote",
    quote !== null && !quote.isAnswered && draft?.isNew === true,
    () => {
      const { view, state: now } = body.editor;
      return view.hasFocus() ? view.coordsAtPos(now.selection.head) : null;
    },
  );

  return (
    <div className={WINDOW}>
      <div
        className="flex min-h-0 flex-1 flex-col"
        onKeyDownCapture={(event) => {
          const isSendKey = event.key === "Enter" && hasCommandKey(event);
          // Before the editor, which would start a new line, and not behind a question.
          if (isSendKey && !event.nativeEvent.isComposing && !isAsking) {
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
          if (isAttachKey && !event.nativeEvent.isComposing && !isAsking) {
            event.preventDefault();
            event.stopPropagation();
            if (!event.repeat) {
              attach();
            }
          }
        }}
      >
        <DragArea takesFiles={dragged !== null} className={cn(BAR, BESIDE_BUTTONS[platform()])}>
          <div inert={isSending} className="flex min-w-0 flex-1 items-center gap-0.5">
            <Button
              variant="ground"
              className="mr-1 h-9"
              title={t("compose.sendHint", { key: sendKey() })}
              onClick={() => void send(false)}
            >
              <Send aria-hidden />
              {t("compose.send")}
            </Button>
            <Button
              variant="ghost"
              size="icon"
              aria-label={t("schedule.label")}
              aria-haspopup="menu"
              aria-expanded={scheduler !== null}
              title={t("schedule.label")}
              onClick={({ currentTarget }) => setScheduler((now) => (now ? null : currentTarget))}
            >
              <CalendarClock />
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
            <Progress status={status} state={state} isKept={isKept} />
          </div>
        </DragArea>
        <div ref={pile.pile} inert={isSending} className="relative mx-2.5 min-h-0 flex-1">
          {/* `usePile` sets its height, and whether all of it scrolls. */}
          <div
            ref={pile.sheet}
            className={cn(SHEET, "group/sheet flex h-full flex-col overflow-y-auto")}
          >
            <div
              ref={pile.hints}
              className="flex shrink-0 flex-col gap-1.5 px-3 not-empty:pt-3 not-empty:pb-1"
            >
              {error !== null && <Hint isProblem reveals text={errorMessage(t, error)} />}
              {saveFailure && (
                <Hint
                  isProblem
                  text={t("draft.failed", { reason: errorMessage(t, saveFailure.error) })}
                />
              )}
              {state && isKept && <SizeNotice size={state.size} maxSize={state.maxSize} />}
              {state?.isDetached && <Hint text={t("draft.detached")} />}
              {body.notice && <Notice notice={body.notice} onDismiss={body.dismissNotice} />}
            </div>
            <header
              ref={pile.fields}
              data-pane=""
              tabIndex={-1}
              aria-label={t("compose.fields")}
              className="relative shrink-0 rounded-card px-5.5 -outline-offset-2"
            >
              {dragged === "pictures" && <DropZone text={t("files.dropToAttach")} />}
              <Sender
                accounts={accounts}
                account={account}
                isAccountGone={isAccountGone}
                onChange={setChosenId}
              />
              {field(
                "to",
                missingLine && (
                  <Button
                    variant="ghost"
                    size="sm"
                    className="-mr-2 h-7 text-link hover:text-link"
                    onClick={() => {
                      setAskedFor(missingLine);
                      setShows({ cc: true, bcc: true });
                    }}
                  >
                    {t(
                      shows.cc ? "compose.bcc" : shows.bcc ? "compose.cc" : "compose.showCopies",
                    )}
                  </Button>
                ),
              )}
              {shows.cc && <Line isNew={askedFor !== null}>{field("cc")}</Line>}
              {shows.bcc && <Line isNew={askedFor !== null}>{field("bcc")}</Line>}
              <label className={LINE}>
                <span className={LINE_LABEL}>{t("compose.subject")}</span>
                <input
                  ref={subjectInput}
                  type="text"
                  autoComplete="off"
                  value={subject}
                  className="h-7 min-w-0 flex-1 bg-transparent text-[15px] font-semibold outline-none"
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
              className="group/body relative flex min-h-0 flex-1 flex-col rounded-card -outline-offset-2 group-data-together/sheet:flex-[1_0_auto]"
              onKeyDown={onKeyDown}
              style={
                { "--compose-font": baseStack, "--compose-size": `${base.size}px` } as CSSProperties
              }
            >
              <Toolbar
                editor={body.editor}
                base={base}
                onLink={() => setLinking(true)}
                onPictures={body.addPictures}
                signature={{
                  exists: signatures.some((one) => one.accountId === accountId && one.html !== ""),
                  onInsert: () => run(addSignature()),
                }}
                templates={(choose) => (
                  <TemplatePanel
                    canSave={selectedText(editor.state) !== null}
                    onInsert={({ id }) => choose(() => run(addTemplate(id)))}
                    onSave={() => choose(() => setNewTemplate(selectedText(editor.state)))}
                    onManage={() => choose(() => run(actionManageTemplates()))}
                  />
                )}
              />
              <div
                ref={pile.area}
                className="relative flex min-h-0 flex-1 flex-col group-data-together/sheet:min-h-30 group-data-together/sheet:flex-[1_0_auto]"
              >
                {dragged === "pictures" && <DropZone text={t("files.dropIntoText")} isPassive />}
                <div
                  ref={pile.text}
                  data-pictures=""
                  className="relative flex min-h-0 flex-1 flex-col overflow-y-auto group-data-together/sheet:flex-[1_0_auto]"
                >
                  <EditorContent editor={body.editor} className="flex flex-[1_0_auto] flex-col" />
                  <PictureSize editor={body.editor} />
                </div>
              </div>
            </main>
          </div>
          {quote && intro !== null && (
            <Quote
              quote={quote}
              origin={draft?.isNew ? draft.origin : null}
              intro={intro}
              card={pile.card}
              isOpen={pile.isOpen}
              takesFocus={hasTurned}
              takesFiles={dragged === "pictures"}
              onToggle={pile.toggle}
              onEdit={() => run(editQuote())}
              onRemove={() => {
                lastIntro.current = intro;
                setTurned(true);
                setIntro(null);
              }}
            />
          )}
          {quote && intro === null && (
            <QuoteRemoved
              takesFocus={hasTurned}
              onRestore={() => {
                setTurned(true);
                setIntro(lastIntro.current ?? "");
              }}
            />
          )}
          {dragged === "files" && <DropZone text={t("files.dropToAttach")} />}
        </div>
      </div>
      {/* Outside of what is disabled while sending: a dialog has the buttons of the window. */}
      {isLinking && <EditLink editor={body.editor} onClose={() => setLinking(false)} />}
      {newTemplate && <NewTemplate {...newTemplate} onClose={() => setNewTemplate(null)} />}
      <ScheduleMenu
        opener={scheduler}
        label={t("schedule.label")}
        onChoose={(at) => void send(false, at)}
        onClose={() => setScheduler(null)}
      />
      {question?.kind === "send" && (
        <MissingParts
          key={questionKey}
          missing={question.missing}
          onClose={done}
          onAttach={attach}
          onSend={() => void send(true, question.at)}
        />
      )}
      {question !== null && question.kind !== "send" && (
        <Dialog key={questionKey} title={t(`${question.kind}.title`)} onClose={done}>
          {(closeDialog) => (
            <>
              <p>{t(`${question.kind}.text`)}</p>
              <Actions>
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
              </Actions>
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
            {/* The title says it if it is only one. */}
            {only === undefined && missing.map((part) => <p key={part}>{t(`missing.${part}`)}</p>)}
            <Actions>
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
            </Actions>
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
  let text: string;
  let title: string | undefined;
  if (status.kind === "failed") {
    // The sheet has a hint with the reason.
    text = t("draft.failedShort");
    title = t("draft.failed", { reason: errorMessage(t, status.error) });
  } else if (status.kind === "saving") {
    text = t("draft.saving");
  } else if (isKept && state) {
    text = t(UPLOADS[state.upload], { reason: errorMessage(t, state.code ?? "unknown") });
  } else {
    return null;
  }
  return (
    <p
      data-save-status={status.kind}
      title={title ?? text}
      className={cn(
        // Not aligned to the right, which would lose the dots at the end of a long text.
        "ml-auto line-clamp-3 min-w-0 text-[13px] leading-[1.3] max-[600px]:text-xs max-[600px]:leading-[1.3]",
        status.kind === "failed" ? "text-destructive" : "text-muted-foreground",
      )}
    >
      {text}
    </p>
  );
}

/** An optional line. It is animated if the user has asked for it. */
function Line({ isNew, children }: { isNew: boolean; children: ReactNode }) {
  const box = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = box.current;
    if (isNew && element) {
      // The content decides about the height before and after.
      const release = () => void (element.style.height = "");
      release();
      const height = element.offsetHeight;
      motion.set(element, { h: 0 });
      motion.to(element, { h: height }, { ...springs.settle, onRest: release });
    }
    // Only when it appears.
  }, []);
  return (
    <div ref={box} className="overflow-clip">
      {children}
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
    <label className={LINE}>
      <span className={LINE_LABEL}>{t("compose.from")}</span>
      <span className="flex min-w-0 flex-1 flex-wrap items-center gap-x-3 gap-y-1">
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
      </span>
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
    <Hint isProblem={notice.kind === "error"} isUrgent reveals text={text} onDismiss={onDismiss} />
  );
}
