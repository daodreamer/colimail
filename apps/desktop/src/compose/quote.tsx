// The message that is answered or forwarded, below the text. The editor cannot represent it, so it
// has a frame of its own, exactly as when it is read, and is joined with the text by Rust.
import { Pencil, RotateCcw, X } from "lucide-react";
import { useState, type ReactNode } from "react";

import { quoteAddress } from "@/api";
import type { OriginView } from "@/bindings/OriginView";
import type { QuoteView } from "@/bindings/QuoteView";
import { MessageFrame } from "@/components/message-frame";
import { Button } from "@/components/ui/button";
import { fullDate, personFull } from "@/format";
import { translator, useI18n, type Locale } from "@/i18n";
import { cn } from "@/lib/utils";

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

export function Quote({
  quote,
  intro,
  onEdit,
  onRemove,
  onRestore,
  children,
}: {
  quote: QuoteView;
  /** `null` if it was left out. */
  intro: string | null;
  onEdit: () => void;
  onRemove: () => void;
  onRestore: () => void;
  /** What covers it. A page in a frame would keep what is dropped there to itself. */
  children?: ReactNode;
}) {
  const { t } = useI18n();
  const [isPointed, setPointed] = useState(false);
  if (intro === null) {
    return (
      <div role="status" className="flex items-center gap-2 border-t bg-muted px-4 py-1">
        <p className="min-w-0 flex-1 text-muted-foreground">{t("quote.removed")}</p>
        <Button variant="ghost" size="sm" onClick={onRestore}>
          <RotateCcw aria-hidden />
          {t("quote.restore")}
        </Button>
      </div>
    );
  }
  return (
    <section
      data-pane=""
      tabIndex={-1}
      aria-label={t("quote.title")}
      className="relative flex h-[45%] min-h-0 shrink-0 flex-col border-t -outline-offset-2"
    >
      {children}
      <div className="flex shrink-0 items-center gap-1 bg-muted px-4 py-0.5">
        <h2 className="min-w-0 flex-1 truncate text-muted-foreground">{t("quote.title")}</h2>
        <Button variant="ghost" size="sm" title={t("quote.editHint")} onClick={onEdit}>
          <Pencil aria-hidden />
          {t("quote.edit")}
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
      {quote.hasRemotePictures && (
        <p className="shrink-0 border-t px-4 py-1 text-xs text-muted-foreground">
          {t("quote.remotePictures")}
        </p>
      )}
      <p className="relative max-h-1/3 shrink-0 overflow-y-auto border-t px-4 py-1 break-words whitespace-pre-line text-muted-foreground">
        {intro}
      </p>
      {/* A frame keeps files to itself that are dragged from another window right onto it. So it
          only gets the pointer after that has moved here, which it does not while dragging. */}
      <div
        className={cn("flex min-h-0 flex-1 flex-col", !isPointed && "[&_iframe]:pointer-events-none")}
        onPointerEnter={() => setPointed(true)}
        onPointerMove={() => setPointed(true)}
        onPointerLeave={() => setPointed(false)}
      >
        <MessageFrame title={t("quote.title")} address={quoteAddress(quote.id)} />
      </div>
    </section>
  );
}
