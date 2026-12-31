// A blank card flies from a moved message to its new folder. It is separate from the real card,
// which has the frame of the message and already shows the next one.
import { isStill, motion, springs } from "./motion";

/** How small the card is when it arrives. */
const SMALL = 0.05;
/** In seconds: when the card begins to fade, and when it is seen to arrive. */
const FADE_AFTER = 0.2;
const ARRIVE_AFTER = 0.42;
/** How much the target grows for a moment. */
const BUMP = 1.06;

/** Where messages go: to a folder, or to the one with a role. */
export type Destination = "promotions" | ({ accountId: number } & (
  | { folderId: number }
  | { role: "archive" | "all" | "junk" | "inbox" | "trash" }
));

export const centerOf = ({ left, top, width, height }: DOMRect) => ({
  x: left + width / 2,
  y: top + height / 2,
});

/** Whether the middle of something in the folder pane can be seen. */
function isInView(element: HTMLElement): boolean {
  if (element.closest("[inert]")) {
    return false;
  }
  const pane = element.closest("nav")?.getBoundingClientRect();
  const { y } = centerOf(element.getBoundingClientRect());
  return !pane || (y >= pane.top && y <= pane.bottom);
}

/**
 * The place of a folder in the folder pane: its button, or the heading of its account if the
 * button is not visible. Nothing if neither is.
 */
export function targetOf(destination: Destination): HTMLElement | null {
  if (destination === "promotions") {
    const element = document.querySelector<HTMLElement>("[data-folder-pane] [data-promotions]");
    return element && isInView(element) ? element : null;
  }
  const folder =
    "folderId" in destination
      ? `[data-folder-id="${destination.folderId}"]`
      : `[data-folder-role="${destination.role}"]`;
  const account = `[data-folder-pane] [data-account-id="${destination.accountId}"]`;
  for (const selector of [account + folder, `${account}:not([data-folder-id])`]) {
    const element = document.querySelector<HTMLElement>(selector);
    if (element && isInView(element)) {
      return element;
    }
  }
  return null;
}

/** Lets a blank card with these lines fly to `target`, or only fade if there is none. */
export function flyAway(
  from: DOMRect,
  { sender, subject }: { sender: string; subject: string },
  target: HTMLElement | null,
): void {
  if (isStill()) {
    return;
  }
  const card = document.createElement("div");
  card.setAttribute("aria-hidden", "true");
  card.dataset.flying = "";
  card.className =
    "on-card pointer-events-none fixed z-40 overflow-hidden rounded-card bg-background px-5 shadow-lift dark:border";
  // Through the DOM, which the style-src of the CSP allows.
  for (const side of ["left", "top", "width", "height"] as const) {
    card.style[side] = `${from[side]}px`;
  }
  const lines = [
    [sender, "truncate leading-[54px] font-semibold"],
    [subject, "truncate text-muted-foreground"],
  ] as const;
  for (const [text, className] of lines) {
    const line = document.createElement("p");
    line.className = className;
    line.textContent = text;
    card.append(line);
  }
  document.body.append(card);
  const onRest = () => card.remove();
  if (!target) {
    motion.to(card, { o: 0 }, { ...springs.vanish, onRest });
    return;
  }
  const start = centerOf(from);
  const end = centerOf(target.getBoundingClientRect());
  motion.to(card, { o: 0 }, { ...springs.vanish, wait: FADE_AFTER });
  motion.to(card, { x: end.x - start.x, y: end.y - start.y, s: SMALL }, { ...springs.fly, onRest });
  bump(target, ARRIVE_AFTER);
}

/** A folder feels what arrives in it after `wait` seconds. */
export function bump(target: HTMLElement, wait: number): void {
  // Of several cards that follow each other closely, only the last one is felt.
  const settle = () => motion.to(target, { s: 1 }, springs.pop);
  motion.to(target, { s: BUMP }, { ...springs.pop, wait, onRest: settle });
}
