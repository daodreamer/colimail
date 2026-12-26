// How text looks beyond bold and the like: its font, size and colours, and how paragraphs are aligned
// and indented.
//
// In the HTML of a message, all of it is in styles, which other programs understand as well. Rust reads
// them again when the message is sent, and writes what it knows (`outgoing.rs`). On the screen, colours
// depend on the theme, so there the elements have attributes instead.
import { Extension, Mark, type Editor, type Extensions } from "@tiptap/core";
import type { Mark as PMMark, Node as PMNode } from "@tiptap/pm/model";
import { Plugin, type EditorState } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";

import type { FontKind } from "@/bindings/FontKind";
import type { FontView } from "@/bindings/FontView";
import { hasContextMenu } from "@/components/popover";

import { css } from "./css";
import { isSize } from "./sizes";
import { inkOf, INKS, markerOf, MARKERS, type Ink, type Marker } from "./palette";

export type Font = { family: string; kind: FontKind };
export type Align = "center" | "right";

const INDENT_EM = 2;
export const MAX_INDENT = 8;

/** The same names are allowed as in Rust, where they are checked again. */
const NAME = /^(?=.*[\p{L}\p{N}])[\p{L}\p{N}_.&+()-](?:[\p{L}\p{N} _.&+()-]{0,98}[\p{L}\p{N}_.&+()-])?$/u;
const KINDS: readonly FontKind[] = ["sans-serif", "serif", "monospace"];

/** The fonts of this computer by their names in lower case, once they are known. */
const installed = new Map<string, FontView>();

/**
 * The font in a style. In what the user has written, only the first name counts, because the others
 * replace it on other computers. Elsewhere it is the first one that can be shown here.
 */
