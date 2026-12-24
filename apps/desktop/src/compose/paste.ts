// Cleans HTML from the clipboard: from Word, web pages, other mail programs and the editor itself.
//
// Nothing is removed from the pasted document. Instead, a new one is built from what is known to be
// useful, so anything unexpected is left out. The pasted document belongs to a `DOMParser`, which
// neither runs scripts nor loads anything.
import { css } from "./css";
import {
  alignStyle,
  fontStyle,
  indentStyle,
  readAlign,
  readFont,
  readIndent,
  readInk,
  readMarker,
  readSize,
  type Font,
} from "./formats";
import { safeLink } from "./links";
import { pictureId } from "./images";
import { INKS, MARKERS, type Ink, type Marker } from "./palette";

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
  /** These only stay in what the user has written, see `cleanPastedHtml`. */
  font: Font | null;
  size: number | null;
  ink: Ink | null;
  marker: Marker | null;
};

const PLAIN: Formats = {
  bold: false,
  italic: false,
  underline: false,
  strike: false,
  code: false,
  isPre: false,
  link: null,
  font: null,
  size: null,
  ink: null,
  marker: null,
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

/** Formats that an element adds to those around it. */
function formatsIn(
  element: Element,
  tag: string,
  around: Formats,
  keepsLook: boolean,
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
    formats.link = safeLink(element.getAttribute("href") ?? "");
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
  if (keepsLook) {
    formats.font = readFont(element) ?? around.font;
    formats.size = readSize(element) ?? around.size;
    formats.ink = readInk(element) ?? around.ink;
    formats.marker = readMarker(element) ?? around.marker;
  }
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
 * Fonts, sizes, colours and the alignment only stay in what comes from the editor, and in a draft of
 * the user (`isDraft`). Those of a web page would not fit to the rest of the message.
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
  const keepsLook = isOwn || isDraft;
  if (!isOwn) {
    buildWordLists(source);
  }

  const addText = (text: string, formats: Formats, into: Node) => {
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
    const styles = [
      formats.font && fontStyle(formats.font),
      formats.size && `font-size: ${formats.size}px`,
      formats.ink && `color: ${INKS[formats.ink]}`,
      formats.marker && `background-color: ${MARKERS[formats.marker]}`,
    ].filter(Boolean);
    if (styles.length > 0) {
      wrap("span").setAttribute("style", styles.join("; "));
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
    const formats = formatsIn(element, tag, around, keepsLook);
    let kept: string | null = KEPT.has(tag) ? tag : BLOCKS.has(tag) ? "div" : null;
    if (HEADINGS.test(tag)) {
      kept = "h3";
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
    const copy = target.createElement(kept);
    const attributes =
      kept === "td" || kept === "th" ? ["colspan", "rowspan"] : kept === "ol" ? ["start"] : [];
    for (const name of attributes) {
      const value = numberAttribute(element, name);
      if (value !== null) {
        copy.setAttribute(name, value);
      }
    }
    if (keepsLook && /^(p|div|h[1-3])$/.test(kept)) {
      const [align, level] = [readAlign(element), readIndent(element)];
      const styles = [align && alignStyle(align), level > 0 && indentStyle(level)].filter(Boolean);
      if (styles.length > 0) {
        copy.setAttribute("style", styles.join("; "));
      }
    }
    const slice = element.getAttribute("data-pm-slice");
    if (slice !== null) {
      copy.setAttribute("data-pm-slice", slice);
    }
    if (kept === "hr") {
      hasContent = true;
    }
    into.appendChild(copy);
    addChildren(element, formats, copy);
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
