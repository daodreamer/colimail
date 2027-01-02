// The formatting buttons in one line. Those without room are in the list at its end. Tab reaches
// them as one, and the arrow keys move between them.
import type { Mark as PMMark } from "@tiptap/pm/model";
import { useEditorState, type Editor } from "@tiptap/react";
import {
  Baseline,
  BetweenHorizontalEnd,
  BetweenHorizontalStart,
  BetweenVerticalEnd,
  BetweenVerticalStart,
  Bold,
  ChevronDown,
  Columns3,
  Ellipsis,
  Heading1,
  Heading2,
  Highlighter,
  ImagePlus,
  Italic,
  Link,
  List,
  ListIndentDecrease,
  ListIndentIncrease,
  ListOrdered,
  Minus,
  NotepadTextDashed,
  PaintRoller,
  Redo2,
  RemoveFormatting,
  Rows3,
  Signature,
  Strikethrough,
  Table,
  TextAlignCenter,
  TextAlignEnd,
  TextAlignStart,
  TextQuote,
  Trash2,
  Underline,
  Undo2,
  type LucideIcon,
} from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";

import { moveBetweenButtons, Popover, type Place } from "@/components/popover";
import { Button } from "@/components/ui/button";
import { useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { ariaKey, commandKey, redoKey, shiftCommandKey } from "@/shortcuts";

import { fontLabel, rememberFont, useFonts } from "./fonts";
import {
  align,
  clearFormats,
  copiedMarks,
  indent,
  paint,
  valueIn,
  type Align,
  type Font,
} from "./formats";
import { PICTURE_TYPES } from "./images";
import {
  ActionPanel,
  FontPanel,
  SizePanel,
  SWATCH_COLUMNS,
  SwatchPanel,
  TABLE_COLUMNS,
  TablePanel,
  type ActionItem,
} from "./panels";
import type { Ink, Marker } from "./palette";
import { afterComposition } from "./use-body";

type Item = {
  label: MessageKey;
  keys?: () => string;
  icon: LucideIcon;
  /** What to look for to show it as pressed. Those without it only do something. */
  mark?: string;
  run: (editor: Editor) => void;
};

const ITEMS = {
  undo: {
    label: "format.undo",
    keys: () => commandKey("Z"),
    icon: Undo2,
    run: (editor) => editor.chain().focus().undo().run(),
  },
  redo: {
    label: "format.redo",
    keys: redoKey,
    icon: Redo2,
    run: (editor) => editor.chain().focus().redo().run(),
  },
  bold: {
    label: "format.bold",
    keys: () => commandKey("B"),
    icon: Bold,
    mark: "bold",
    run: (editor) => editor.chain().focus().toggleBold().run(),
  },
  italic: {
    label: "format.italic",
    keys: () => commandKey("I"),
    icon: Italic,
    mark: "italic",
    run: (editor) => editor.chain().focus().toggleItalic().run(),
  },
  underline: {
    label: "format.underline",
    keys: () => commandKey("U"),
    icon: Underline,
    mark: "underline",
    run: (editor) => editor.chain().focus().toggleUnderline().run(),
  },
  strike: {
    label: "format.strike",
    keys: () => shiftCommandKey("S"),
    icon: Strikethrough,
    mark: "strike",
    run: (editor) => editor.chain().focus().toggleStrike().run(),
  },
  bullets: {
    label: "format.bullets",
    keys: () => shiftCommandKey("8"),
    icon: List,
    mark: "bulletList",
    run: (editor) => editor.chain().focus().toggleBulletList().run(),
  },
  numbers: {
    label: "format.numbers",
    keys: () => shiftCommandKey("7"),
    icon: ListOrdered,
    mark: "orderedList",
    run: (editor) => editor.chain().focus().toggleOrderedList().run(),
  },
  outdent: {
    label: "format.outdent",
    keys: () => commandKey("["),
    icon: ListIndentDecrease,
    run: (editor) => {
      editor.commands.focus();
      indent(editor, -1);
    },
  },
  indent: {
    label: "format.indent",
    keys: () => commandKey("]"),
    icon: ListIndentIncrease,
    run: (editor) => {
      editor.commands.focus();
      indent(editor, 1);
    },
  },
  quote: {
    label: "format.quote",
    keys: () => shiftCommandKey("B"),
    icon: TextQuote,
    mark: "blockquote",
    run: (editor) => editor.chain().focus().toggleBlockquote().run(),
  },
  heading: {
    label: "format.heading",
    icon: Heading1,
    mark: "heading1",
    run: (editor) => editor.chain().focus().toggleHeading({ level: 1 }).run(),
  },
  subheading: {
    label: "format.subheading",
    icon: Heading2,
    mark: "heading2",
    run: (editor) => editor.chain().focus().toggleHeading({ level: 2 }).run(),
  },
  rule: {
    label: "format.rule",
    icon: Minus,
    run: (editor) => editor.chain().focus().setHorizontalRule().run(),
  },
  clear: {
    label: "format.clear",
    keys: () => commandKey("\\"),
    icon: RemoveFormatting,
    run: clearFormats,
  },
} satisfies Record<string, Item>;

/** Those that open something. */
const PANELS = {
  font: { label: "format.font", icon: Baseline },
  size: { label: "format.size", icon: Baseline },
  ink: { label: "format.color", icon: Baseline },
  marker: { label: "format.marker", icon: Highlighter },
  align: { label: "format.align", icon: TextAlignStart },
  table: { label: "format.table", icon: Table },
  templates: { label: "template.all", icon: NotepadTextDashed },
  more: { label: "format.more", icon: Ellipsis },
} satisfies Record<string, { label: MessageKey; icon: LucideIcon }>;

type PanelName = keyof typeof PANELS;
type Name = keyof typeof ITEMS | PanelName | "link" | "picture" | "signature" | "painter";

/** What is in the line, for each width in pixels. */
const LINES: readonly { from: number; groups: readonly (readonly Name[])[] }[] = [
  {
    from: 920,
    groups: [
      ["undo", "redo"],
      ["font", "size"],
      ["bold", "italic", "underline", "strike", "ink", "marker"],
      ["bullets", "numbers", "align", "quote"],
      ["link", "picture", "signature", "templates", "table"],
      ["painter", "clear", "more"],
    ],
  },
  {
    from: 720,
    groups: [
      ["undo", "redo"],
      ["font", "size"],
      ["bold", "italic", "underline", "ink"],
      ["bullets", "numbers", "align"],
      ["link", "picture", "signature", "templates"],
      ["more"],
    ],
  },
  {
    from: 0,
    groups: [
      ["font", "size"],
      ["bold", "italic", "underline", "ink"],
      ["bullets", "link", "picture", "more"],
    ],
  },
];
/** Everything that can be missing there, in the order of the list. */
const REST: readonly (readonly Exclude<Name, "font" | "size" | "more">[])[] = [
  ["numbers", "align", "marker", "strike", "quote", "indent", "outdent"],
  ["signature", "templates"],
  ["heading", "subheading", "table", "rule"],
  ["painter", "clear", "undo", "redo"],
];

const MARKS = Object.values<Item>(ITEMS).flatMap(({ mark }) => mark ?? []);
const isPressed = (editor: Editor, mark: string) =>
  mark.startsWith("heading")
    ? editor.isActive("heading", { level: Number(mark.slice(-1)) })
    : editor.isActive(mark);

/** Which line fits. Before the first layout, as in tests, it is the longest one. */
function useLine(element: { current: HTMLElement | null }) {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const box = element.current;
    if (!box) {
      return;
    }
    setWidth(box.clientWidth);
    const observer = new ResizeObserver(() => setWidth(box.clientWidth));
    observer.observe(box);
    return () => observer.disconnect();
  }, []);
  const line = LINES.find(({ from }) => width === 0 || width >= from) ?? LINES[0];
  return (line as (typeof LINES)[number]).groups;
}

