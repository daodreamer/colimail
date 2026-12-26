// Cleans HTML from the clipboard: from Word, web pages, other mail programs and the editor itself.
//
// Nothing is removed from the pasted document. Instead, a new one is built from what is known to be
// useful, so anything unexpected is left out. The pasted document belongs to a `DOMParser`, which
// neither runs scripts nor loads anything.
import { css } from "./css";
import {
  MAX_INDENT,
  readAlign,
  readFont,
  readIndent,
  readInk,
  readMarker,
  readSize,
  type Align,
  type Font,
} from "./formats";
import { realText, safeLink } from "./links";
import { pictureId } from "./images";
import type { Ink, Marker } from "./palette";

/** Kept as they are, without attributes. */
const KEPT = new Set(
  "p div br hr h1 h2 h3 h4 h5 h6 ul ol li blockquote pre table tbody tr td th".split(" "),
);
/** Other elements that start a new line. */
const BLOCKS = new Set(
  (
    "section article header footer main aside nav address figure figcaption center dl dt dd form " +
    "fieldset legend details summary menu hgroup caption"
  ).split(" "),
);
/** Left out with everything in them. */
const DROPPED = new Set(
  (
    "script style head title meta link base template noscript iframe frame object embed applet " +
    "svg math canvas audio video source track map input select textarea datalist dialog xml"
  ).split(" "),
);
const HEADINGS = /^h[4-6]$/;

type Formats = {
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  code: boolean;
  /** Whether line breaks in the source are visible. */
  isPre: boolean;
  link: string | null;
  /** The address of that link as it was pasted. */
  linkSource: string;
  font: Font | null;
  size: number | null;
  ink: Ink | null;
  marker: Marker | null;
  /** Those of the blocks around it, which apply to the paragraphs in them. */
  align: Align | null;
  indent: number;
};

const PLAIN: Formats = {
  bold: false,
  italic: false,
  underline: false,
  strike: false,
  code: false,
  isPre: false,
  link: null,
  linkSource: "",
  font: null,
  size: null,
  ink: null,
  marker: null,
  align: null,
  indent: 0,
};

export type Cleaned = {
  html: string;
  /** Whether there is anything but pictures that could not be kept. */
  hasContent: boolean;
  /** How many visible pictures were left out. */
  droppedPictures: number;
};

const CJK = "[\\p{Script=Han}\\p{Script=Hiragana}\\p{Script=Katakana}\\u3000-\\u303f\\uff00-\\uffef]";
// Word breaks lines in its source anywhere in Chinese text, where a space would be wrong.
const BREAK_IN_CJK = new RegExp(`(?<=${CJK})[ \\t]*\\r?\\n[ \\t]*(?=${CJK})`, "gu");

const styleOf = (element: Element) => element.getAttribute("style") ?? "";

function isHidden(element: Element): boolean {
  const style = css(element);
  return (
    element.hasAttribute("hidden") ||
    style.display === "none" ||
    style.visibility === "hidden" ||
    /mso-hide\s*:\s*all/i.test(styleOf(element))
  );
}

/**
 * Says how something looks in attributes that the editor reads (`formats.ts`). Styles would do as well,
 * but the CSP reports each one when the editor parses the text.
 */
function write(element: HTMLElement, look: Record<string, string | number | null | undefined>): void {
  for (const [name, value] of Object.entries(look)) {
    if (value !== null && value !== undefined) {
      element.dataset[name] = String(value);
    }
  }
}

const BLOCK_TAGS = [...KEPT, ...BLOCKS].filter((tag) => tag !== "br").join();
/** Whether it starts new lines, rather than being a part of one. */
const isBlock = (element: Element) => element.matches(BLOCK_TAGS);
const hasBlocks = (element: Element) => element.querySelector(BLOCK_TAGS) !== null;

/** Gmail indents with these. Its quotations have a line at the side. */
const isIndentation = (element: Element) =>
  element.localName === "blockquote" && css(element).borderLeftStyle === "none";

/** Words that say that it is as around the element. */
const isAsAround = (value: string) => /^(|inherit|unset|revert|revert-layer|currentcolor)$/i.test(value);

/**
 * Adds how the text looks. What an element says replaces what is around it, also if it is nothing that
 * the user could choose, such as black text in a red paragraph.
 */
