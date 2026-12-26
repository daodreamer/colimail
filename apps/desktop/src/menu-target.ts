// Where the other mouse button opens a menu for texts (DESIGN.md section 7). Everywhere else nothing
// opens, because the menu of the browser is about pages: it can load the window again.

export type MenuTarget = {
  /** A field to write in, a text that can be selected as a whole (`data-whole-text`), or only what is selected. */
  kind: "field" | "text" | "selection";
  element: HTMLElement;
};

/** Next to the edge of what is selected still counts, which is where keys open a menu. */
const NEAR = 2;

const FIELDS = ["text", "search", "email", "password", "url", "tel", "number"]
  .map((type) => `input[type=${type}]`)
  .concat("input:not([type])", "textarea", "[contenteditable=true]")
  .join();

function isSelected(x: number, y: number): boolean {
  const selection = getSelection();
  if (!selection || selection.isCollapsed || selection.rangeCount === 0) {
    return false;
  }
  return [...selection.getRangeAt(0).getClientRects()].some(
    ({ left, right, top, bottom }) =>
      x >= left - NEAR && x <= right + NEAR && y >= top - NEAR && y <= bottom + NEAR,
  );
}

/** What a click with the other mouse button, or the key for it, is about. */
export function menuTarget({ target, clientX, clientY }: MouseEvent): MenuTarget | null {
  if (!(target instanceof HTMLElement)) {
    return null;
  }
  const field = target.closest<HTMLElement>(FIELDS);
  if (field) {
    return field.matches(":disabled") ? null : { kind: "field", element: field };
  }
  const text = target.closest<HTMLElement>("[data-whole-text]");
  if (text) {
    return { kind: "text", element: text };
  }
  return isSelected(clientX, clientY) ? { kind: "selection", element: target } : null;
}

/** Keeps all menus away, for a window that is broken. */
export function refuseMenus(): () => void {
  const refuse = (event: Event) => event.preventDefault();
  window.addEventListener("contextmenu", refuse, true);
  return () => window.removeEventListener("contextmenu", refuse, true);
}
