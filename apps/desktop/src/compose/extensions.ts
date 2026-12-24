// What the text of a message can contain. TipTap must not inject its styles, which the CSP would
// block; they are in styles.css.
import { Node, type Extensions } from "@tiptap/core";
import { Table, TableCell, TableHeader, TableRow } from "@tiptap/extension-table";
import { Link } from "@tiptap/extension-link";
import StarterKit from "@tiptap/starter-kit";

import { formats } from "./formats";
import { pictureAddress, pictureId } from "./images";
import { safeLink } from "./links";
import { SignatureBlock } from "./signature";

export type PictureAttributes = { id: string; alt: string | null; width: number | null };

/** A picture that Rust keeps. In the HTML of the message, its address is `cid:<id>`. */
export const Picture = Node.create({
  name: "picture",
  group: "inline",
  inline: true,
  draggable: true,
  addAttributes() {
    const width = (element: HTMLElement) => Number(element.getAttribute("width")) || null;
    return {
      id: {
        parseHTML: (element: HTMLElement) => pictureId(element.getAttribute("src")),
        renderHTML: ({ id }: Record<string, unknown>) => ({ src: `cid:${String(id)}` }),
      },
      alt: { default: null },
      width: { default: null, parseHTML: width },
    };
  },
  parseHTML() {
    return [
      {
        tag: "img[src]",
        getAttrs: (element) => (pictureId(element.getAttribute("src")) === null ? false : null),
      },
    ];
  },
  renderHTML({ HTMLAttributes }) {
    return ["img", HTMLAttributes];
  },
  // Only what is on the screen needs an address that works here.
  addNodeView() {
    return ({ node }) => {
      const { id, alt, width } = node.attrs as PictureAttributes;
      const dom = document.createElement("img");
      dom.src = pictureAddress(id);
      dom.alt = alt ?? "";
      if (width !== null) {
        dom.width = width;
      }
      return { dom };
    };
  },
});

/**
 * On the screen, links have no `href`. Browsers look up the servers of links in a page in advance
 * and connect to one as soon as the mouse button goes down, so somebody else's server would notice
 * that its address was pasted. `data-href` means nothing to them. The editor needs it, because it
 * sometimes reads its own elements again, such as after composing text in a link.
 */
const QuietLink = Link.extend({
  // Nothing else, or the tooltip below would be read as an attribute that has changed.
  addAttributes() {
    return {
      href: {
        default: null,
        parseHTML: (element: HTMLElement) =>
          element.getAttribute("href") ?? element.getAttribute("data-href"),
      },
    };
  },
  parseHTML() {
    const isSafe = (address: string | null) => address !== null && safeLink(address) !== null;
    return [
      {
        tag: "a",
        getAttrs: (element) =>
          isSafe(element.getAttribute("href") ?? element.getAttribute("data-href")) ? null : false,
      },
    ];
  },
  renderHTML({ HTMLAttributes }) {
    return ["a", { href: safeLink(String(HTMLAttributes.href)) }, 0];
  },
  addMarkView() {
    return ({ mark }) => {
      const dom = document.createElement("a");
      dom.title = String(mark.attrs.href);
      dom.dataset.href = dom.title;
      return { dom, contentDOM: dom };
    };
  },
});

/** Without the widths of columns, which are only good for changing them. */
const PlainTable = Table.extend({
  renderHTML({ HTMLAttributes }) {
    return ["table", HTMLAttributes, ["tbody", 0]];
  },
  addNodeView: () => null,
});

export const signatureExtensions: Extensions = [
  StarterKit.configure({
    heading: { levels: [1, 2, 3] },
    link: false,
    // It would add an empty line to the end of many messages, and a step to undo.
    trailingNode: false,
  }),
  QuietLink.configure({
    // Mail programs recognize addresses in text themselves.
    autolink: false,
    linkOnPaste: false,
    openOnClick: false,
    isAllowedUri: (address) => safeLink(address) !== null,
  }),
  PlainTable,
  TableRow,
  TableCell,
  TableHeader,
  ...formats,
];

export const extensions: Extensions = [...signatureExtensions, Picture, SignatureBlock];

/** Typing "- " or "1. " starts a list, as in other programs. Markdown would surprise people. */
export const INPUT_RULES = ["bulletList", "orderedList"];
