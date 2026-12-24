// The sheet that is written on, and the card with the original that lies on its lower edge
// (DESIGN.md section 15.15). This is the only owner of where both are (rule U-3).
//
// The height of the sheet changes once, not in every frame, because the text is laid out again each
// time: when the card has arrived at the top, or before it leaves for the bottom.
import { useLayoutEffect, useRef, useState, type RefObject } from "react";

import { motion, springs } from "@/motion";

/** How much of the card looks out while it is folded, which is its head. */
const HEAD = 48;
/** The part of the window below the bar that the card takes when it is open. */
const SHARE = 0.46;
/** Its size while it is folded. */
const FOLDED = 0.965;
/** Between the sheet and the card. */
const GAP = 8;
/** What says that the original was left out. */
const BAR = 44;
/** Below the sheet if nothing else is there. */
const EDGE = 10;
/** With less room, a forwarded message starts folded as well. */
const ROOMY = 560;
/** With less room for the text, everything on the sheet scrolls together. */
const LEAST_TEXT = 120;
/** Between the caret and the edge, when it has to be brought back into view. */
const MARGIN = 6;

/** What is below the sheet: the original, the line that says that it was left out, or nothing. */
export type Below = "quote" | "bar" | "nothing";
type Caret = { top: number; bottom: number };

export type Pile = {
  /** The room for all of it. */
  pile: RefObject<HTMLDivElement | null>;
  sheet: RefObject<HTMLDivElement | null>;
  /** Everything on the sheet that is above the lines for the addresses. */
  hints: RefObject<HTMLDivElement | null>;
  fields: RefObject<HTMLElement | null>;
  /** The room for the text, and what scrolls in it. */
  area: RefObject<HTMLDivElement | null>;
  text: RefObject<HTMLDivElement | null>;
  /** The original. */
  card: RefObject<HTMLElement | null>;
  isOpen: boolean;
  toggle: () => void;
};

export function usePile(
  below: Below,
  /** Whether the original starts open if there is enough room. */
  prefersOpen: boolean,
  /** Where the caret is in the window, if the text has the focus. */
  caret: () => Caret | null,
): Pile {
  const pile = useRef<HTMLDivElement>(null);
  const sheet = useRef<HTMLDivElement>(null);
  const hints = useRef<HTMLDivElement>(null);
  const fields = useRef<HTMLElement>(null);
  const area = useRef<HTMLDivElement>(null);
  const text = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLElement>(null);
  const [view, setView] = useState({ isOpen: false, moves: false });

  /** Decides what scrolls: the text, or the whole sheet if there is not enough room for the text. */
  const fit = () => {
    if (!sheet.current || !area.current || !text.current) {
      return;
    }
    const { dataset, clientHeight, scrollTop } = sheet.current;
    const above =
      area.current.getBoundingClientRect().top -
      sheet.current.getBoundingClientRect().top +
      scrollTop;
    const isTogether = clientHeight - above < LEAST_TEXT;
    if (isTogether === (dataset.together !== undefined)) {
      return;
    }
    // The text stays where it is.
    if (isTogether) {
      const before = text.current.scrollTop;
      dataset.together = "";
      sheet.current.scrollTop = before;
    } else {
      delete dataset.together;
      sheet.current.scrollTop = 0;
      text.current.scrollTop = scrollTop;
    }
  };
  const resize = (height: number) => {
    if (!sheet.current || !text.current) {
      return;
    }
    const scroller = () =>
      (sheet.current?.dataset.together === undefined ? text.current : sheet.current) as HTMLElement;
    const isSeen = (at: Caret | null): at is Caret => {
      const { top, bottom } = scroller().getBoundingClientRect();
      return at !== null && at.bottom > top && at.top < bottom;
    };
    const wasSeen = isSeen(caret());
    sheet.current.style.height = `${Math.max(0, height)}px`;
    fit();
    const at = wasSeen ? caret() : null;
    if (at) {
      const { top, bottom } = scroller().getBoundingClientRect();
      if (at.bottom > bottom - MARGIN) {
        scroller().scrollTop += at.bottom - bottom + MARGIN;
      } else if (at.top < top + MARGIN) {
        scroller().scrollTop -= top + MARGIN - at.top;
      }
    }
  };
  const lay = (moves: boolean) => {
    if (!pile.current) {
      return;
    }
    const room = pile.current.clientHeight;
    if (!card.current) {
      resize(room - (below === "bar" ? BAR : EDGE));
      return;
    }
    const height = Math.round(room * SHARE);
    const target = view.isOpen ? { y: 0, s: 1 } : { y: height - HEAD, s: FOLDED };
    const settle = () => resize(room - (view.isOpen ? height : HEAD) - GAP);
    card.current.style.height = `${height}px`;
    if (!moves) {
      motion.set(card.current, target);
      settle();
    } else if (view.isOpen) {
      motion.to(card.current, target, { ...springs.sheet, onRest: settle });
    } else {
      settle();
      motion.to(card.current, target, springs.sheet);
    }
  };

  const laid = useRef<Below | null>(null);
  useLayoutEffect(() => {
    if (laid.current === null && prefersOpen && (pile.current?.clientHeight ?? 0) >= ROOMY) {
      laid.current = below;
      setView({ isOpen: true, moves: false });
      return;
    }
    // One that was put back is just there.
    lay(view.moves && laid.current === below);
    laid.current = below;
  }, [below, view]);

  const latest = useRef({ lay, fit });
  latest.current = { lay, fit };
  useLayoutEffect(() => {
    let room = pile.current?.clientHeight;
    const observer = new ResizeObserver(() => {
      if (pile.current && pile.current.clientHeight !== room) {
        room = pile.current.clientHeight;
        latest.current.lay(false);
      }
      latest.current.fit();
    });
    for (const { current } of [pile, sheet, hints, fields]) {
      if (current) {
        observer.observe(current);
      }
    }
    return () => observer.disconnect();
  }, []);

  return {
    pile,
    sheet,
    hints,
    fields,
    area,
    text,
    card,
    isOpen: view.isOpen,
    toggle: () => setView(({ isOpen }) => ({ isOpen: !isOpen, moves: true })),
  };
}
