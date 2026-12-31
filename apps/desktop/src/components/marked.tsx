// A text in which what the user searched for is marked.
import { Fragment, type ReactNode } from "react";

/** From and to, counted like in strings. Rust finds them. */
export type Span = readonly [from: number, to: number];

/** Where the same places are after `text` was trimmed. */
export function trimmedSpans(text: string, spans: readonly Span[]): Span[] {
  const start = text.length - text.trimStart().length;
  const { length } = text.trim();
  return spans
    .map(([from, to]): Span => [Math.max(0, from - start), Math.min(length, to - start)])
    .filter(([from, to]) => from < to);
}

/**
 * Only the colour is different. A `mark` would be announced by some screen readers, in the middle
 * of a word.
 */
export function Marked({ text, spans }: { text: string; spans: readonly Span[] }): ReactNode {
  return spans.map(([from, to], index) => (
    <Fragment key={from}>
      {text.slice(spans[index - 1]?.[1] ?? 0, from)}
      <span data-match="" className="search-match">
        {text.slice(from, to)}
      </span>
      {index === spans.length - 1 && text.slice(to)}
    </Fragment>
  ));
}