function addLook(element: Element, formats: Formats, isOwn: boolean): void {
  const style = css(element);
  if (!isAsAround(style.fontFamily)) {
    formats.font = readFont(element, isOwn);
  }
  if (!isAsAround(style.fontSize)) {
    formats.size = readSize(element, formats.size ?? undefined);
  }
  if (formats.link !== null) {
    // Links have a colour of their own.
    formats.ink = null;
  } else if (!isAsAround(style.color)) {
    formats.ink = readInk(element);
  }
  if (!isBlock(element)) {
    // The background of a block belongs to the page.
    if (element.localName === "mark") {
      formats.marker = "yellow";
    }
    if (!isAsAround(style.backgroundColor) && style.backgroundColor !== "transparent") {
      formats.marker = readMarker(element);
    }
  }
  if (!isAsAround(style.textAlign)) {
    formats.align = readAlign(element);
  }
  // Otherwise its margin counts, as for every other block.
  if (isIndentation(element) && style.marginLeft === "") {
    formats.indent += 1;
  }
}

/** Formats that an element adds to those around it. */
function formatsIn(
  element: Element,
  tag: string,
  around: Formats,
  isOwn: boolean,
): Formats {
  const style = css(element);
  const formats = { ...around };
  if (tag === "b" || tag === "strong") {
    formats.bold = true;
  } else if (tag === "i" || tag === "em") {
    formats.italic = true;
  } else if (tag === "u" || tag === "ins") {
    formats.underline = true;
  } else if (tag === "s" || tag === "strike" || tag === "del") {
    formats.strike = true;
  } else if (tag === "code" || tag === "tt" || tag === "kbd" || tag === "samp") {
    formats.code = !around.isPre;
  } else if (tag === "pre") {
    formats.isPre = true;
  } else if (tag === "a") {
    formats.linkSource = element.getAttribute("href") ?? "";
    formats.link = safeLink(formats.linkSource);
  }
  const weight = style.fontWeight;
  if (/^(bold|bolder|[6-9]\d\d|1000)$/.test(weight)) {
    formats.bold = true;
  } else if (/^(normal|lighter|[1-5]\d\d)$/.test(weight)) {
    // Google Docs puts everything into a <b> with this.
    formats.bold = false;
  }
  if (/^(italic|oblique)/.test(style.fontStyle)) {
    formats.italic = true;
  } else if (style.fontStyle === "normal") {
    formats.italic = false;
  }
  const line = `${style.textDecoration} ${style.textDecorationLine}`;
  // Links are underlined anyway.
  if (/underline/.test(line) && formats.link === null && tag !== "a") {
    formats.underline = true;
  }
  if (/line-through/.test(line)) {
    formats.strike = true;
  }
  if (/^(pre|break-spaces)/.test(style.whiteSpace)) {
    formats.isPre = true;
  } else if (/^(normal|nowrap)/.test(style.whiteSpace) && tag !== "pre") {
    formats.isPre = around.isPre && element.closest("pre") !== null;
  }
  addLook(element, formats, isOwn);
  return formats;
}

/** Whether a table arranges a page rather than showing data. */
function isLayout(table: Element): boolean {
  if (table.getAttribute("role") === "presentation" || table.querySelector("table")) {
    return true;
  }
  const rows = [...table.querySelectorAll("tr")];
  return rows.every((row) => row.children.length < 2);
}

const WORD_LIST = /mso-list\s*:\s*(?!none|ignore)[^;]*?level(\d+)/i;
const ORDERED = /^[(（]?(\d+|[a-z]|[ivxlc]+|[一二三四五六七八九十]+)[.)、）．]/i;

