// The other messages of a conversation, as cards behind the one that is read. Spread out, each shows a
// strip of itself to choose it by. Only the one in front has its text, because it needs a frame for that
// (decision D-95). Where they are is up to `deck-motion.ts`.
import { memo, useState, type CSSProperties, type RefObject, type UIEvent } from "react";

import type { MessageRow } from "@/bindings/MessageRow";
import { DraftMark } from "@/components/draft-mark";
import { personName, shortDate } from "@/format";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

import { DEEPEST, STRIP, STRIP_HEIGHT, TUCK } from "./deck";

/** The size of a strip, and what it is seen by: the shadow of its card, which can fade by itself. */
const STRIP_CLASS = [
  "on-card absolute inset-x-0 top-0 isolate block origin-top rounded-card text-left",
  "before:absolute before:inset-0 before:-z-1 before:rounded-card before:shadow-lift",
  "before:transition-opacity before:duration-150 motion-reduce:before:transition-none",
  // Many shadows on top of each other would be black, so they go before the strips are in a pile, and
  // come back when most have left it.
  "before:delay-100 data-flat:before:opacity-0 data-flat:before:delay-0",
];

/** This many strips are there before they can be seen. */
const AHEAD = 8;
type Range = { first: number; last: number };

/**
 * Which strips are in the page. With 500 of them, spreading out would be slow. Those at the end always
 * are, because that is where it begins, and so is the one with the focus.
 */
function rendered(total: number, view: Range | null, focused: number): number[] {
  const atEnd = total - Math.ceil(window.innerHeight / STRIP) - AHEAD;
  const places: number[] = [];
  for (let place = 0; place < total; place++) {
    const isInView = view !== null && place >= view.first && place < view.last;
    const isFocused = focused !== -1 && Math.abs(place - focused) <= 1;
    if (place >= atEnd || isInView || isFocused) {
      places.push(place);
    }
  }
  return places;
}

export function ConversationDeck({
  id,
  list,
  messages,
  count,
  isOpen,
  onChoose,
}: {
  id: string;
  list: RefObject<HTMLOListElement | null>;
  /** All but the one in front, the newest one first, or nothing if they have not been read. */
  messages: readonly MessageRow[] | null;
  /** How many there are, with the one in front. */
  count: number;
  isOpen: boolean;
  /** Must stay the same function. */
  onChoose: (messageId: number) => void;
}) {
  const { t } = useI18n();
  // Where it was scrolled to, and which strip had the focus then. It begins at the end.
  const [scrolled, setScrolled] = useState<{ view: Range; focused: number } | null>(null);
  const [wasOpen, setWasOpen] = useState(isOpen);
  if (wasOpen !== isOpen) {
    setWasOpen(isOpen);
    if (isOpen) {
      setScrolled(null);
    }
  }
  const onScroll = ({ currentTarget: { scrollTop, clientHeight } }: UIEvent) => {
    // While it folds up, the strips that were seen are still on their way.
    if (!isOpen) {
      return;
    }
    // In steps, so that not every frame renders.
    const first = Math.floor(scrollTop / STRIP / AHEAD) * AHEAD - AHEAD;
    const last = first + Math.ceil(clientHeight / STRIP) + 3 * AHEAD;
    const strip = document.activeElement?.closest<HTMLElement>("[data-place]");
    const focused = strip && list.current?.contains(strip) ? Number(strip.dataset.place) : -1;
    if (scrolled?.view.first !== first || scrolled.view.last !== last || scrolled.focused !== focused) {
      setScrolled({ view: { first, last }, focused });
    }
  };
  const total = messages ? messages.length : Math.min(count - 1, DEEPEST);
  const size: CSSProperties & { "--strips": string } = {
    "--strips": `${total * STRIP}px`,
    paddingBottom: TUCK,
    scrollPaddingBottom: TUCK,
  };
  return (
    <ol
      ref={list}
      id={id}
      data-reader=""
      aria-label={t("reader.conversation")}
      inert={!isOpen}
      // It is wider than the cards, so that its scroll bar is next to them. The browser must not scroll
      // when messages come and go: `deck-motion.ts` does that together with the strips.
      className="absolute inset-x-0 top-0 isolate -mr-2.5 [overflow-anchor:none] before:block before:h-(--strips)"
      style={size}
      onScroll={onScroll}
    >
      {rendered(total, scrolled?.view ?? null, scrolled?.focused ?? -1).map((place) => {
        const message = messages?.[place];
        return message ? (
          <Item key={message.id} {...{ message, place, total, onChoose }} />
        ) : (
          <li key={`blank-${place}`} {...itemProps(place, total)}>
            <div className={cn(STRIP_CLASS, "bg-background")} style={{ height: STRIP_HEIGHT }} />
          </li>
        );
      })}
    </ol>
  );
}

/** Where the page has a strip: as if they were spread out. `motion` moves what is inside. */
const itemProps = (place: number, total: number) => ({
  "data-place": place,
  "aria-posinset": place + 1,
  "aria-setsize": total,
  // As wide as the cards, whether there is a scroll bar or not.
  className: "absolute left-0 w-[100cqw]",
  style: { top: place * STRIP, height: STRIP, zIndex: place + 1 },
});

/** Spreading them out changes nothing in here. */
const Item = memo(function Item({
  message,
  place,
  total,
  onChoose,
}: {
  message: MessageRow;
  place: number;
  total: number;
  onChoose: (messageId: number) => void;
}) {
  const { t, locale } = useI18n();
  return (
    <li {...itemProps(place, total)}>
      <button
        type="button"
        data-strip={message.id}
        className={cn(
          STRIP_CLASS,
          "bg-background outline-transparent hover:bg-accent",
          // The next card covers the lower edge, so the ring is only around what can be seen.
          "after:pointer-events-none after:absolute after:inset-x-1 after:top-1 after:h-[46px] after:rounded-notice",
          "focus-visible:after:outline-2 focus-visible:after:outline-ring",
        )}
        style={{ height: STRIP_HEIGHT }}
        onClick={() => onChoose(message.id)}
      >
        <span
          className={cn(
            "absolute inset-x-0 top-0 flex items-center gap-2 pr-5 pl-3",
            !message.seen && "font-semibold",
          )}
          style={{ height: STRIP }}
        >
          <span
            aria-hidden
            className={cn(
              "size-2 shrink-0 rounded-full",
              !message.seen && "bg-linear-to-b from-unread-from to-unread-to",
            )}
          />
          {!message.seen && <span className="sr-only">{t("list.unread")}</span>}
          <span className="w-40 shrink-0 truncate @max-[500px]/reader:w-24">
            {message.draft && <DraftMark />}
            {message.from[0] ? personName(message.from[0]) : t("list.unknownSender")}
          </span>
          <span className="min-w-0 flex-1 truncate text-xs font-normal text-muted-foreground">
            {message.preview ?? message.subject}
          </span>
          <time
            dateTime={new Date(message.receivedAt * 1000).toISOString()}
            className="shrink-0 text-xs font-normal text-muted-foreground tabular-nums"
          >
            {shortDate(message.receivedAt, locale)}
          </time>
        </span>
      </button>
    </li>
  );
});