/** Copies the format of the text to what is selected next. */
function usePainter(editor: Editor) {
  const [marks, setMarks] = useState<readonly PMMark[] | null>(null);
  useEffect(() => {
    if (marks === null) {
      return;
    }
    const text = editor.view.dom;
    text.dataset.painting = "";
    // After the editor has read the new selection.
    const onSelected = () =>
      setTimeout(() => {
        if (!editor.isDestroyed && !editor.state.selection.empty) {
          setMarks(null);
          afterComposition(editor.view, () => paint(editor, marks));
        }
      });
    const onKeyUp = (event: globalThis.KeyboardEvent) => {
      // It is selected once Shift is released.
      if (event.key === "Shift") {
        onSelected();
      }
    };
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape") {
        setMarks(null);
      }
    };
    // Only what is selected in the text counts, not a click on something else.
    let isSelecting = false;
    const onPress = () => {
      isSelecting = true;
    };
    const onRelease = () => {
      if (isSelecting) {
        isSelecting = false;
        onSelected();
      }
    };
    text.addEventListener("mousedown", onPress);
    window.addEventListener("mouseup", onRelease);
    text.addEventListener("keyup", onKeyUp);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      delete text.dataset.painting;
      text.removeEventListener("mousedown", onPress);
      window.removeEventListener("mouseup", onRelease);
      text.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [editor, marks]);
  return {
    isOn: marks !== null,
    toggle: () => {
      setMarks(marks === null ? copiedMarks(editor.state) : null);
      editor.commands.focus();
    },
  };
}

