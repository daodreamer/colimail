// The right pane: the chosen message, with its formatting or as plain text.
import { useQuery } from "@tanstack/react-query";
import { Download, Paperclip } from "lucide-react";
import { useState } from "react";

import { actionOpenAttachment, actionSaveAttachment, messageAddress, queryMessage } from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import type { AttachmentView } from "@/bindings/AttachmentView";
import type { MessageRow } from "@/bindings/MessageRow";
import { Button } from "@/components/ui/button";
import { fullDate, personFull } from "@/format";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";

export function ReadingPane({ row, count }: { row: MessageRow | undefined; count: number }) {
  const { t, locale } = useI18n();
  if (count > 1) {
    return (
      <p className="m-auto p-4 text-muted-foreground" data-pane-focus="" tabIndex={-1}>
        {t("reader.manySelected", { count: count.toLocaleString(locale) })}
      </p>
    );
  }
  if (row === undefined) {
    return (
      <p className="m-auto p-4 text-muted-foreground" data-pane-focus="" tabIndex={-1}>
        {t("reader.none")}
      </p>
    );
  }
  // A new message starts with fresh state, including the scroll position.
  return <Message key={row.id} row={row} />;
}

function Message({ row }: { row: MessageRow }) {
  const { t, locale } = useI18n();
  const content = useQuery({
    queryKey: keys.message(row.id),
    queryFn: () => queryMessage(row.id),
  });
  // Set by `applyEvent` when the download fails; never fetched.
  const failure = useQuery<ApiError | null>({
    queryKey: keys.downloadError(row.id),
    queryFn: () => null,
    enabled: false,
  });
  const opened = content.data;
  // Both start over with every message: showing pictures is a decision about one sender.
  const [asText, setAsText] = useState(false);
  const [withRemote, setWithRemote] = useState(false);
  const showsHtml = opened?.kind === "ready" && opened.hasHtml && !asText;
  const listed = opened?.kind === "ready" ? opened.attachments.filter((a) => !a.isInline) : [];

  return (
    <article
      aria-label={row.subject ?? t("list.noSubject")}
      data-pane-focus=""
      tabIndex={-1}
      className={cn(
        "flex min-h-0 flex-1 flex-col outline-none",
        // The frame of a formatted message scrolls by itself.
        !showsHtml && "overflow-y-auto",
      )}
    >
      <header className="border-b px-6 py-4">
        <h1 className="text-lg font-semibold break-words">
          {row.subject?.trim() || t("list.noSubject")}
        </h1>
        <p className="mt-1 text-sm break-all">
          <span className="text-muted-foreground">{t("reader.from")}: </span>
          {row.from.length > 0 ? row.from.map(personFull).join(", ") : t("list.unknownSender")}
        </p>
        <div className="flex items-center justify-between gap-2">
          <p className="text-xs text-muted-foreground">{fullDate(row.receivedAt, locale)}</p>
          {opened?.kind === "ready" && opened.hasHtml && (
            <Button variant="ghost" size="sm" onClick={() => setAsText(!asText)}>
              {asText ? t("reader.showHtml") : t("reader.showText")}
            </Button>
          )}
        </div>
        {listed.length > 0 && <Attachments items={listed} />}
      </header>
      {showsHtml && opened.hasRemotePictures && (
        <div className="flex items-center gap-3 border-b bg-muted px-6 py-1.5 text-xs">
          <p className="min-w-0 flex-1">
            {withRemote ? t("reader.remoteShown") : t("reader.remoteBlocked")}
          </p>
          <Button variant="outline" size="sm" onClick={() => setWithRemote(!withRemote)}>
            {withRemote ? t("reader.hideRemote") : t("reader.showRemote")}
          </Button>
        </div>
      )}
      {showsHtml && (
        <MessageFrame title={t("reader.label")} address={messageAddress(row.id, withRemote)} />
      )}
      {!showsHtml && (
        <div className="px-6 py-4">
          {content.isError && (
            <p role="alert" className="text-destructive">
              {t("reader.loadFailed")}
            </p>
          )}
          {failure.data ? (
            <p role="alert" className="text-destructive">
              {t("reader.downloadFailed", { reason: errorMessage(t, failure.data.code) })}
            </p>
          ) : (
            opened?.kind === "downloading" && (
              <p role="status" className="text-muted-foreground">
                {t("reader.downloading")}
              </p>
            )
          )}
          {opened?.kind === "ready" &&
            (opened.text.trim() ? (
              <pre className="font-sans text-sm leading-relaxed break-words whitespace-pre-wrap">
                {opened.text}
              </pre>
            ) : (
              <p className="text-muted-foreground">{t("reader.noText")}</p>
            ))}
        </div>
      )}
    </article>
  );
}

/**
 * Shows the HTML of a message. The sandbox forbids scripts, forms and access to the application;
 * `allow-popups` lets links ask for a new window, which Rust answers. Never add `allow-scripts`
 * or `allow-same-origin` (DESIGN.md section 7).
 */
function MessageFrame({ title, address }: { title: string; address: string }) {
  return (
    <iframe
      // A new frame for each address leaves no history behind.
      key={address}
      title={title}
      src={address}
      sandbox="allow-popups"
      referrerPolicy="no-referrer"
      // The page is always light. In another scheme, browsers make the frame opaque.
      className="min-h-0 w-full flex-1 border-0 bg-white [color-scheme:light]"
    />
  );
}

function Attachments({ items }: { items: AttachmentView[] }) {
  const { t, locale } = useI18n();
  const [error, setError] = useState<unknown>(null);
  const run = (action: Promise<unknown>) => {
    setError(null);
    action.catch(setError);
  };
  return (
    <section aria-label={t("reader.attachments")} className="mt-2">
      <ul className="flex max-h-28 flex-wrap gap-2 overflow-y-auto">
        {items.map((item) => {
          const name = item.filename ?? t("reader.unnamed");
          const save = () => run(actionSaveAttachment(item.id));
          const open = () => run(actionOpenAttachment(item.id));
          const label = item.isViewable
            ? t("reader.openAttachment", { name })
            : t("reader.saveAttachment", { name });
          return (
            <li key={item.id} className="flex items-center rounded-md border">
              <Button
                variant="ghost"
                size="sm"
                aria-label={label}
                title={label}
                onClick={item.isViewable ? open : save}
              >
                <Paperclip aria-hidden />
                <span className="max-w-60 truncate">{name}</span>
                <span className="text-muted-foreground">{fileSize(item.size, locale)}</span>
              </Button>
              {item.isViewable && (
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("reader.saveAttachment", { name })}
                  title={t("reader.saveAttachment", { name })}
                  onClick={save}
                >
                  <Download />
                </Button>
              )}
            </li>
          );
        })}
      </ul>
      {error !== null && (
        <p role="alert" className="mt-1 text-xs text-destructive">
          {errorMessage(t, error)}
        </p>
      )}
    </section>
  );
}

function fileSize(bytes: number, locale: string): string {
  const units = ["byte", "kilobyte", "megabyte", "gigabyte"] as const;
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return new Intl.NumberFormat(locale, {
    style: "unit",
    unit: units[unit],
    unitDisplay: "short",
    maximumFractionDigits: unit === 0 ? 0 : 1,
  }).format(value);
}
