// Reads the style attributes of documents that are not on the screen.

const understood = new WeakMap<Element, { text: string; style: CSSStyleDeclaration }>();

/** The sizes that `<font size="1">` to `<font size="7">` stand for, in pixels. */
const FONT_SIZES = [10, 13, 16, 18, 24, 32, 48];

/** What old elements say in attributes. Gmail still writes text like that. Styles are stronger. */
function addHints(element: Element, style: CSSStyleDeclaration): void {
  const align = element.localName === "center" ? "center" : element.getAttribute("align");
  if (align && style.textAlign === "") {
    style.textAlign = align;
  }
  if (element.localName !== "font") {
    return;
  }
  const [, sign, number] = /^([+-]?)(\d)$/.exec(element.getAttribute("size") ?? "") ?? [];
  if (number !== undefined && style.fontSize === "") {
    const size = sign === "" ? Number(number) : 3 + Number(`${sign}${number}`);
    style.fontSize = `${FONT_SIZES[Math.min(7, Math.max(1, size)) - 1]}px`;
  }
  if (style.fontFamily === "") {
    style.fontFamily = element.getAttribute("face") ?? "";
  }
  if (style.color === "") {
    style.color = element.getAttribute("color") ?? "";
  }
}

/**
 * The style attribute as the browser understands it, which leaves out what only Word knows.
 *
 * `element.style` cannot be used: the CSP of the application also applies to what a `DOMParser`
 * makes, so it is always empty there. The same text may be given to an element by a script, and
 * nothing is loaded for one that is in no page.
 */
export function css(element: Element): CSSStyleDeclaration {
  const text = element.getAttribute("style") ?? "";
  const known = understood.get(element);
  if (known?.text === text) {
    return known.style;
  }
  const { style } = document.implementation.createHTMLDocument("").createElement("span");
  style.cssText = text;
  addHints(element, style);
  understood.set(element, { text, style });
  return style;
}
