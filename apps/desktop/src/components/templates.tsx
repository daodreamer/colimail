// The templates, which are texts that the user puts into messages. What is changed counts at once,
// as for signatures.
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type FormEvent } from "react";

import {
  actionAddTemplate,
  actionChangeTemplate,
  actionDeleteTemplate,
  apiError,
  queryTemplates,
} from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import type { TemplateView } from "@/bindings/TemplateView";
import { ErrorRow, Group, Hint, Row } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { TextInput } from "@/components/ui/input";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";

import { Problem } from "./account-form";
import { Actions, Dialog, ErrorText, useOnLeave } from "./dialog";
import { TextField, wordsOf } from "./text-field";

const SAVE_DELAY_MS = 500;
const MAX_NAME = 200;

const refresh = (client: QueryClient) =>
  void client.invalidateQueries({ queryKey: keys.templates });

/** By name, as the language sorts them. */
export function useTemplates() {
  const { locale } = useI18n();
  const query = useQuery({ queryKey: keys.templates, queryFn: queryTemplates });
  const { data } = query;
  const list = useMemo(() => {
    const { compare } = new Intl.Collator(locale, { numeric: true });
    // Those with the same name stay in the order in which they were added.
    return data && [...data].sort((a, b) => compare(a.name, b.name));
  }, [data, locale]);
  return { list, error: query.error };
}

/** What the user wants to do with one of them, or with a new one. */
export type TemplateQuestion =
  | { kind: "edit"; template: TemplateView | null }
  | { kind: "delete"; template: TemplateView };

export function Templates({
  request,
  onAsk,
}: {
  /** Changes when the user wants to see them. Zero if nobody has asked. */
  request: number;
  onAsk: (question: TemplateQuestion) => void;
}) {
  const { t } = useI18n();
  const { list, error } = useTemplates();
  const add = useRef<HTMLButtonElement>(null);
  const count = list?.length ?? 0;
  const before = useRef(count);
  useEffect(() => {
    // The button that had the focus is gone with its template.
    if (count < before.current && document.activeElement === document.body) {
      add.current?.focus();
    }
    before.current = count;
  }, [count]);
  useEffect(() => {
    if (request === 0) {
      return;
    }
    // The dialog around it gives the focus to its first control when it opens.
    const timer = setTimeout(() => {
      add.current?.closest("section")?.scrollIntoView?.({ block: "start" });
      add.current?.focus({ preventScroll: true });
    });
    return () => clearTimeout(timer);
  }, [request]);
  return (
    <Group title={t("template.all")}>
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
      {list?.map((template) => {
        const { id, name, html } = template;
        const change = t("template.change", { name });
        const remove = t("template.delete", { name });
        const words = wordsOf(html);
        return (
          <Row
            key={id}
            text={
              <p className="truncate" title={name}>
                {name}
              </p>
            }
            hint={
              <p className="truncate text-xs text-muted-foreground" title={words ?? undefined}>
                {words ?? t("template.blank")}
              </p>
            }
          >
            <Button
              variant="outline"
              aria-label={change}
              title={change}
              onClick={() => onAsk({ kind: "edit", template })}
            >
              {t("settings.changeAccount")}
            </Button>
            <Button
              variant="outline"
              aria-label={remove}
              title={remove}
              onClick={() => onAsk({ kind: "delete", template })}
            >
              {t("folder.deleteNow")}
            </Button>
          </Row>
        );
      })}
      <Row text={count === 0 && list && <Hint>{t("template.none")}</Hint>}>
        <Button
          ref={add}
          variant="outline"
          onClick={() => onAsk({ kind: "edit", template: null })}
        >
          <Plus aria-hidden />
          {t("template.create")}
        </Button>
      </Row>
    </Group>
  );
}

