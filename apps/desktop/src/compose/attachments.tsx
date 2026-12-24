// The files of a message that is being written, and where they can be dropped.
import {
  Download,
  File,
  FileArchive,
  FileAudio,
  FileImage,
  FileText,
  FileVideo,
  TriangleAlert,
  X,
  type LucideIcon,
} from "lucide-react";
import { useEffect, useRef, useState, type ReactNode } from "react";

import { actionOpenDraftFile, actionSaveDraftFile } from "@/api";
import type { DraftAttachment } from "@/bindings/DraftAttachment";
import { Button } from "@/components/ui/button";
import { fileSize } from "@/format";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

import { fileType, transferred, USUAL_MAX_BYTES, type AddedFile, type Transferred } from "./files";
import { Hint } from "./hint";
import { PICTURE_TYPES } from "./images";

const ICONS: readonly [RegExp, LucideIcon][] = [
  [/^image\//, FileImage],
  [/^audio\//, FileAudio],
  [/^video\//, FileVideo],
  [/zip|compressed|x-tar|x-7z|x-rar|vnd\.rar/, FileArchive],
  [/^text\/|pdf|word|document|sheet|excel|presentation|powerpoint|rtf/, FileText],
];

export function Attachments({
  items,
  added,
  onRemove,
  onDismiss,
  onError,
}: {
  items: readonly DraftAttachment[];
  /** Those that are not in the message yet, or could not be added. */
  added: readonly AddedFile[];
  onRemove: (id: string) => void;
  onDismiss: (key: number) => void;
  onError: (error: unknown) => void;
}) {
  const { t, locale } = useI18n();
  const refused = items.filter(({ isOftenRefused }) => isOftenRefused);
  if (items.length === 0 && added.length === 0) {
    return null;
  }
  return (
    <section aria-label={t("reader.attachments")} className="border-b py-2">
      <ul className="relative flex max-h-28 flex-wrap gap-2 overflow-y-auto">
        {items.map(({ id, name, size, mimeType, isViewable, isOftenRefused }) => {
          const shown = name ?? t("reader.unnamed");
          const Icon = ICONS.find(([pattern]) => pattern.test(mimeType))?.[1] ?? File;
          const details = [fileType(name), fileSize(size, locale)].filter(Boolean).join(" · ");
          const save = () => void actionSaveDraftFile(id).catch(onError);
          const label = isViewable
            ? t("reader.openAttachment", { name: shown })
            : t("reader.saveAttachment", { name: shown });
          return (
            <li key={id} className="flex max-w-full items-center rounded-full bg-muted">
              <Button
                variant="ghost"
                size="sm"
                className="min-w-0 -outline-offset-2 hover:bg-selected"
                aria-label={`${label} (${details})`}
                title={label}
                onClick={isViewable ? () => void actionOpenDraftFile(id).catch(onError) : save}
              >
                {isOftenRefused ? <TriangleAlert aria-hidden /> : <Icon aria-hidden />}
                <span className="max-w-60 truncate">{shown}</span>
                <span className="shrink-0 text-muted-foreground">{details}</span>
              </Button>
              {isViewable && (
                <Small label={t("reader.saveAttachment", { name: shown })} onClick={save}>
                  <Download />
                </Small>
              )}
              <Small
                label={t("compose.removeFile", { name: shown })}
                onClick={() => onRemove(id)}
              >
                <X />
              </Small>
            </li>
          );
        })}
        {added.map(({ key, name, size, progress, code }) => {
          const shown = name || t("reader.unnamed");
          return (
            <li
              key={key}
              className={cn(
                "flex max-w-full items-center gap-2 rounded-full border border-dashed border-input pl-3",
                code !== null && "border-destructive",
              )}
            >
              <span className="max-w-60 truncate">{shown}</span>
              {code === null ? (
                <>
                  <progress
                    aria-label={t("files.adding", { name: shown })}
                    className="h-1.5 w-20 accent-primary"
                    value={progress ?? undefined}
                  />
                  <span className="shrink-0 text-muted-foreground">{fileSize(size, locale)}</span>
                </>
              ) : (
                <span role="alert" className="text-destructive">
                  {errorMessage(t, code)}
                </span>
              )}
              <Small
                label={t(code === null ? "files.cancel" : "files.dismiss", { name: shown })}
                onClick={() => onDismiss(key)}
              >
                <X />
              </Small>
            </li>
          );
        })}
      </ul>
      {refused.length > 0 && (
        <p role="status" className="pt-1.5 text-xs break-words text-muted-foreground">
          {t("files.oftenRefused", {
            names: refused.map(({ name }) => name ?? t("reader.unnamed")).join(", "),
          })}
        </p>
      )}
    </section>
  );
}

function Small({
  label,
  onClick,
  children,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <Button
      variant="ghost"
      size="icon-sm"
      className="-outline-offset-2 hover:bg-selected"
      aria-label={label}
      title={label}
      onClick={onClick}
    >
      {children}
    </Button>
  );
}

/** Explains before sending that a message is too large, or could be for the recipients. */
export function SizeNotice({ size, maxSize }: { size: number; maxSize: number }) {
  const { t, locale } = useI18n();
  if (size <= Math.min(maxSize, USUAL_MAX_BYTES)) {
    return null;
  }
  const isTooLarge = size > maxSize;
  return (
    <Hint
      isProblem={isTooLarge}
      text={t(isTooLarge ? "size.tooLarge" : "size.large", {
        size: fileSize(size, locale),
        max: fileSize(isTooLarge ? maxSize : USUAL_MAX_BYTES, locale),
      })}
    />
  );
}

/** What is being dragged over the window. */
export type Dragged = "pictures" | "files" | null;

/** Without news for so long, nothing is dragged anymore. There is no event for all cases. */
const DRAG_PAUSE_MS = 600;

/**
 * Takes files that are dropped or pasted anywhere but in the text, which decides for itself. Without
 * this, the browser would open them instead of the page.
 */
export function useFileDrops(onFiles: (what: Transferred) => void): Dragged {
  const [dragged, setDragged] = useState<Dragged>(null);
  const latest = useRef(onFiles);
  latest.current = onFiles;
  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    /** A picture that is dragged within the text also looks like a file. */
    let isOwn = false;
    const end = () => {
      clearTimeout(timer);
      setDragged(null);
    };
    const inside = (event: Event, selector: string) =>
      event.target instanceof Element && event.target.closest(selector) !== null;
    const hasFiles = (event: DragEvent) =>
      !isOwn && (event.dataTransfer?.types.includes("Files") ?? false);
    const onDrag = (event: DragEvent) => {
      if (hasFiles(event)) {
        event.preventDefault();
        if (event.dataTransfer) {
          event.dataTransfer.dropEffect = "copy";
        }
        const types = [...(event.dataTransfer?.items ?? [])].map(({ type }) => type);
        const canBePicture = types.length === 0 || types.some((type) => PICTURE_TYPES.includes(type));
        setDragged(canBePicture ? "pictures" : "files");
        clearTimeout(timer);
        timer = setTimeout(end, DRAG_PAUSE_MS);
      } else if (!inside(event, "input, .ProseMirror")) {
        event.preventDefault();
        if (event.dataTransfer) {
          event.dataTransfer.dropEffect = "none";
        }
      }
    };
    const onDrop = (event: DragEvent) => {
      end();
      if (inside(event, ".ProseMirror") || (!hasFiles(event) && inside(event, "input"))) {
        return;
      }
      event.preventDefault();
      if (hasFiles(event)) {
        latest.current(transferred(event.dataTransfer));
      }
    };
    const onPaste = (event: ClipboardEvent) => {
      const data = event.clipboardData;
      // Programs add a picture of the text that was copied.
      if (inside(event, ".ProseMirror") || !data || data.getData("text/plain") !== "") {
        return;
      }
      const what = transferred(data);
      if (what.files.length + what.folders.length > 0) {
        event.preventDefault();
        latest.current(what);
      }
    };
    const onStart = () => {
      isOwn = true;
    };
    const onEnd = () => {
      isOwn = false;
    };
    // The menu of the browser for the page itself can load it again.
    const onMenu = (event: MouseEvent) => {
      if (!inside(event, "input, .ProseMirror")) {
        event.preventDefault();
      }
    };
    const listeners = [
      ["dragenter", onDrag],
      ["dragover", onDrag],
      ["drop", onDrop],
      ["paste", onPaste],
      ["dragstart", onStart],
      ["dragend", onEnd],
      ["contextmenu", onMenu],
    ] as [string, EventListener][];
    for (const [name, listener] of listeners) {
      window.addEventListener(name, listener);
    }
    return () => {
      clearTimeout(timer);
      for (const [name, listener] of listeners) {
        window.removeEventListener(name, listener);
      }
    };
  }, []);
  return dragged;
}

/** Covers a part of the window while files are dragged, and says what happens if they fall there. */
export function DropZone({
  text,
  isPassive,
  className,
}: {
  text: string;
  isPassive?: boolean;
  /** Where it is, if it does not cover all of what it is in. */
  className?: string;
}) {
  return (
    <div
      data-drop-zone=""
      className={cn(
        "on-card absolute inset-1 z-20 flex items-center justify-center rounded-card border-2 border-dashed border-ring p-2 text-center",
        // What is below has to know where in the text a picture falls.
        isPassive ? "pointer-events-none items-end" : "bg-background/90 font-semibold",
        className,
      )}
    >
      <span className="rounded-full bg-background px-3 py-1">{text}</span>
    </div>
  );
}
