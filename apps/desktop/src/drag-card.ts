// The card that goes along with the pointer while something is dragged. It belongs to the page and not
// to React, because it can still be on its way when the drag is over.
import { bump, centerOf } from "./fly";
import { motion, springs } from "./motion";

/** What is on it: a sender and a subject, how many there are, or a folder and where it would go. */
export type CardText = { title: string; detail: string };

type Point = { x: number; y: number };

/** From the pointer, so that what is under it can be seen. */
const OFFSET = { x: 14, y: 12 };
/** How small it is at first, and when it is in a folder. */
const FIRST = 0.9;
const LAST = 0.1;

const beside = ({ x, y }: Point): Point => ({ x: x + OFFSET.x, y: y + OFFSET.y });

export class DragCard {
  private readonly card = document.createElement("div");
  private readonly title = document.createElement("p");
  private readonly detail = document.createElement("p");
  private readonly start: Point;

  constructor(start: Point, text: CardText) {
    this.start = beside(start);
    this.card.setAttribute("aria-hidden", "true");
    this.card.dataset.dragCard = "";
    this.card.className =
      "on-card pointer-events-none fixed top-0 left-0 z-50 max-w-80 origin-top-left rounded-notice bg-background px-4 py-2 text-sm shadow-float dark:border";
    this.title.className = "truncate font-semibold";
    this.detail.className = "truncate text-xs text-muted-foreground";
    this.write(text);
    this.card.append(this.title, this.detail);
    document.body.append(this.card);
    motion.set(this.card, { ...this.start, s: FIRST, o: 0 });
    motion.to(this.card, { s: 1, o: 1 }, springs.pop);
  }

  write({ title, detail }: CardText): void {
    this.title.textContent = title;
    this.detail.textContent = detail;
    this.detail.hidden = detail === "";
  }

  follow(point: Point): void {
    motion.set(this.card, beside(point));
  }

  /** Nothing has happened, so it returns to where it was taken. */
  goBack(): void {
    this.leave(this.start, 1);
  }

  /** `place` is an element with `data-drop`. `Fold` moves it, but not the button in it. */
  goInto(place: HTMLElement): void {
    this.leave(centerOf(place.getBoundingClientRect()), LAST);
    bump(place.querySelector("button") ?? place, springs.vanish.r);
  }

  private leave(to: Point, s: number): void {
    const { card } = this;
    motion.to(card, { ...to, s }, springs.settle);
    // The last one, because it can be over at once.
    motion.to(card, { o: 0 }, { ...springs.vanish, onRest: () => card.remove() });
  }
}
