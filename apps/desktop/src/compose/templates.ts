// Puts templates into the text of a message, and makes them out of it. They have neither pictures
// nor a block for the signature.
import { createNodeFromContent, getHTMLFromFragment, type Editor } from "@tiptap/core";
import { closeHistory } from "@tiptap/pm/history";
import { Fragment, type Node as PMNode, type ResolvedPos, type Schema } from "@tiptap/pm/model";
import { TextSelection, type EditorState, type Transaction } from "@tiptap/pm/state";
import { CellSelection } from "@tiptap/pm/tables";
import { canSplit } from "@tiptap/pm/transform";

import { isUntouched } from "./signature";

const isEmptyLine = (node: PMNode | null) => node?.isTextblock === true && node.content.size === 0;

/** Leaves out pictures, which `onPicture` is called for, and keeps the text of a signature. */
function simplified(content: Fragment, onPicture: () => void = () => {}): Fragment {
  const nodes: PMNode[] = [];
  content.forEach((node) => {
    if (node.type.name === "picture") {
      onPicture();
    } else if (node.type.name === "signature") {
      nodes.push(...simplified(node.content, onPicture).content);
    } else {
      nodes.push(node.isLeaf ? node : node.copy(simplified(node.content, onPicture)));
    }
  });
  return Fragment.from(nodes);
}

function read(html: string, schema: Schema): Fragment {
  const parsed = createNodeFromContent(html, schema, {
    slice: false,
    parseOptions: { preserveWhitespace: "full" },
  }) as PMNode;
  return simplified(parsed.content);
}

/** What is selected, with what it needs around it to be a text of its own, but not its quotation. */
function selected({ doc, schema, selection }: EditorState): Fragment {
  if (selection instanceof CellSelection) {
    const { content } = selection.content();
    return content.firstChild?.type === schema.nodes.tableRow
      ? Fragment.from(schema.nodes.table?.create(null, content))
      : content;
  }
  const { $from, from, to } = selection;
  let { content } = doc.slice(from, to);
  for (let depth = $from.sharedDepth(to); depth > 0 && !doc.type.validContent(content); depth--) {
    content = Fragment.from($from.node(depth).copy(content));
  }
  return content;
}

/**
 * What a template of the selected text contains, and how many pictures it does not. `null` if
 * there is nothing to keep. A signature that goes along is left out unless the user has changed it,
 * and so are empty lines around the text.
 */
export function selectedText(state: EditorState): { html: string; pictures: number } | null {
  let pictures = 0;
  const all = selected(state);
  const own = all.content.filter((node) => node.type.name !== "signature" || !isUntouched(node));
  const nodes = simplified(Fragment.from(own.length > 0 ? own : all), () => pictures++).content;
  const isFull = (node: PMNode) => !isEmptyLine(node);
  const content = Fragment.from(
    nodes.slice(Math.max(0, nodes.findIndex(isFull)), nodes.findLastIndex(isFull) + 1),
  );
  let hasContent = false;
  content.descendants((node) => {
    hasContent ||=
      // A table or a line alone can be what the user wants, but not one that was around pictures.
      (pictures === 0 && /^(table|horizontalRule)$/.test(node.type.name)) ||
      (node.isText && node.text?.trim() !== "");
  });
  return hasContent ? { html: getHTMLFromFragment(content, state.schema), pictures } : null;
}

/** Deletes what is selected, except in a signature. Returns where it was. */
function makeRoom(tr: Transaction): number {
  let signature: { from: number; to: number } | null = null;
  tr.doc.forEach((node, from) => {
    if (node.type.name === "signature") {
      signature = { from, to: from + node.nodeSize };
    }
  });
  const block = signature as { from: number; to: number } | null;
  // Several if they are cells.
  const ranges = tr.selection.ranges.map(({ $from, $to }) => {
    const [from, to] = [$from.pos, $to.pos];
    if (!block || to <= block.from || from >= block.to) {
      return { from, to };
    }
    if (from > block.from) {
      const below = TextSelection.near(tr.doc.resolve(block.to)).from;
      return to < block.to ? { from: block.from, to: block.from } : { from: Math.min(below, to), to };
    }
    return { from, to: block.from };
  });
  const steps = tr.steps.length;
  for (const { from, to } of ranges) {
    const mapping = tr.mapping.slice(steps);
    if (to > from) {
      tr.delete(mapping.map(from), mapping.map(to, -1));
    }
  }
  return tr.mapping.slice(steps).map(ranges[0]?.from ?? 0, -1);
}