/** Word writes lists as paragraphs that contain their own numbers or bullets. */
function buildWordLists(document: Document): void {
  const items = [...document.querySelectorAll("p, h1, h2, h3, h4, h5, h6")].filter((element) =>
    WORD_LIST.test(styleOf(element)),
  );
  /** The lists that are open, from the outside in. */
  let open: { list: Element; level: number }[] = [];
  let last: Element | null = null;
  for (const item of items) {
    const level = Number(WORD_LIST.exec(styleOf(item))?.[1]);
    const markers = [...item.querySelectorAll("*")].filter((element) =>
      /mso-list\s*:\s*ignore/i.test(styleOf(element)),
    );
    const marker = markers.map((element) => element.textContent).join("").trim();
    for (const element of markers) {
      element.remove();
    }
    const tag = ORDERED.test(marker) ? "ol" : "ul";
    // Something else between two items ends the list.
    if (last === null || last.nextElementSibling !== item) {
      open = [];
    }
    while (open.length > 0 && (open.at(-1)?.level ?? 0) > level) {
      open.pop();
    }
    let current = open.at(-1);
    if (current?.level === level && current.list.localName !== tag) {
      open.pop();
      current = undefined;
    }
    if (current?.level !== level) {
      const list = document.createElement(tag);
      const start = /^[(（]?(\d+)/.exec(marker)?.[1];
      if (tag === "ol" && start !== undefined && start !== "1") {
        list.setAttribute("start", start);
      }
      const parent = open.at(-1);
      if (parent) {
        (parent.list.lastElementChild ?? parent.list).append(list);
      } else {
        item.before(list);
      }
      current = { list, level };
      open.push(current);
    }
    const entry = document.createElement("li");
    current.list.append(entry);
    // The outermost list takes the place of the item, for the check above.
    last = (open[0] as { list: Element }).list;
    entry.append(item);
  }
}

const numberAttribute = (element: Element, name: string) => {
  const value = element.getAttribute(name) ?? "";
  return /^\d{1,4}$/.test(value) ? value : null;
};

/**
 * Returns what to put into the editor. `isKnownPicture` tells which IDs belong to the message;
 * other pictures would have to be loaded from somewhere and are left out.
 *
 * It keeps the look of the text as far as the editor has it: other colours become similar ones, and a
 * font has to be on this computer. Only a draft of the user (`isDraft`) and what comes from the editor
 * can name any font, because they may have been written elsewhere.
 */
export function cleanPastedHtml(
  html: string,
  isKnownPicture: (id: string) => boolean = () => false,
  isDraft = false,
): Cleaned {
  const source = new DOMParser().parseFromString(html, "text/html");
  const target = document.implementation.createHTMLDocument("");
  let droppedPictures = 0;
  let hasContent = false;
  // The editor describes what it copies in an attribute, which only fits if the structure stays.
  const isOwn = source.querySelector("[data-pm-slice]") !== null;
  const isOfUser = isOwn || isDraft;
  if (!isOwn) {
    buildWordLists(source);
  }

  const addText = (content: string, formats: Formats, into: Node) => {
    // The text of a link can be its address.
    const isAddress = formats.link !== null && content.trim() === formats.linkSource;
    const text = isAddress ? realText(content) : content;
    if (/[^\s\u00a0]/.test(text)) {
      hasContent = true;
    }
    let node: Node = target.createTextNode(text);
    const wrap = (tag: string) => {
      const element = target.createElement(tag);
      element.append(node);
      node = element;
      return element;
    };
    if (formats.code) {
      wrap("code");
    }
    const { font, size, ink, marker } = formats;
    if (font !== null || size !== null || ink !== null || marker !== null) {
      write(wrap("span"), { font: font?.family, kind: font?.kind, size, ink, marker });
    }
    if (formats.strike) {
      wrap("s");
    }
    if (formats.underline) {
      wrap("u");
    }
    if (formats.italic) {
      wrap("em");
    }
    if (formats.bold) {
      wrap("strong");
    }
    if (formats.link !== null) {
      wrap("a").setAttribute("href", formats.link);
    }
    into.appendChild(node);
  };

  const addPicture = (element: Element, formats: Formats, into: Node) => {
    const id = pictureId(element.getAttribute("src"));
    const alt = element.getAttribute("alt") ?? "";
    if (id !== null && isKnownPicture(id)) {
      const picture = target.createElement("img");
      picture.setAttribute("src", `cid:${id}`);
      for (const [name, value] of [
        ["alt", alt || null],
        ["width", numberAttribute(element, "width")],
      ] as const) {
        if (value !== null) {
          picture.setAttribute(name, value);
        }
      }
      into.appendChild(picture);
      hasContent = true;
    } else if (/^\p{Extended_Pictographic}[\p{Emoji}\u200d\ufe0f]*$/u.test(alt)) {
      // Many pages use pictures for emoji.
      addText(alt, formats, into);
    } else {
      const sizes = [
        element.getAttribute("width"),
        element.getAttribute("height"),
        css(element).width,
        css(element).height,
      ].filter((size): size is string => Boolean(size));
      // Tracking pixels are nothing to tell the user about.
      if (!sizes.some((size) => Number.parseFloat(size) <= 2)) {
        droppedPictures += 1;
      }
    }
  };

  const addChildren = (from: Node, formats: Formats, into: Node) => {
    for (const child of from.childNodes) {
      if (child.nodeType === Node.TEXT_NODE) {
        const text = child.nodeValue ?? "";
        addText(formats.isPre ? text : text.replace(BREAK_IN_CJK, ""), formats, into);
      } else if (child.nodeType === Node.ELEMENT_NODE) {
        addElement(child as Element, formats, into);
      }
    }
  };

  const addElement = (element: Element, around: Formats, into: Node) => {
    // `v:shape` and so on are the drawings of Office. `o:p` and the like contain text.
    const tag = element.tagName.toLowerCase();
    if (DROPPED.has(tag) || /^[vm]:/.test(tag) || isHidden(element)) {
      return;
    }
    if (tag === "img") {
      addPicture(element, around, into);
      return;
    }
    const formats = formatsIn(element, tag, around, isOfUser);
    let kept: string | null = KEPT.has(tag) ? tag : BLOCKS.has(tag) ? "div" : null;
    if (HEADINGS.test(tag)) {
      kept = "h3";
    } else if (isIndentation(element)) {
      kept = "div";
    }
    const table = /^(table|tbody|tr|td|th)$/.test(tag) ? element.closest("table") : null;
    if (table && !isOwn && isLayout(table)) {
      kept = tag === "td" || tag === "th" ? "div" : null;
    } else if (tag === "thead" || tag === "tfoot") {
      kept = null;
    }
    if (kept === null) {
      addChildren(element, formats, into);
      return;
    }
    if (tag === "caption" && into.nodeName === "TABLE") {
      // The editor's tables have none, so the text goes above.
      const above = target.createElement("p");
      (into as Element).before(above);
      addChildren(element, formats, above);
      return;
    }
    // Paragraphs in lists are where the list puts them.
    const isInList = into.nodeName === "LI" || WORD_LIST.test(styleOf(element));
    const own = isInList || !/^(p|div|h[1-3])$/.test(kept) ? 0 : readIndent(element);
    // It counts once for everything in it.
    formats.indent = isInList ? 0 : Math.min(MAX_INDENT, formats.indent + own);
    const isPlaced = formats.align !== null || formats.indent > 0;
    const isLine = !hasBlocks(element);
    if (kept === "div" && isLine && isPlaced) {
      // The editor only knows paragraphs. Gmail has none.
      kept = "p";
    }
    const copy = target.createElement(kept);
    const attributes =
      kept === "td" || kept === "th" ? ["colspan", "rowspan"] : kept === "ol" ? ["start"] : [];
    for (const name of attributes) {
      const value = numberAttribute(element, name);
      if (value !== null) {
        copy.setAttribute(name, value);
      }
    }
    let inside = copy;
    if (isPlaced && isLine && /^(td|th|li)$/.test(kept)) {
      inside = target.createElement("p");
      copy.append(inside);
    }
    if (isPlaced && /^(p|h[1-3])$/.test(inside.localName)) {
      write(inside, { align: formats.align, indent: formats.indent || null });
    }
    const slice = element.getAttribute("data-pm-slice");
    if (slice !== null) {
      copy.setAttribute("data-pm-slice", slice);
    }
    if (kept === "hr") {
      hasContent = true;
    }
    into.appendChild(copy);
    addChildren(element, formats, inside);
  };

  addChildren(source.body, PLAIN, target.body);
  // An inline element at the start can carry the description too.
  const slice = source.querySelector("[data-pm-slice]")?.getAttribute("data-pm-slice");
  if (slice && !target.body.querySelector("[data-pm-slice]")) {
    target.body.firstElementChild?.setAttribute("data-pm-slice", slice);
  }
  return { html: target.body.innerHTML, hasContent, droppedPictures };
}

/** The `data:` pictures in pasted HTML. They are the only ones that come with it. */
export function embeddedPictures(html: string): string[] {
  if (!/data:image\//i.test(html)) {
    return [];
  }
  const source = new DOMParser().parseFromString(html, "text/html");
  const addresses = [...source.querySelectorAll("img")]
    .filter((picture) => !isHidden(picture))
    .map((picture) => picture.getAttribute("src") ?? "")
    .filter((address) => /^data:image\//i.test(address));
  return [...new Set(addresses)];
}

/** Replaces `data:` pictures by those that Rust keeps now. */
export function replaceEmbedded(html: string, ids: ReadonlyMap<string, string>): string {
  const source = new DOMParser().parseFromString(html, "text/html");
  for (const picture of source.querySelectorAll("img")) {
    const id = ids.get(picture.getAttribute("src") ?? "");
    if (id !== undefined) {
      picture.setAttribute("src", `cid:${id}`);
    } else if (/^data:/i.test(picture.getAttribute("src") ?? "")) {
      // The user already knows why it was not taken.
      picture.remove();
    }
  }
  return source.documentElement.outerHTML;
}
