// The signature at the end of a message. Its block has a digest of the original text, so that
// another account can replace it unless the user has changed it, also in a continued draft. Rust
// removes the block when the message is sent.
import { createNodeFromContent, getHTMLFromFragment, Node, type Editor } from "@tiptap/core";
import type { Fragment, Node as PMNode, Schema } from "@tiptap/pm/model";

/** 32 bits of FNV-1a, as in Rust. */
export function digest(html: string): string {
  let hash = 0x811c9dc5;
  for (const byte of new TextEncoder().encode(html)) {
    hash = Math.imul(hash ^ byte, 0x01000193);
  }
  return (hash >>> 0).toString(16).padStart(8, "0");
}

export const SignatureBlock = Node.create({
  name: "signature",
  group: "block",
  content: "block+",
  // Deleting backwards at its start does not take it apart.
  isolating: true,
  defining: true,
  addAttributes() {
    return {
      digest: {
        default: "",
        parseHTML: (element: HTMLElement) => element.getAttribute("data-signature") ?? "",
        renderHTML: ({ digest: value }: Record<string, unknown>) => ({
          "data-signature": String(value),
        }),
      },
    };
  },
  parseHTML() {
    return [{ tag: "div[data-signature]" }];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", HTMLAttributes, 0];
  },
});

/** The text of a new message with a signature below it. */
export function signed(html: string, signature: string | null): string {
  return signature === null
    ? html
    : `${html || "<p></p>"}<div data-signature="${digest(signature)}">${signature}</div>`;
}

const block = (schema: Schema, html: string) =>
  schema.nodes.signature?.create(
    { digest: digest(html) },
    createNodeFromContent(html, schema, {
      slice: true,
      parseOptions: { preserveWhitespace: "full" },
    }) as Fragment,
  );

/** Whether it is what was put there. */
export function isUntouched(node: PMNode): boolean {
  const html = getHTMLFromFragment(node.content, node.type.schema);
  return digest(html) === node.attrs.digest;
}

/** Whether the user has written nothing. */
export function isBlank(doc: PMNode): boolean {
  return doc.children.every((node) =>
    node.type.name === "signature"
      ? isUntouched(node)
      : node.type.name === "paragraph" && node.content.size === 0,
  );
}

/**
 * Puts the signature of another account into the text, unless the user has changed or deleted
 * the old one. `isNew` says whether nobody has seen the message without its signature.
 */
export function replaceSignature(
  editor: Editor,
  before: string | null,
  after: string | null,
  isNew: boolean,
): void {
  const { doc, schema, tr } = editor.state;
  const node = after === null ? null : block(schema, after);
  let place: { from: number; to: number } | null = null;
  doc.forEach((child, from) => {
    if (child.type.name === "signature" && isUntouched(child)) {
      place = { from, to: from + child.nodeSize };
    }
  });
  const hasOne = doc.children.some((child) => child.type.name === "signature");
  if (place === null) {
    if (hasOne || before !== null || !isNew || !node) {
      return;
    }
    place = { from: doc.content.size, to: doc.content.size };
  }
  const { from, to } = place as { from: number; to: number };
  if (node) {
    tr.replaceWith(from, to, node);
  } else if (from === 0 && to === doc.content.size) {
    // There has to be something.
    tr.replaceWith(from, to, schema.nodes.paragraph?.create() as PMNode);
  } else {
    tr.delete(from, to);
  }
  // Undoing something in the text must not bring back the one of the other account.
  editor.view.dispatch(tr.setMeta("addToHistory", false));
}

/** Whether the text has a signature, changed or not. */
export const hasSignature = (doc: PMNode) =>
  doc.children.some((node) => node.type.name === "signature");

/**
 * Adds a signature because the user asks for it: at the end, or below the paragraph with the
 * cursor if a message is quoted after that. An existing one is shown, and updated unless the
 * user has changed it.
 */
export function insertSignature(editor: Editor, html: string): void {
  if (hasSignature(editor.state.doc)) {
    replaceSignature(editor, html, html, false);
  } else {
    const { doc, schema, selection, tr } = editor.state;
    const here = selection.$to.depth > 0 ? selection.$to.after(1) : selection.to;
    let end = doc.content.size;
    doc.forEach((child, from) => {
      if (child.type.name === "blockquote" && from >= here) {
        end = here;
      }
    });
    const node = block(schema, html);
    if (node) {
      editor.view.dispatch(tr.insert(end, node));
    }
  }
  let place = 0;
  editor.state.doc.forEach((child, from) => {
    if (child.type.name === "signature") {
      place = from;
    }
  });
  // The view may not know places on the screen, for example while it is hidden.
  const element = editor.view.nodeDOM(place);
  if (element instanceof HTMLElement) {
    element.scrollIntoView?.({ block: "nearest" });
  }
  editor.commands.focus(null, { scrollIntoView: false });
}