/**
 * Finds the place between blocks that is closest to `$at` in the node at `base`, and divides the
 * blocks around it if it is in the middle of them.
 */
function divide(tr: Transaction, $at: ResolvedPos, base: number): number {
  let { pos, depth } = $at;
  for (; depth > base; depth--) {
    if (pos === $at.end(depth)) {
      pos = $at.after(depth);
    } else if (pos === $at.start(depth)) {
      pos = $at.before(depth);
    } else {
      break;
    }
  }
  const levels = depth - base;
  if (levels === 0) {
    return pos;
  }
  if (canSplit(tr.doc, pos, levels)) {
    tr.split(pos, levels);
    return pos + levels;
  }
  // Such as in a table.
  return $at.after(base + 1);
}

/** Puts blocks where the cursor is. Returns where they end. */
function putBlocks(tr: Transaction, $at: ResolvedPos, content: Fragment, quote: number): number {
  const isInLine = $at.parent.isTextblock;
  const base = quote > 0 ? quote - 1 : isInLine ? $at.depth - 1 : $at.depth;
  if (base === $at.depth - 1 && isEmptyLine($at.parent)) {
    const index = $at.index(base);
    if ($at.node(base).canReplace(index, index + 1, content)) {
      tr.replaceWith($at.before(), $at.after(), content);
      return $at.before() + content.size;
    }
  }
  let place = divide(tr, $at, base);
  const $place = tr.doc.resolve(place);
  if (!$place.parent.canReplace($place.index(), $place.index(), content)) {
    // An item of a list starts with a paragraph.
    place = tr.mapping.map($at.after(base + 1));
  }
  tr.insert(place, content);
  return place + content.size;
}

/**
 * Puts a template where the cursor is, in place of what is selected. A signature stays as it is,
 * with the template above it, and a quotation is divided, so that the template is not a part of it.
 * All of it is one step to undo.
 */
export function insertTemplate(editor: Editor, html: string): void {
  const { schema, tr } = editor.state;
  const content = read(html, schema);
  if (content.content.every(isEmptyLine)) {
    return;
  }
  // Otherwise it would belong to what was typed just before.
  closeHistory(tr);
  const place = makeRoom(tr);
  let $at = tr.doc.resolve(place);
  if (!$at.parent.isTextblock && $at.parent.childCount === 1 && isEmptyLine($at.nodeAfter)) {
    // That is all that is left.
    $at = tr.doc.resolve($at.pos + 1);
  }
  let quote = 0;
  for (let depth = $at.depth; depth > 0; depth--) {
    if ($at.node(depth).type.name === "blockquote") {
      quote = depth;
    }
  }
  const only = content.childCount === 1 ? content.firstChild : null;
  const line = schema.nodes.paragraph?.create() as PMNode;
  let end: number;
  if ($at.parent.type.spec.code) {
    const text = content.textBetween(0, content.size, "\n", "\n");
    tr.insertText(text, $at.pos);
    end = $at.pos + text.length;
  } else if (only?.sameMarkup(line) && $at.parent.isTextblock && quote === 0) {
    tr.insert($at.pos, only.content);
    end = $at.pos + only.content.size;
  } else {
    end = putBlocks(tr, $at, content, quote);
    const after = tr.doc.resolve(end).nodeAfter;
    if (/^(table|horizontalRule)$/.test(content.lastChild?.type.name ?? "") && !after?.isTextblock) {
      // Nobody could go on writing below.
      tr.insert(end, line);
      end += 1;
    }
  }
  tr.setSelection(TextSelection.near(tr.doc.resolve(end), -1));
  editor.view.dispatch(tr.scrollIntoView());
  // What is typed next is another step.
  editor.view.dispatch(closeHistory(editor.state.tr));
  editor.commands.focus(null, { scrollIntoView: false });
}
