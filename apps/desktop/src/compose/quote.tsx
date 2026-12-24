// The message that is answered or forwarded, on a card below the text. The editor cannot represent it,
// so it has a frame of its own, exactly as when it is read, and is joined with the text by Rust.
import { ChevronDown, Image, Pencil, RotateCcw, X } from "lucide-react";
import { useId, useLayoutEffect, useRef, useState, type RefObject } from "react";

import { quoteAddress } from "@/api";
import type { OriginView } from "@/bindings/OriginView";
import type { QuoteView } from "@/bindings/QuoteView";
import { MessageFrame } from "@/components/message-frame";
import { Button } from "@/components/ui/button";
import { fullDate, personFull, personName } from "@/format";
import { translator, useI18n, type Locale } from "@/i18n";
import { cn } from "@/lib/utils";

import { DropZone } from "./attachments";

/** What is said about the original before it, as plain text. */
export function quoteIntro(origin: OriginView, locale: Locale): string {
  const t = translator(locale);
  const people = (list: OriginView["from"]) => list.map(personFull).join(", ");
  const from = people(origin.from) || t("list.unknownSender");
  const date = fullDate(origin.receivedAt, locale);
  if (origin.kind !== "forward") {
    return t("quote.wrote", { date, from });
  }
  const lines = [
    t("quote.forwarded"),
    t("quote.from", { from }),
    t("quote.date", { date }),
    ...(origin.to.length > 0 ? [t("quote.to", { to: people(origin.to) })] : []),
    ...(origin.cc.length > 0 ? [t("quote.cc", { cc: people(origin.cc) })] : []),
    t("quote.subject", { subject: origin.subject || t("list.noSubject") }),
  ];
  return lines.join("\n");
}

/** Has the place of the card when the original was left out. */
export function QuoteRemoved({ takesFocus, onRestore }: { takesFocus: boolean; onRestore: () => void }) {
  const { t } = useI18n();
  const button = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (takesFocus) {
      button.current?.focus();
    }
  }, [takesFocus]);
  return (
    <div className="absolute inset-x-0 bottom-0 flex h-11 items-center gap-2 pl-5.5">
      <p role="status" className="min-w-0 flex-1 truncate text-muted-foreground">
        {t("quote.removed")}
      </p>
      <Button ref={button} variant="ghost" size="sm" onClick={onRestore}>
        <RotateCcw aria-hidden />
        {t("quote.restore")}
      </Button>
    </div>
  );
}

/**
 * `usePile` decides how much of the card can be seen. The frame is always there, because it would load
 * again otherwise (rule U-4).
 */
