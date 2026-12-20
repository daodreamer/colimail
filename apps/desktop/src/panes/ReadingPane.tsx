// The right pane: the chosen message. Plain text only until P2-4 shows sanitized HTML.
import { useQuery } from "@tanstack/react-query";
import { Paperclip } from "lucide-react";

import { queryMessage } from "@/api";
import type { ApiError } from "@/bindings/ApiError";
import type { MessageRow } from "@/bindings/MessageRow";
import { fullDate, personFull } from "@/format";
import { errorMessage, useI18n } from "@/i18n";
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

  return (
    <article
      aria-label={row.subject ?? t("list.noSubject")}
      data-pane-focus=""
      tabIndex={-1}
      className="flex min-h-0 flex-1 flex-col overflow-y-auto outline-none"
    >
      <header className="border-b px-6 py-4">
        <h1 className="text-lg font-semibold break-words">
          {row.subject?.trim() || t("list.noSubject")}
        </h1>
        <p className="mt-1 text-sm break-all">
          <span className="text-muted-foreground">{t("reader.from")}: </span>
          {row.from.length > 0 ? row.from.map(personFull).join(", ") : t("list.unknownSender")}
        </p>
        <p className="text-xs text-muted-foreground">{fullDate(row.receivedAt, locale)}</p>
      </header>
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
        {opened?.kind === "ready" && (
          <>
            {opened.text.trim() ? (
              <pre className="font-sans text-sm leading-relaxed break-words whitespace-pre-wrap">
                {opened.text}
              </pre>
            ) : (
              <p className="text-muted-foreground">
                {opened.hasHtml ? t("reader.htmlOnly") : t("reader.noText")}
              </p>
            )}
            {opened.attachments.some((item) => !item.isInline) && (
              <section className="mt-6 border-t pt-3">
                <h2 className="mb-2 text-xs font-semibold text-muted-foreground">
                  {t("reader.attachments")}
                </h2>
                <ul className="flex flex-wrap gap-2">
                  {opened.attachments
                    .filter((item) => !item.isInline)
                    .map((item) => (
                      <li
                        key={item.id}
                        className="flex items-center gap-1 rounded-md border px-2 py-1 text-xs"
                      >
                        <Paperclip aria-hidden className="size-3.5" />
                        <span className="max-w-60 truncate">{item.filename ?? item.mimeType}</span>
                        <span className="text-muted-foreground">{fileSize(item.size, locale)}</span>
                      </li>
                    ))}
                </ul>
              </section>
            )}
          </>
        )}
      </div>
    </article>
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