export function Toolbar({
  editor,
  base,
  className,
  onLink,
  onPictures,
  signature,
  templates,
}: {
  editor: Editor;
  className?: string;
  /** What text has that says nothing about its font and size. */
  base: { font: string; size: number };
  onLink: () => void;
  /** Without it, the text cannot have pictures. */
  onPictures?: (files: readonly File[]) => void;
  /**
   * Adds the signature of the account, or leads to where one can be written. Not for
   * signatures.
   */
  signature?: { exists: boolean; onInsert: () => void };
  /**
   * The list of templates. It calls its argument with what to do when one is chosen. Not for
   * signatures and templates.
   */
  templates?: (choose: (work: () => void) => void) => ReactNode;
}) {
  const { t, locale } = useI18n();
  const fonts = useFonts();
  const now = useEditorState({
    editor,
    selector: ({ editor: current }) => ({
      marks: [...MARKS, "link"].filter((mark) => isPressed(current, mark)),
      font: valueIn<string>(current.state, "font", "family"),
      size: valueIn<number>(current.state, "size", "size"),
      ink: valueIn<Ink>(current.state, "ink", "color"),
      marker: valueIn<Marker>(current.state, "marker", "color"),
      align: (["center", "right"] as const).find((value) => current.isActive({ align: value })),
      isInTable: current.isActive("table"),
    }),
  });
  const bar = useRef<HTMLDivElement>(null);
  const line = useRef<HTMLDivElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  /** The only button that Tab reaches. */
  const [current, setCurrent] = useState(0);
  const [open, setOpen] = useState<{ name: PanelName; opener: Element; place: Place } | null>(null);
  const painter = usePainter(editor);
  const isOffered = (name: Name) =>
    (name !== "picture" || onPictures !== undefined) &&
    (name !== "signature" || signature !== undefined) &&
    (name !== "templates" || templates !== undefined);
  const groups = useLine(line).map((names) => names.filter(isOffered));
  const shown = new Set(groups.flat());
  const last = groups.flat().length - 1;
  if (current > last) {
    setCurrent(last);
  }

  const font = now.font === null ? base.font : now.font;
  const size = now.size === null ? base.size : now.size;
  const known = fonts.find(({ family }) => family === font);
  const fontName = known ? fontLabel(known, locale) : (font ?? "");

  /** Taking the focus also ends a composition, which keeps its text. */
  const change = (work: (editor: Editor) => void) => {
    setOpen(null);
    afterComposition(editor.view, () => work(editor));
  };
  const setOrUnset = (mark: string, attributes: Record<string, unknown> | null) =>
    change((it) =>
      attributes === null
        ? it.chain().focus().unsetMark(mark).run()
        : it.chain().focus().setMark(mark, attributes).run(),
    );
  const chooseFont = (chosen: Font) => {
    rememberFont(chosen.family);
    setOrUnset("font", chosen.family === base.font ? null : chosen);
  };
  const chooseSize = (chosen: number) =>
    setOrUnset("size", chosen === base.size ? null : { size: chosen });
  const chooseAlign = (value: Align | null) =>
    change((it) => {
      it.commands.focus();
      align(it, value);
    });

  const actions: Record<string, { label: MessageKey; icon: LucideIcon; keys?: string; isActive?: boolean; run: () => void }> = {
    ...Object.fromEntries(
      Object.entries<Item>(ITEMS).map(([name, { label, icon, keys, mark, run }]) => [
        name,
        {
          label,
          icon,
          keys: keys?.(),
          isActive: mark === undefined ? undefined : now.marks.includes(mark),
          run: () => change(run),
        },
      ]),
    ),
    link: {
      label: "format.link",
      icon: Link,
      keys: commandKey("K"),
      isActive: now.marks.includes("link"),
      run: () => change(onLink),
    },
    picture: {
      label: "format.picture",
      icon: ImagePlus,
      run: () => {
        setOpen(null);
        picker.current?.click();
      },
    },
    signature: {
      label: signature?.exists ? "format.signature" : "format.noSignature",
      icon: Signature,
      run: () => {
        if (signature) {
          change(signature.onInsert);
        }
      },
    },
    painter: {
      label: "format.painter",
      icon: PaintRoller,
      isActive: painter.isOn,
      run: () => change(painter.toggle),
    },
  };

  const listed = (name: (typeof REST)[number][number]): ActionItem => {
    if (name in PANELS) {
      const { label, icon } = PANELS[name as PanelName];
      const show = () => setOpen((it) => it && { ...it, name: name as PanelName });
      return { label, icon, onChoose: show };
    }
    const { label, icon, keys, isActive, run } = actions[name] as (typeof actions)[string];
    return { label, icon, keys, isChosen: isActive || undefined, onChoose: run };
  };
  const inTable = (label: MessageKey, icon: LucideIcon, work: (it: Editor) => void): ActionItem => ({
    label,
    icon,
    onChoose: () => change(work),
  });
  const panels: Record<PanelName, () => { content: ReactNode; columns?: number; focus?: string }> = {
    font: () => ({
      content: <FontPanel current={font} onChoose={chooseFont} />,
      focus: "input",
    }),
    size: () => ({
      content: <SizePanel current={size} onChoose={chooseSize} />,
      focus: "input",
    }),
    ink: () => ({
      content: (
        <SwatchPanel
          kind="ink"
          current={now.ink}
          onChoose={(color) => setOrUnset("ink", color === null ? null : { color })}
        />
      ),
      columns: SWATCH_COLUMNS.ink,
      focus: "[data-first], button",
    }),
    marker: () => ({
      content: (
        <SwatchPanel
          kind="marker"
          current={now.marker}
          onChoose={(color) => setOrUnset("marker", color === null ? null : { color })}
        />
      ),
      columns: SWATCH_COLUMNS.marker,
      focus: "[data-first], button",
    }),
    align: () => ({
      content: (
        <ActionPanel
          groups={[
            [
              {
                label: "format.left",
                icon: TextAlignStart,
                keys: shiftCommandKey("L"),
                isChosen: now.align === undefined,
                onChoose: () => chooseAlign(null),
              },
              {
                label: "format.center",
                icon: TextAlignCenter,
                keys: shiftCommandKey("E"),
                isChosen: now.align === "center",
                onChoose: () => chooseAlign("center"),
              },
              {
                label: "format.right",
                icon: TextAlignEnd,
                keys: shiftCommandKey("R"),
                isChosen: now.align === "right",
                onChoose: () => chooseAlign("right"),
              },
            ],
          ]}
        />
      ),
    }),
    table: () =>
      now.isInTable
        ? {
            content: (
              <ActionPanel
                groups={[
                  [
                    inTable("table.rowAbove", BetweenHorizontalStart, (it) =>
                      it.chain().focus().addRowBefore().run(),
                    ),
                    inTable("table.rowBelow", BetweenHorizontalEnd, (it) =>
                      it.chain().focus().addRowAfter().run(),
                    ),
                    inTable("table.columnBefore", BetweenVerticalStart, (it) =>
                      it.chain().focus().addColumnBefore().run(),
                    ),
                    inTable("table.columnAfter", BetweenVerticalEnd, (it) =>
                      it.chain().focus().addColumnAfter().run(),
                    ),
                  ],
                  [
                    inTable("table.deleteRow", Rows3, (it) => it.chain().focus().deleteRow().run()),
                    inTable("table.deleteColumn", Columns3, (it) =>
                      it.chain().focus().deleteColumn().run(),
                    ),
                    inTable("table.delete", Trash2, (it) => it.chain().focus().deleteTable().run()),
                  ],
                ]}
              />
            ),
          }
        : {
            content: (
              <TablePanel
                onChoose={(rows, columns) => change((it) => insertTable(it, rows, columns))}
              />
            ),
            columns: TABLE_COLUMNS,
          },
    templates: () => ({
      content: templates?.(change),
      focus: "button:not(:disabled)",
    }),
    more: () => ({
      content: (
        <ActionPanel
          groups={REST.map((names) => names.filter((name) => isOffered(name) && !shown.has(name)).map(listed))}
        />
      ),
    }),
  };

  const onKeyDown = (event: KeyboardEvent) => {
    const buttons = [...(bar.current?.querySelectorAll("button") ?? [])];
    const next = {
      ArrowRight: (current + 1) % buttons.length,
      ArrowLeft: (current - 1 + buttons.length) % buttons.length,
      Home: 0,
      End: buttons.length - 1,
    }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      setCurrent(next);
      buttons[next]?.focus();
    }
  };
  const toggle = (name: PanelName, opener: Element) => {
    if (open?.opener === opener) {
      setOpen(null);
      return;
    }
    const { left, bottom } = opener.getBoundingClientRect();
    setOpen({ name, opener, place: { x: left, y: bottom + 4 } });
  };
  /** A button that opens a panel. Those of the font and the size show the current value. */
  const opening = (name: PanelName, own: number) => {
    const { label, icon } = PANELS[name];
    const text = t(label);
    const Icon = name === "align" ? ALIGN_ICONS[now.align ?? "left"] : icon;
    const value = name === "font" ? fontName : name === "size" ? String(size ?? "") : null;
    const color = name === "ink" || name === "marker" ? now[name] : null;
    return (
      <Button
        key={name}
        variant="ghost"
        size="icon-sm"
        tabIndex={own === current ? 0 : -1}
        aria-label={value ? `${text} ${value}` : text}
        aria-haspopup={name === "font" || name === "size" ? "dialog" : "menu"}
        aria-expanded={open?.opener.getAttribute("data-panel") === name}
        data-panel={name}
        title={text}
        className={cn(
          name !== "more" && "w-10 gap-0.5",
          value !== null && "mr-0.5 justify-between bg-accent px-2.5 text-[13px]",
          name === "font" && "w-20 sm:w-28",
          name === "size" && "w-13.5",
          open?.opener.getAttribute("data-panel") === name && "bg-accent",
          name === "table" && now.isInTable && "bg-selected",
        )}
        onFocus={() => setCurrent(own)}
        onClick={({ currentTarget }) => toggle(name, currentTarget)}
      >
        {value === null ? (
          <span className="relative">
            <Icon />
            {(name === "ink" || name === "marker") && (
              <span
                aria-hidden
                className="absolute inset-x-px -bottom-1 h-0.75 rounded-full border border-input"
                style={
                  color ? { background: `var(--${name}-${color})`, borderColor: "transparent" } : {}
                }
              />
            )}
          </span>
        ) : (
          <span className="truncate">{value}</span>
        )}
        {name !== "more" && <ChevronDown className="size-3!" />}
      </Button>
    );
  };
  const panel = open && panels[open.name]();
  let index = -1;
  return (
    <div
      ref={bar}
      role="toolbar"
      aria-label={t("format.label")}
      className={cn(
        "mx-5.5 shrink-0 border-b py-1",
        // As with the lines above, this shows that the keyboard is in the text below.
        "group-has-[.ProseMirror:focus]/body:border-ring group-has-[.ProseMirror:focus]/body:shadow-[inset_0_-1px_0_var(--ring)]",
        className,
      )}
      onKeyDown={onKeyDown}
    >
      {/* The icons, not their buttons, start where the lines do. */}
      <div ref={line} className="-mx-2 flex items-center gap-0.5">
        {groups.map((group, position) => (
          <div
            key={group[0]}
            className={cn("flex gap-0.5", position > 0 && "ml-1 border-l pl-1.5")}
          >
            {group.map((name) => {
              index += 1;
              const own = index;
              if (name in PANELS) {
                return opening(name as PanelName, own);
              }
              const { label, icon: Icon, keys, isActive, run } = actions[name] as (typeof actions)[string];
              const text = t(label);
              return (
                <Button
                  key={name}
                  variant="ghost"
                  size="icon-sm"
                  tabIndex={own === current ? 0 : -1}
                  aria-label={text}
                  aria-pressed={isActive}
                  aria-keyshortcuts={keys && ariaKey(keys)}
                  title={keys ? `${text} (${keys})` : text}
                  className={cn(isActive && "bg-selected")}
                  onFocus={() => setCurrent(own)}
                  onClick={run}
                >
                  <Icon />
                </Button>
              );
            })}
          </div>
        ))}
      </div>
      {open && panel && (
        <Popover
          // Another panel in the same place takes the focus anew.
          key={open.name}
          role={open.name === "font" || open.name === "size" ? "dialog" : "menu"}
          label={t(PANELS[open.name].label)}
          place={open.place}
          opener={open.opener}
          focus={panel.focus}
          onKeyDown={(event, element) => {
            if (panel.focus !== "input") {
              moveBetweenButtons(event, element, panel.columns);
            }
          }}
          onClose={() => setOpen(null)}
        >
          {panel.content}
        </Popover>
      )}
      <input
        ref={picker}
        type="file"
        accept={PICTURE_TYPES.join(",")}
        multiple
        hidden
        onChange={(event) => {
          onPictures?.([...(event.target.files ?? [])]);
          // So that choosing the same file again counts as a change.
          event.target.value = "";
          editor.commands.focus();
        }}
      />
    </div>
  );
}

const ALIGN_ICONS = { left: TextAlignStart, center: TextAlignCenter, right: TextAlignEnd };

/** With a paragraph after it, or nobody could go on writing below. */
function insertTable(editor: Editor, rows: number, cols: number): void {
  editor
    .chain()
    .focus()
    .insertTable({ rows, cols, withHeaderRow: false })
    .command(({ tr, state }) => {
      const { paragraph } = state.schema.nodes;
      if (tr.doc.lastChild?.type.name === "table" && paragraph) {
        tr.insert(tr.doc.content.size, paragraph.create());
      }
      return true;
    })
    .run();
}
