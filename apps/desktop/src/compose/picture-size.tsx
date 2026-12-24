// The sizes that a picture in the text can have, shown on the one that is selected.
import { NodeSelection } from "@tiptap/pm/state";
import { useEditorState, type Editor } from "@tiptap/react";
import { useLayoutEffect, useRef, useState } from "react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

import { MAX_WIDTH } from "./images";

const WIDTHS = [
  ["picture.small", 160],
  ["picture.medium", 320],
  ["picture.original", MAX_WIDTH],
] as const;

/** Belongs into what scrolls with the text. */
export function PictureSize({ editor }: { editor: Editor }) {
  const { t } = useI18n();
  const picture = useEditorState({
    editor,
    selector: ({ editor: { state } }) =>
      state.selection instanceof NodeSelection && state.selection.node.type.name === "picture"
        ? { position: state.selection.from, width: state.selection.node.attrs.width as number | null }
        : null,
  });
  const bar = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState<{ left: number; top: number; natural: number } | null>(null);
  const position = picture?.position;
  useLayoutEffect(() => {
    const element = position === undefined ? null : editor.view.nodeDOM(position);
    const around = element instanceof HTMLElement ? element.closest("[data-pictures]") : null;
    if (!(element instanceof HTMLImageElement) || !around) {
      setPlace(null);
      return;
    }
    const measure = () => {
      const [inner, outer] = [element.getBoundingClientRect(), around.getBoundingClientRect()];
      setPlace({
        left: inner.left - outer.left + 6,
        top: inner.top - outer.top + around.scrollTop + 6,
        natural: element.naturalWidth,
      });
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    observer.observe(around);
    return () => observer.disconnect();
  }, [editor, position, picture?.width]);

  if (!picture || !place) {
    return null;
  }
  const choose = (width: number) => {
    editor.view.dispatch(editor.state.tr.setNodeAttribute(picture.position, "width", width));
    editor.view.focus();
  };
  return (
    <div
      ref={bar}
      role="group"
      aria-label={t("picture.size")}
      className="on-card absolute z-10 flex gap-0.5 rounded-full border bg-background p-0.5 shadow-float"
      style={{ left: place.left, top: place.top }}
      // The picture stays selected.
      onMouseDown={(event) => event.preventDefault()}
    >
      {WIDTHS.map(([label, limit]) => {
        const width = place.natural > 0 ? Math.min(place.natural, limit) : limit;
        const isOriginal = limit === MAX_WIDTH;
        const isCurrent = picture.width === width || (isOriginal && picture.width === null);
        return (
          <Button
            key={label}
            variant="ghost"
            size="sm"
            aria-pressed={isCurrent}
            // A small picture has no smaller sizes.
            disabled={!isOriginal && place.natural > 0 && place.natural <= limit}
            className={cn(isCurrent && "bg-selected")}
            onClick={() => choose(width)}
          >
            {t(label)}
          </Button>
        );
      })}
    </div>
  );
}