export function Quote({
  quote,
  origin,
  intro,
  card,
  isOpen,
  takesFocus,
  takesFiles,
  onToggle,
  onEdit,
  onRemove,
}: {
  quote: QuoteView;
  /** Only known when the message was begun just now. */
  origin: OriginView | null;
  intro: string;
  card: RefObject<HTMLElement | null>;
  isOpen: boolean;
  /** Whether the user has just put it back, with a button that is gone. */
  takesFocus: boolean;
  /** Whether it says that files can be dropped here. */
  takesFiles: boolean;
  onToggle: () => void;
  onEdit: () => void;
  onRemove: () => void;
}) {
  const { t, locale } = useI18n();
  const [isPointed, setPointed] = useState(false);
  const content = useRef<HTMLDivElement>(null);
  const head = useRef<HTMLButtonElement>(null);
  const id = useId();
  const markId = `${id}-mark`;
  /** Said in the content as well, which cannot be seen while it is folded. */
  const marksPictures = quote.hasRemotePictures && !isOpen;
  useLayoutEffect(() => {
    if (takesFocus) {
      head.current?.focus();
    }
  }, [takesFocus]);
  const sender = origin?.from[0];
  const about = origin
    ? t("quote.about", {
        from: sender ? personName(sender) : t("list.unknownSender"),
        date: new Intl.DateTimeFormat(locale, { dateStyle: "medium", timeStyle: "short" }).format(
          new Date(origin.receivedAt * 1000),
        ),
      })
    : t("quote.title");
  const toggle = () => {
    if (content.current?.contains(document.activeElement)) {
      // It cannot stay in what is folded up.
      head.current?.focus();
    }
    onToggle();
  };
  return (
    <section
      ref={card}
      data-pane=""
      tabIndex={-1}
      aria-label={t("quote.title")}
      className="on-card absolute inset-x-0 bottom-0 z-10 flex origin-top flex-col rounded-t-card bg-background shadow-lift"
    >
      {/* A page in a frame would keep what is dropped there to itself. */}
      {takesFiles && (
        <DropZone
          text={t("files.dropToAttach")}
          // Only the head can be seen while it is folded.
          className={isOpen ? undefined : "bottom-auto h-10 p-0"}
        />
      )}
      <div className="flex h-12 shrink-0 items-center gap-0.5 pr-2.5">
        <h2 className="h-full min-w-0 flex-1">
          <button
            ref={head}
            type="button"
            data-pane-focus=""
            aria-expanded={isOpen}
            aria-controls={id}
            aria-describedby={marksPictures ? markId : undefined}
            title={`${about}\n${t(isOpen ? "quote.hide" : "quote.show")}`}
            className="flex size-full items-center gap-2 rounded-card pr-2 pl-5.5 text-left text-[13px] -outline-offset-2"
            // The keyboard stays in the text, so that writing can go on.
            onMouseDown={(event) => event.preventDefault()}
            onClick={toggle}
          >
            <span className="min-w-0 truncate">{about}</span>
            {marksPictures && (
              // It describes the button, instead of being a part of its name. What is in the content
              // cannot do that: browsers leave out what is inert.
              <span
                id={markId}
                aria-hidden
                aria-label={t("quote.remotePictures")}
                title={t("quote.remotePictures")}
                className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground"
              >
                <Image className="size-4" />
                <span className="max-[600px]:hidden">{t("quote.picturesMark")}</span>
              </span>
            )}
            <ChevronDown
              aria-hidden
              className={cn(
                "ml-auto size-4 shrink-0 text-muted-foreground transition-[rotate] duration-200 motion-reduce:transition-none",
                isOpen && "rotate-180",
              )}
            />
          </button>
        </h2>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("quote.edit")}
          title={`${t("quote.edit")}\n${t("quote.editHint")}`}
          onClick={onEdit}
        >
          <Pencil />
        </Button>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("quote.remove")}
          title={t("quote.remove")}
          onClick={onRemove}
        >
          <X />
        </Button>
      </div>
      <div ref={content} id={id} inert={!isOpen} className="flex min-h-0 flex-1 flex-col">
        {quote.hasRemotePictures && (
          <p className="shrink-0 px-5.5 pb-1.5 text-xs text-muted-foreground">
            {t("quote.remotePictures")}
          </p>
        )}
        <p className="relative max-h-1/3 shrink-0 overflow-y-auto px-5.5 pb-2 break-words whitespace-pre-line text-muted-foreground">
          {intro}
        </p>
        {/* A frame keeps files to itself that are dragged from another window right onto it. So it
            only gets the pointer after that has moved here, which it does not while dragging. */}
        <div
          className={cn(
            "flex min-h-0 flex-1 flex-col",
            !isPointed && "[&_iframe]:pointer-events-none",
          )}
          onPointerEnter={() => setPointed(true)}
          onPointerMove={() => setPointed(true)}
          onPointerLeave={() => setPointed(false)}
        >
          <MessageFrame
            title={t("quote.title")}
            address={quoteAddress(quote.id)}
            // The mail is white in any theme. In the dark one it is a sheet of its own.
            className="border-t dark:mx-3 dark:mb-3 dark:rounded-menu dark:border-t-0"
          />
        </div>
      </div>
    </section>
  );
}
