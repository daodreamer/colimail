// How the button at the bottom of the folder pane grows into its card and back. It has the springs
// of a sheet, so that it feels like the settings. Everything starts from where it is seen, so a
// second click turns it around on its way.
import { motion, springs } from "@/motion";

/** Of the button, and of the card at least. As in the classes. */
const LINE = 40;
const CARD_WIDTH = 204;
/** How much lower each line starts than the one below it, so that they spread. */
const SPREAD = 9;
/** Each line follows the one below it after this many seconds. */
const AFTER = 0.016;
const ASIDE = 28;
/** Where the name goes to make room for the address. */
const NAME_Y = -7;

type Parts = {
  root: HTMLElement;
  card: HTMLElement;
  /** Whether it is next to the icons, where the card is wider than what is around it. */
  isIcon: boolean;
  /** Whether the button is only as wide as its picture. */
  isRound: boolean;
};

const pages = ({ card }: Parts) => [...card.querySelectorAll<HTMLElement>("[data-page]")];
const isOn = (page: HTMLElement) => !page.inert && !page.hasAttribute("inert");
/** From the bottom to the top. */
const rows = (page: HTMLElement) =>
  [...page.querySelectorAll<HTMLElement>("[data-row]")].reverse();
/** To the left of the first page there is nothing, and the second one is to its right. */
const aside = (page: HTMLElement) => (page.dataset.page === "main" ? -ASIDE : ASIDE);

const cardWidth = ({ root, isIcon }: Parts) =>
  isIcon ? CARD_WIDTH : Math.max(root.offsetWidth, CARD_WIDTH);

/** What is written in a round button is never wider than the card. */
function widen({ root, isRound }: Parts, move: (button: HTMLElement) => void): void {
  const button = isRound && root.querySelector<HTMLElement>("[data-main]");
  if (button) {
    move(button);
  }
}

/** As high as the page that is shown. */
function grow(parts: Parts): void {
  const page = pages(parts).find(isOn);
  widen(parts, (button) => motion.to(button, { w: cardWidth(parts) }, springs.sheet));
  if (page) {
    motion.to(
      parts.card,
      { h: page.offsetHeight + LINE, ...(parts.isRound && { w: cardWidth(parts) }) },
      springs.sheet,
    );
  }
}

/** The text of the button. The address is only there as long as the page does not say it. */
function speak({ root, card }: Parts, isOpen: boolean): void {
  const find = (name: string) => root.querySelector<HTMLElement>(`[data-${name}]`);
  const hasAddress = isOpen && !card.querySelector('[data-page="account"]:not([inert])');
  const [name, email] = [find("name"), find("email")];
  if (email) {
    motion.to(email, { o: hasAddress ? 1 : 0, y: hasAddress ? 0 : 5 }, springs.enter);
    if (name) {
      motion.to(name, { y: hasAddress ? NAME_Y : 0 }, springs.enter);
    }
  }
}

export function openCard(parts: Parts): void {
  const { root, card, isRound } = parts;
  // Otherwise it was on its way out.
  if (card.style.height === "") {
    motion.set(card, { h: LINE, o: 0, ...(isRound && { w: LINE }) });
    widen(parts, (button) => motion.set(button, { w: LINE }));
    for (const page of pages(parts)) {
      motion.set(page, isOn(page) ? { x: 0, o: 1 } : { x: aside(page), o: 0 });
      rows(page).forEach((row, index) => {
        if (isOn(page)) {
          motion.set(row, { y: (index + 1) * SPREAD, o: 0 });
        }
      });
    }
    for (const late of root.querySelectorAll<HTMLElement>("[data-email]")) {
      motion.set(late, { o: 0 });
    }
    if (isRound) {
      const words = root.querySelector<HTMLElement>("[data-words]");
      if (words) {
        motion.set(words, { o: 0 });
      }
    }
  }
  motion.to(card, { o: 1 }, springs.vanish);
  grow(parts);
  for (const page of pages(parts)) {
    motion.to(page, isOn(page) ? { x: 0, o: 1 } : { x: aside(page), o: 0 }, springs.enter);
    if (isOn(page)) {
      rows(page).forEach((row, index) => {
        const wait = index * AFTER;
        motion.to(row, { y: 0 }, { ...springs.sheet, wait });
        motion.to(row, { o: 1 }, { ...springs.enter, wait });
      });
    }
  }
  const words = isRound && root.querySelector<HTMLElement>("[data-words]");
  if (words) {
    motion.to(words, { o: 1 }, springs.enter);
  }
  speak(parts, true);
}

/** `onGone` is called when it is invisible. */
export function closeCard(parts: Parts, onGone: () => void): void {
  const { root, card, isRound } = parts;
  for (const page of pages(parts).filter(isOn)) {
    rows(page).forEach((row, index) => {
      motion.to(row, { y: (index + 1) * SPREAD }, springs.leave);
      motion.to(row, { o: 0 }, springs.dismiss);
    });
  }
  const words = isRound && root.querySelector<HTMLElement>("[data-words]");
  if (words) {
    motion.to(words, { o: 0 }, springs.dismiss);
  }
  speak(parts, false);
  motion.to(card, { h: LINE, ...(isRound && { w: LINE }) }, springs.leave);
  widen(parts, (button) => motion.to(button, { w: LINE }, springs.leave));
  const onRest = () => {
    // It belongs to the button again.
    widen(parts, (button) => {
      motion.set(button, { w: LINE });
      button.style.width = "";
    });
    onGone();
  };
  motion.to(card, { o: 0 }, { ...springs.vanish, wait: 0.1, onRest });
}

/** Whether the button is round changes if somebody is signed in or out while it is open. */
function adjust(parts: Parts): void {
  const { root, card, isRound } = parts;
  const w = cardWidth(parts);
  for (const element of [card, root.querySelector<HTMLElement>("[data-main]")]) {
    // Only a round button leaves the width to this.
    if (element && isRound === (element.style.width === "")) {
      motion.set(element, { w });
      if (!isRound) {
        element.style.width = "";
      }
    }
  }
}

/** One page goes to its side while the other one comes from there. */
export function turnCard(parts: Parts): void {
  adjust(parts);
  for (const page of pages(parts)) {
    if (isOn(page)) {
      for (const row of rows(page)) {
        motion.set(row, { y: 0, o: 1 });
      }
      motion.to(page, { x: 0 }, springs.enter);
      // What both have at the same place is not seen twice.
      motion.to(page, { o: 1 }, { ...springs.enter, wait: 0.05 });
    } else {
      motion.to(page, { x: aside(page) }, springs.enter);
      motion.to(page, { o: 0 }, springs.dismiss);
    }
  }
  grow(parts);
  speak(parts, true);
}

/** Its content has changed. */
export function moveCard(parts: Parts): void {
  adjust(parts);
  for (const page of pages(parts)) {
    // Signing in has added it.
    if (!isOn(page) && page.style.opacity === "") {
      motion.set(page, { x: aside(page), o: 0 });
    }
  }
  grow(parts);
  speak(parts, true);
}
