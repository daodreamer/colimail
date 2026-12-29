// A line for To, Cc or Bcc: finished addresses, and a field for the next one.
import { X } from "lucide-react";
import { useId, useRef, useState, type KeyboardEvent, type ReactNode, type Ref } from "react";

import { inContextMenu } from "@/components/popover";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

import {
  addRecipients,
  formatRecipient,
  hasEnded,
  parseRecipients,
  type Recipient,
} from "./addresses";
import { SuggestionList, useSuggestions } from "./suggestions";

export type RecipientDraft = {
  list: readonly Recipient[];
  /** What is being typed. */
  text: string;
};

export const NO_RECIPIENTS: RecipientDraft = { list: [], text: "" };

/** A line at the top of the sheet. Its lower edge shows the focus. */
export const LINE =
  "flex min-h-10.5 items-start gap-3 border-b py-1.5 focus-within:border-ring focus-within:shadow-[inset_0_-1px_0_var(--ring)]";
export const LINE_LABEL = "w-14 shrink-0 leading-7 text-muted-foreground";

/**
 * Whether a key belongs to an input method. In some browsers, the key that ends a composition
 * does.
 */
const isComposing = (event: KeyboardEvent) =>
  event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229;

/** Turns text into recipients, once an address in it has ended. */
function finish(value: RecipientDraft, text: string): RecipientDraft {
  return { list: addRecipients(value.list, parseRecipients(text)), text: "" };
}

export function RecipientField({
  label,
  value,
  accountId,
  others,
  input,
  onChange,
  children,
}: {
  label: string;
  value: RecipientDraft;
  /** The account to write from. */
  accountId: number;
  /** The addresses in all lines, which are not suggested again. */
  others: readonly string[];
  input?: Ref<HTMLInputElement>;
  onChange: (change: (before: RecipientDraft) => RecipientDraft) => void;
  /** What is at the end of the line. */
  children?: ReactNode;
}) {
  const { t } = useI18n();
  const id = useId();
  const row = useRef<HTMLDivElement>(null);
  const field = () => row.current?.querySelector("input");
  const [isTyping, setTyping] = useState(false);
  const suggestions = useSuggestions({
    text: value.text,
    accountId,
    excluded: others,
    isActive: isTyping,
    onChoose: ({ name, email }) =>
      onChange(({ list }) => ({
        list: addRecipients(list, [{ name, address: email, isValid: true }]),
        text: "",
      })),
    onNobody: () => onChange((before) => finish(before, before.text)),
  });
  const chips = () => [...(row.current?.querySelectorAll<HTMLElement>("[data-chip]") ?? [])];

  const remove = (index: number) => {
    onChange((before) => ({ ...before, list: before.list.filter((_, at) => at !== index) }));
    field()?.focus();
  };
  /** Puts a recipient back into the field, after finishing what is there. */
  const edit = (index: number) => {
    onChange((before) => {
      const { list } = finish(before, before.text);
      const chosen = before.list[index] as Recipient;
      return { list: list.filter((item) => item !== chosen), text: formatRecipient(chosen) };
    });
    field()?.focus();
  };

  const onFieldKey = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isComposing(event) || suggestions.onKey(event)) {
      return;
    }
    const isAtStart =
      event.currentTarget.selectionStart === 0 && event.currentTarget.selectionEnd === 0;
    if (event.key === "Enter") {
      event.preventDefault();
      onChange((before) => finish(before, before.text));
    } else if (isAtStart && (event.key === "Backspace" || event.key === "ArrowLeft")) {
      const last = chips().at(-1);
      if (last) {
        event.preventDefault();
        last.focus();
      }
    }
  };
  const onChipKey = (event: KeyboardEvent, index: number) => {
    if (event.key === "Backspace" || event.key === "Delete") {
      event.preventDefault();
      remove(index);
    } else if (event.key === "ArrowLeft") {
      chips()[index - 1]?.focus();
    } else if (event.key === "ArrowRight") {
      (chips()[index + 1] ?? field())?.focus();
    }
  };

  return (
    <div
      ref={row}
      className={LINE}
      onMouseDown={(event) => {
        // The empty part of the line belongs to the field.
        if (event.target === event.currentTarget) {
          event.preventDefault();
          field()?.focus();
        }
      }}
    >
      <label htmlFor={id} className={LINE_LABEL}>
        {label}
      </label>
      <div className="relative flex max-h-28 min-w-0 flex-1 flex-wrap gap-1 overflow-y-auto">
        <ul className="contents" aria-label={label}>
          {value.list.map((recipient, index) => {
            const { name, address, isValid } = recipient;
            const text = isValid ? address : t("recipients.invalid", { address });
            return (
              <li
                key={address.toLowerCase()}
                className={cn(
                  "flex h-7 max-w-full items-center rounded-full border",
                  isValid
                    ? "border-transparent bg-selected"
                    : "border-destructive text-destructive",
                )}
              >
                <button
                  type="button"
                  data-chip=""
                  tabIndex={-1}
                  aria-label={name === null ? text : `${name}, ${text}`}
                  title={text}
                  className="h-full min-w-0 truncate rounded-full pl-3 -outline-offset-2"
                  onKeyDown={(event) => onChipKey(event, index)}
                  // Enter clicks too, without having counted any click.
                  onClick={(event) => event.detail === 0 && edit(index)}
                  onDoubleClick={() => edit(index)}
                >
                  {name ?? address}
                </button>
                {/* The keyboard has Delete for this. */}
                <button
                  type="button"
                  tabIndex={-1}
                  aria-hidden
                  title={t("recipients.remove")}
                  className="h-full pr-2.5 pl-1 text-muted-foreground hover:text-foreground"
                  onClick={() => remove(index)}
                >
                  <X className="size-3" />
                </button>
              </li>
            );
          })}
        </ul>
        <input
          ref={input}
          id={id}
          type="text"
          autoComplete="off"
          spellCheck={false}
          {...suggestions.field}
          value={value.text}
          className="h-7 min-w-28 flex-1 bg-transparent outline-none"
          onKeyDown={onFieldKey}
          onChange={(event) => {
            const text = event.target.value;
            const isComposed = !(event.nativeEvent as InputEvent).isComposing;
            const isDone = isComposed && hasEnded(text);
            setTyping(isComposed);
            onChange((before) => (isDone ? finish(before, text) : { ...before, text }));
          }}
          onCompositionEnd={(event) => {
            const text = event.currentTarget.value;
            setTyping(true);
            onChange((before) => (hasEnded(text) ? finish(before, text) : { ...before, text }));
          }}
          onPaste={(event) => {
            const text = event.clipboardData.getData("text/plain");
            // The field would join the lines.
            if (hasEnded(text.trim()) || parseRecipients(text).length > 1) {
              event.preventDefault();
              onChange((before) => finish(before, `${before.text}\n${text}`));
            }
          }}
          onBlur={(event) => {
            setTyping(false);
            // The choice of the menu is applied here. The menu reports it if the focus does not
            // come back.
            if (inContextMenu(event.relatedTarget)) {
              return;
            }
            onChange((before) => finish(before, before.text));
          }}
        />
      </div>
      {children}
      {suggestions.people.length > 0 && (
        <SuggestionList suggestions={suggestions} below={() => row.current?.children[1] ?? null} />
      )}
    </div>
  );
}
