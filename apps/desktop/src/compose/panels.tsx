// What the buttons of the toolbar open: lists of fonts and sizes, colours, and the grid for a table.
import { Check, Ban, Baseline, Search, type LucideIcon } from "lucide-react";
import { useId, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";

import type { FontView } from "@/bindings/FontView";
import { useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { useSettings } from "@/settings";

import { fontLabel, useFontGroups } from "./fonts";
import type { Font } from "./formats";
import { INKS, MARKERS, type Ink, type Marker } from "./palette";
import { isSize, SIZES } from "./sizes";

type Option<T> = {
  key: string;
  label: string;
  /** What is typed is looked for in this. */
  text: string;
  value: T;
  isChosen: boolean;
  /** Its own look. */
  style?: { fontFamily?: string; fontSize?: number };
};
type OptionGroup<T> = { title: string | null; options: Option<T>[] };

/** A field above a list. The focus stays in the field, and the arrow keys move in the list. */
function Combo<T>({
  label,
  placeholder,
  icon: Icon,
  groups,
  typed,
  className,
  onChoose,
}: {
  label: string;
  placeholder?: string;
  icon?: LucideIcon;
  groups: readonly OptionGroup<T>[];
  /** What the text in the field means if it is not in the list. */
  typed?: (text: string) => T | null;
  className?: string;
  onChoose: (value: T) => void;
}) {
  const id = useId();
  const [text, setText] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const [marked, setMarked] = useState<number | null>(null);
  const query = text.trim().toLowerCase();
  const shown = useMemo(() => {
    if (query === "") {
      return groups.filter(({ options }) => options.length > 0);
    }
    const seen = new Set<string>();
    const options = groups
      .flatMap((group) => group.options)
      .filter((option) => {
        const isNew = option.text.includes(query) && !seen.has(option.text);
        seen.add(option.text);
        return isNew;
      });
    // What starts like that comes first.
    options.sort((a, b) => Number(b.text.startsWith(query)) - Number(a.text.startsWith(query)));
    return options.length > 0 ? [{ title: null, options }] : [];
  }, [groups, query]);
  const all = shown.flatMap(({ options }) => options);
  const chosen = all.findIndex(({ isChosen }) => isChosen);
  // Without a search, Enter must not choose anything by accident.
  const current = marked ?? (query === "" ? chosen : typed ? -1 : 0);

  useLayoutEffect(() => {
    const option = list.current?.querySelector<HTMLElement>("[data-current]");
    if (option && list.current) {
      const top = option.offsetTop - list.current.clientHeight / 2;
      if (marked === null) {
        list.current.scrollTop = query === "" ? top : 0;
      } else {
        option.scrollIntoView?.({ block: "nearest" });
      }
    }
  }, [marked, query, groups]);

  const onKeyDown = (event: KeyboardEvent) => {
    const count = all.length;
    const next = {
      ArrowDown: current + 1,
      ArrowUp: current === -1 ? count - 1 : current - 1,
      PageDown: Math.min(current + 9, count - 1),
      PageUp: Math.max(current - 9, 0),
    }[event.key];
    if (next !== undefined && count > 0) {
      event.preventDefault();
      setMarked((next + count) % count);
    } else if (event.key === "Enter" && !event.nativeEvent.isComposing) {
      event.preventDefault();
      const value = all[current]?.value ?? (query === "" ? undefined : typed?.(query));
      if (value !== undefined && value !== null) {
        onChoose(value);
      }
    }
  };
  let index = -1;
  return (
    <div className={className}>
      <label className="mb-1 flex h-8 items-center gap-2 rounded-full border border-input px-3 focus-within:outline-2 focus-within:-outline-offset-1 focus-within:outline-ring">
        {Icon && <Icon aria-hidden className="size-3.5 shrink-0 text-muted-foreground" />}
        <input
          type="text"
          role="combobox"
          aria-label={label}
          aria-expanded
          aria-controls={id}
          aria-activedescendant={current === -1 ? undefined : `${id}-${current}`}
          aria-autocomplete="list"
          inputMode={typed ? "numeric" : undefined}
          spellCheck={false}
          autoComplete="off"
          placeholder={placeholder}
          value={text}
          className="min-w-0 flex-1 bg-transparent outline-none placeholder:text-muted-foreground"
          onChange={(event) => {
            setText(event.target.value);
            setMarked(null);
          }}
          onKeyDown={onKeyDown}
        />
      </label>
      <div
        ref={list}
        id={id}
        role="listbox"
        aria-label={label}
        className="relative max-h-[min(20rem,55vh)] overflow-y-auto"
      >
        {shown.map((group, position) => (
          <div key={group.title ?? position} role="group" aria-label={group.title ?? undefined}>
            {group.title !== null && (
              <p aria-hidden className="px-2.5 pt-1.5 pb-0.5 text-xs text-muted-foreground">
                {group.title}
              </p>
            )}
            {group.options.map((option) => {
              index += 1;
              const own = index;
              return (
                <div
                  key={option.key}
                  id={`${id}-${own}`}
                  role="option"
                  aria-selected={option.isChosen}
                  data-current={own === current ? "" : undefined}
                  className={cn(
                    // Those out of sight cost nothing, although each has another font.
                    "flex h-8 cursor-default items-center gap-3 rounded-item px-2.5 [contain-intrinsic-height:2rem] [content-visibility:auto] hover:bg-accent",
                    own === current && "bg-accent",
                  )}
                  onClick={() => onChoose(option.value)}
                >
                  <span className="min-w-0 flex-1 truncate leading-8" style={option.style}>
                    {option.label}
                  </span>
                  {option.isChosen && <Check aria-hidden className="size-4 shrink-0" />}
                </div>
              );
            })}
          </div>
        ))}
      </div>
    </div>
  );
}

export function FontPanel({
  current,
  onChoose,
}: {
  /** `undefined` if there are several. */
  current: string | undefined;
  onChoose: (font: Font) => void;
}) {
  const { t, locale } = useI18n();
  const { recentFonts } = useSettings();
  const { chinese, western } = useFontGroups(locale);
  const groups = useMemo(() => {
    const option = (font: FontView): Option<Font> => ({
      key: font.family,
      label: fontLabel(font, locale),
      text: `${fontLabel(font, locale)}\n${font.family}\n${font.chineseName ?? ""}`.toLowerCase(),
      value: { family: font.family, kind: font.kind },
      isChosen: font.family === current,
      style: { fontFamily: font.stack, fontSize: 15 },
    });
    const all = new Map([...chinese, ...western].map((font) => [font.family, font]));
    const recent = recentFonts.flatMap((name) => all.get(name) ?? []);
    const sets = [
      { title: t("format.fonts.chinese"), options: chinese.map(option) },
      { title: t("format.fonts.western"), options: western.map(option) },
    ];
    return [
      { title: t("format.fonts.recent"), options: recent.map(option) },
      ...(locale === "zh" ? sets : sets.reverse()),
    ];
  }, [chinese, western, recentFonts, current, locale, t]);
  return (
    <Combo
      label={t("format.font")}
      placeholder={t("format.search")}
      icon={Search}
      groups={groups}
      className="w-60"
      onChoose={onChoose}
    />
  );
}

export function SizePanel({
  current,
  onChoose,
}: {
  current: number | undefined;
  onChoose: (size: number) => void;
}) {
  const { t } = useI18n();
  const groups = useMemo(
    () => [
      {
        title: null,
        options: SIZES.map((size) => ({
          key: String(size),
          label: String(size),
          text: String(size),
          value: size as number,
          isChosen: size === current,
          style: { fontSize: Math.min(size, 24) },
        })),
      },
    ],
    [current],
  );
  return (
    <Combo
      label={t("format.size")}
      placeholder={current === undefined ? undefined : String(current)}
      groups={groups}
      typed={(text) => (isSize(Number(text)) ? Number(text) : null)}
      className="w-28"
      onChoose={onChoose}
    />
  );
}

export const SWATCH_COLUMNS = { ink: 5, marker: 6 } as const;

/** Its names are those of the colours, with "none" for no colour. */
export function SwatchPanel({
  kind,
  current,
  onChoose,
}: {
  kind: "ink" | "marker";
  current: Ink | Marker | null | undefined;
  onChoose: (color: string | null) => void;
}) {
  const { t } = useI18n();
  const names = Object.keys(kind === "ink" ? INKS : MARKERS) as (Ink | Marker)[];
  const None = kind === "ink" ? Baseline : Ban;
  return (
    <div className={cn("grid gap-1.5 p-2", kind === "ink" ? "grid-cols-5" : "grid-cols-6")}>
      {[null, ...names].map((name) => {
        const label = t(
          name === null ? (kind === "ink" ? "color.automatic" : "color.none") : `color.${name}`,
        );
        const isCurrent = name === current;
        return (
          <button
            key={name ?? ""}
            type="button"
            role="menuitemradio"
            aria-checked={isCurrent}
            aria-label={label}
            title={label}
            tabIndex={-1}
            data-first={isCurrent ? "" : undefined}
            className={cn(
              "grid size-7.5 place-items-center rounded-full",
              name === null && "border border-input text-muted-foreground",
              isCurrent && "ring-2 ring-ring ring-offset-2 ring-offset-background",
              kind === "ink" ? "text-background" : "text-foreground",
            )}
            style={name === null ? undefined : { background: `var(--${kind}-${name})` }}
            onClick={() => onChoose(name)}
          >
            {name === null ? (
              <None aria-hidden className="size-3.5 text-muted-foreground" />
            ) : (
              isCurrent && <Check aria-hidden className="size-4" />
            )}
          </button>
        );
      })}
    </div>
  );
}

const ROWS = 6;
export const TABLE_COLUMNS = 8;

/** Chooses how large a new table is. */
export function TablePanel({ onChoose }: { onChoose: (rows: number, columns: number) => void }) {
  const { t } = useI18n();
  const [size, setSize] = useState({ rows: 1, columns: 1 });
  return (
    <div className="p-2">
      <p aria-hidden className="mb-1.5 text-xs text-muted-foreground">
        {size.rows} × {size.columns}
      </p>
      <div className="grid grid-cols-8 gap-0.75">
        {Array.from({ length: ROWS * TABLE_COLUMNS }, (_, index) => {
          const rows = Math.floor(index / TABLE_COLUMNS) + 1;
          const columns = (index % TABLE_COLUMNS) + 1;
          const isInside = rows <= size.rows && columns <= size.columns;
          return (
            <button
              key={index}
              type="button"
              role="menuitem"
              tabIndex={-1}
              aria-label={t("table.size", { rows, columns })}
              className={cn(
                "size-4.5 rounded-[4px] border border-input -outline-offset-1",
                isInside && "border-primary bg-selected",
              )}
              onFocus={() => setSize({ rows, columns })}
              onPointerEnter={() => setSize({ rows, columns })}
              onClick={() => onChoose(rows, columns)}
            />
          );
        })}
      </div>
    </div>
  );
}

export type ActionItem = {
  label: MessageKey;
  icon: LucideIcon;
  keys?: string;
  /** For those of which one is chosen. */
  isChosen?: boolean;
  onChoose: () => void;
};

/** Items in groups, with lines in between. */
export function ActionPanel({ groups }: { groups: readonly (readonly ActionItem[])[] }) {
  const { t } = useI18n();
  return (
    <div className="max-h-[min(34rem,75vh)] min-w-44 overflow-y-auto">
      {groups
        .filter((group) => group.length > 0)
        .map((group, index) => (
          <div
            key={group[0]?.label}
            role="group"
            className={cn(index > 0 && "mt-1 border-t pt-1")}
          >
            {group.map(({ label, icon: Icon, keys, isChosen, onChoose }) => (
              <button
                key={label}
                type="button"
                role={isChosen === undefined ? "menuitem" : "menuitemradio"}
                aria-checked={isChosen}
                tabIndex={-1}
                className={cn(
                  "flex h-8 w-full items-center gap-2.5 rounded-item px-2.5 text-left -outline-offset-2 hover:bg-accent focus:bg-accent",
                  isChosen && "bg-selected",
                )}
                onClick={onChoose}
              >
                <Icon aria-hidden className="size-4 shrink-0 text-muted-foreground" />
                <span className="flex-1 whitespace-nowrap">{t(label)}</span>
                {keys && <span className="ml-4 text-xs text-muted-foreground">{keys}</span>}
              </button>
            ))}
          </div>
        ))}
    </div>
  );
}
