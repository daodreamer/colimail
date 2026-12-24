// Reads the style attributes of documents that are not on the screen.

const understood = new WeakMap<Element, { text: string; style: CSSStyleDeclaration }>();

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
  understood.set(element, { text, style });
  return style;
}