export function TemplateDialog({
  question,
  onClose,
}: {
  question: TemplateQuestion;
  onClose: () => void;
}) {
  const { t } = useI18n();
  if (question.kind === "delete") {
    return <DeleteTemplate template={question.template} onClose={onClose} />;
  }
  const { template } = question;
  return (
    <Dialog
      kind="form"
      title={t(template ? "template.title" : "template.create")}
      onClose={onClose}
    >
      {(close) => (
        <>
          <Form initial={template} />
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

/** A new one is added as soon as there is something to keep. */
function Form({ initial }: { initial: TemplateView | null }) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [value, setValue] = useState({ name: initial?.name ?? "", html: initial?.html ?? "" });
  const [error, setError] = useState<ApiError | null>(null);
  const id = useRef(initial?.id ?? null);
  const saved = useRef(value);
  const latest = useRef(value);
  latest.current = value;
  // One after the other, because only the first answer has the ID.
  const queue = useRef(Promise.resolve());
  const save = () => {
    const { html } = latest.current;
    const typed = latest.current.name.trim();
    const isSaved = latest.current === saved.current;
    if (isSaved || (id.current === null && typed === "" && html === "")) {
      return;
    }
    saved.current = latest.current;
    const name = typed || t("template.unnamed");
    queue.current = queue.current
      .then(async () => {
        if (id.current === null) {
          id.current = await actionAddTemplate(name, html);
        } else {
          await actionChangeTemplate({ id: id.current, name, html });
        }
        setError(null);
      })
      .catch((reason: unknown) => setError(apiError(reason)))
      .finally(() => refresh(client));
  };
  useEffect(() => {
    const timer = setTimeout(save, SAVE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [value]);
  // The last words were typed just before.
  useOnLeave(save);
  return (
    <>
      <TextInput
        type="text"
        autoComplete="off"
        aria-label={t("folder.name")}
        placeholder={t("template.unnamed")}
        maxLength={MAX_NAME}
        value={value.name}
        onChange={({ target: { value: name } }) => setValue((before) => ({ ...before, name }))}
      />
      <TextField
        label={t("template.text")}
        html={initial?.html ?? ""}
        onChange={(html) => setValue((before) => ({ ...before, html }))}
      />
      <Problem error={error} />
    </>
  );
}

function DeleteTemplate({
  template: { id, name },
  onClose,
}: {
  template: TemplateView;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [error, setError] = useState<unknown>(null);
  return (
    <Dialog
      title={t("folder.deleteTitle", { name })}
      onClose={() => {
        onClose();
        // Not before the focus is back, or its button would be gone.
        refresh(client);
      }}
    >
      {(close) => (
        <>
          <p>{t("template.gone")}</p>
          {error !== null && <ErrorText>{errorMessage(t, error)}</ErrorText>}
          <Actions>
            {/* First, so that it has the focus and Enter does no harm. */}
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                setError(null);
                actionDeleteTemplate(id).then(close, setError);
              }}
            >
              {t("folder.deleteNow")}
            </Button>
          </Actions>
        </>
      )}
    </Dialog>
  );
}

/** Asks for the name of a template with this text. */
export function NewTemplate({
  html,
  pictures,
  onClose,
}: {
  html: string;
  /** How many were left out. */
  pictures: number;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const client = useQueryClient();
  const [name, setName] = useState(() => [...(wordsOf(html) ?? "")].slice(0, 30).join("").trim());
  const [error, setError] = useState<unknown>(null);
  const [isSaving, setSaving] = useState(false);
  const formId = useId();
  return (
    <Dialog title={t("template.saveTitle")} onClose={onClose}>
      {(close) => (
        <form
          id={formId}
          className="space-y-3"
          onSubmit={(event: FormEvent) => {
            event.preventDefault();
            if (isSaving) {
              return;
            }
            setError(null);
            setSaving(true);
            actionAddTemplate(name, html).then(
              () => {
                refresh(client);
                close();
              },
              (reason: unknown) => {
                setSaving(false);
                setError(reason);
              },
            );
          }}
        >
          <TextInput
            type="text"
            autoComplete="off"
            aria-label={t("folder.name")}
            placeholder={t("folder.name")}
            maxLength={MAX_NAME}
            value={name}
            onFocus={(event) => event.target.select()}
            onChange={(event) => setName(event.target.value)}
          />
          {pictures > 0 && <p>{t("template.pictures", { count: pictures })}</p>}
          {error !== null && <ErrorText>{errorMessage(t, error)}</ErrorText>}
          <Actions>
            <Button variant="outline" onClick={close}>
              {t("folder.cancel")}
            </Button>
            <Button type="submit" form={formId} disabled={name.trim() === ""}>
              {t("template.save")}
            </Button>
          </Actions>
        </form>
      )}
    </Dialog>
  );
}