export function readFont(element: Element, isOwn = true): Font | null {
  const names = css(element)
    .fontFamily.split(",")
    .map((name) => name.trim().replace(/^(["'])(.*)\1$/, "$2"));
  const here = names.map((name) => installed.get(name.toLowerCase()));
  const found = isOwn || installed.size === 0 ? here[0] : here.find((font) => font !== undefined);
  if (found) {
    return { family: found.family, kind: found.kind };
  }
  if (!isOwn && installed.size > 0) {
    return null;
  }
  const [family = ""] = names;
  const kind = KINDS.find((keyword) => names.slice(1).includes(keyword));
  return NAME.test(family) && !(KINDS as readonly string[]).includes(family)
    ? { family, kind: kind ?? "sans-serif" }
    : null;
}

const SIZE_WORDS: Record<string, number | undefined> = {
  "xx-small": 9,
  "x-small": 10,
  small: 13,
  medium: 16,
  large: 18,
  "x-large": 24,
  "xx-large": 32,
  "xxx-large": 48,
};

/** `around` is the size of the text around it. */
export function readSize(element: Element, around = 14): number | null {
  const { fontSize } = css(element);
  const [, number, unit = ""] = /^([\d.]+)(px|pt|em|rem|%)$/.exec(fontSize) ?? [];
  const pixels = { px: 1, pt: 4 / 3, em: around, rem: 16, "%": around / 100 }[unit] ?? 0;
  const size = SIZE_WORDS[fontSize] ?? Math.round(Number(number) * pixels);
  return isSize(size) ? size : null;
}

export const readInk = (element: Element) => inkOf(css(element).color);
export const readMarker = (element: Element) => markerOf(css(element).backgroundColor);

export function readAlign(element: Element): Align | null {
  const align = css(element).textAlign;
  return align === "center" || align === "right" ? align : null;
}

export function readIndent(element: Element): number {
  const [, number, unit = ""] = /^([\d.]+)(em|px|pt)$/.exec(css(element).marginLeft) ?? [];
  // Other programs go this far for each level: Gmail 40 pixels, Outlook half an inch.
  const step = { em: INDENT_EM, px: 40, pt: 36 }[unit];
  return step === undefined ? 0 : Math.min(MAX_INDENT, Math.round(Number(number) / step));
}

export const fontStyle = ({ family, kind }: Font) => `font-family: "${family}", ${kind}`;
export const alignStyle = (align: Align) => `text-align: ${align}`;
export const indentStyle = (level: number) => `margin-left: ${level * INDENT_EM}em`;

/** What stands for each font on the screen, which is the same as in a message. */
const showFont = (element: HTMLElement, { family, kind }: Font) => {
  element.style.fontFamily = installed.get(family.toLowerCase())?.stack ?? `"${family}", ${kind}`;
};

/** Shows text in the fonts of this computer, once they are known. */
export function showStacks(fonts: readonly FontView[], editor: Editor): void {
  for (const font of fonts) {
    // Word writes the Chinese names.
    for (const name of [font.chineseName, font.family]) {
      if (name !== null) {
        installed.set(name.toLowerCase(), font);
      }
    }
  }
  for (const element of editor.view.dom.querySelectorAll<HTMLElement>("[data-font]")) {
    const { font: family = "", kind = "sans-serif" } = element.dataset;
    showFont(element, { family, kind: kind as FontKind });
  }
}

/** A mark that is a `<span>` with one style in a message, and with one attribute on the screen. */
function spanMark<Attributes extends Record<string, unknown>>(
  name: string,
  attributes: readonly (keyof Attributes & string)[],
  read: (element: HTMLElement) => Attributes | null,
  style: (attributes: Attributes) => string,
  show: (element: HTMLElement, attributes: Attributes) => void,
) {
  return Mark.create({
    name,
    addAttributes: () =>
      Object.fromEntries(attributes.map((key) => [key, { default: null, rendered: false }])),
    // The element can have other styles, which are for the other marks.
    parseHTML: () => [{ tag: "span", consuming: false, getAttrs: (element) => read(element) ?? false }],
    renderHTML: ({ mark }) => ["span", { style: style(mark.attrs as Attributes) }, 0],
    addMarkView: () =>
      ({ mark }) => {
        const dom = document.createElement("span");
        show(dom, mark.attrs as Attributes);
        return { dom, contentDOM: dom };
      },
  });
}

const FontMark = spanMark<Font>(
  "font",
  ["family", "kind"],
  (element) => {
    const { font, kind } = element.dataset;
    return font ? { family: font, kind: kind as FontKind } : readFont(element);
  },
  fontStyle,
  (element, font) => {
    element.dataset.font = font.family;
    element.dataset.kind = font.kind;
    showFont(element, font);
  },
);

const SizeMark = spanMark<{ size: number }>(
  "size",
  ["size"],
  (element) => {
    const size = Number(element.dataset.size) || readSize(element);
    return size === null ? null : { size };
  },
  ({ size }) => `font-size: ${size}px`,
  (element, { size }) => {
    element.style.fontSize = `${size}px`;
  },
);

const InkMark = spanMark<{ color: Ink }>(
  "ink",
  ["color"],
  (element) => {
    const color = (element.dataset.ink as Ink | undefined) ?? readInk(element);
    return color === null ? null : { color };
  },
  ({ color }) => `color: ${INKS[color]}`,
  (element, { color }) => {
    element.dataset.ink = color;
  },
);

const MarkerMark = spanMark<{ color: Marker }>(
  "marker",
  ["color"],
  (element) => {
    const color = (element.dataset.marker as Marker | undefined) ?? readMarker(element);
    return color === null ? null : { color };
  },
  ({ color }) => `background-color: ${MARKERS[color]}`,
  (element, { color }) => {
    element.dataset.marker = color;
  },
);

/** Changes the attributes of every paragraph and heading in the selection. */
function changeBlocks(editor: Editor, change: (node: PMNode) => Record<string, unknown>): boolean {
  return editor.commands.command(({ tr, state }) => {
    for (const { $from, $to } of state.selection.ranges) {
      state.doc.nodesBetween($from.pos, $to.pos, (node, position) => {
        if (BLOCKS.includes(node.type.name)) {
          tr.setNodeMarkup(position, undefined, { ...node.attrs, ...change(node) });
        }
      });
    }
    return true;
  });
}
const BLOCKS = ["paragraph", "heading"];

export const align = (editor: Editor, value: Align | null) =>
  changeBlocks(editor, () => ({ align: value }));

/** Lists have levels of their own. */
export function indent(editor: Editor, step: 1 | -1): boolean {
  if (editor.isActive("listItem")) {
    return step === 1
      ? editor.commands.sinkListItem("listItem")
      : editor.commands.liftListItem("listItem");
  }
  return changeBlocks(editor, ({ attrs }) => ({
    indent: Math.min(MAX_INDENT, Math.max(0, Number(attrs.indent) + step)),
  }));
}

/** Leaves nothing but the text, the links and the pictures. */
export function clearFormats(editor: Editor): void {
  editor
    .chain()
    .focus()
    .unsetAllMarks()
    .clearNodes()
    .command(({ tr }) => {
      tr.setStoredMarks([]);
      return true;
    })
    .run();
  changeBlocks(editor, () => ({ align: null, indent: 0 }));
}

const Blocks = Extension.create({
  name: "blocks",
  addGlobalAttributes: () => [
    {
      types: BLOCKS,
      attributes: {
        align: {
          default: null,
          parseHTML: (element: HTMLElement) => element.dataset.align ?? readAlign(element),
          renderHTML: ({ align: value }) => (value ? { style: alignStyle(value as Align) } : {}),
        },
        indent: {
          default: 0,
          parseHTML: (element: HTMLElement) =>
            Number(element.dataset.indent) || readIndent(element),
          renderHTML: ({ indent: level }) => (level ? { style: indentStyle(level as number) } : {}),
        },
      },
    },
  ],
  addKeyboardShortcuts() {
    const { editor } = this;
    return {
      "Mod-Shift-l": () => align(editor, null),
      "Mod-Shift-e": () => align(editor, "center"),
      "Mod-Shift-r": () => align(editor, "right"),
      "Mod-]": () => indent(editor, 1),
      "Mod-[": () => indent(editor, -1),
      "Mod-\\": () => {
        clearFormats(editor);
        return true;
      },
      // As in other programs, before it joins the paragraph with the one above.
      Backspace: () => {
        const { empty, $from } = editor.state.selection;
        const isIndented = empty && $from.parentOffset === 0 && Number($from.parent.attrs.indent) > 0;
        return isIndented && !editor.isActive("listItem") && indent(editor, -1);
      },
    };
  },
});

/** Browsers do not show what is selected in the text while a field has the focus. */
const SelectionFromAfar = Extension.create({
  name: "selectionFromAfar",
  addProseMirrorPlugins() {
    const { editor } = this;
    return [
      new Plugin({
        props: {
          decorations: ({ doc, selection }) =>
            // The browser goes on showing it then, and changing the text would make it forget which
            // words are spelled wrong.
            editor.isFocused || selection.empty || hasContextMenu()
              ? null
              : DecorationSet.create(doc, [
                  Decoration.inline(selection.from, selection.to, { "data-selected": "" }),
                ]),
        },
      }),
    ];
  },
});

export const formats: Extensions = [
  FontMark,
  SizeMark,
  InkMark,
  MarkerMark,
  Blocks,
  SelectionFromAfar,
];

/** The marks that the next text gets, or those of the text in the selection, one list for each part. */
function marksIn(state: EditorState): (readonly PMMark[])[] {
  const { selection, storedMarks, doc } = state;
  if (selection.empty) {
    return [storedMarks ?? selection.$from.marks()];
  }
  const found: (readonly PMMark[])[] = [];
  for (const { $from, $to } of selection.ranges) {
    doc.nodesBetween($from.pos, $to.pos, (node) => {
      if (node.isText) {
        found.push(node.marks);
      }
    });
  }
  return found.length > 0 ? found : [selection.$from.marks()];
}

/**
 * The value of an attribute of a mark in the whole selection: `null` if nothing has the mark, and
 * `undefined` if it is not the same everywhere.
 */
export function valueIn<T>(state: EditorState, mark: string, attribute: string): T | null | undefined {
  const values = new Set(
    marksIn(state).map((marks) => {
      const found = marks.find(({ type }) => type.name === mark);
      return found ? (found.attrs[attribute] as T) : null;
    }),
  );
  return values.size === 1 ? [...values][0] : undefined;
}

/** What is copied from one text to another. Links stay where they are. */
export const copiedMarks = (state: EditorState): readonly PMMark[] =>
  (marksIn(state)[0] ?? []).filter(({ type }) => type.name !== "link");

/** Gives the selected text the formats that were copied, and no others. */
export function paint(editor: Editor, marks: readonly PMMark[]): void {
  editor
    .chain()
    .focus()
    .command(({ tr, state }) => {
      for (const { $from, $to } of state.selection.ranges) {
        for (const type of Object.values(state.schema.marks)) {
          if (type.name !== "link") {
            tr.removeMark($from.pos, $to.pos, type);
          }
        }
        for (const mark of marks) {
          tr.addMark($from.pos, $to.pos, mark);
        }
      }
      return true;
    })
    .run();
}
