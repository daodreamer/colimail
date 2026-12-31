// Marks what was searched for in the open message. Nothing is added to the texts, so copying them
// gives the same as ever.
import { useEffect, type RefObject } from "react";

import { actionMarkMatches, queryTextMatches } from "./api";

/** The name in `styles.css`. */
const NAME = "search-match";

/** One after the other, or an old search could come last. */
let last: Promise<unknown> = Promise.resolve();

const mark = (messageId: number, query: string) => {
  // Without marks, the message can still be read.
  last = last.then(() => actionMarkMatches(messageId, query)).catch(() => {});
};

/** Marks what `query` searches for in the frame of a message, in which only Rust can do that. */
export function useFrameMatches(messageId: number, query: string): void {
  useEffect(() => {
    if (query === "") {
      return undefined;
    }
    mark(messageId, query);
    return () => mark(messageId, "");
  }, [messageId, query]);
}

/** Marks what `query` searches for in an element that has nothing but `text`. */
export function useTextMatches(
  element: RefObject<HTMLElement | null>,
  text: string,
  query: string,
): void {
  useEffect(() => {
    // Older browsers do not have them.
    const highlights = globalThis.CSS?.highlights;
    if (query === "" || text === "" || !highlights) {
      return undefined;
    }
    let isOver = false;
    const show = (places: [number, number][]) => {
      const node = element.current?.firstChild;
      if (isOver || !node || node.nodeValue !== text) {
        return;
      }
      const ranges = places.map(
        ([startOffset, endOffset]) =>
          new StaticRange({ startContainer: node, startOffset, endContainer: node, endOffset }),
      );
      highlights.set(NAME, new Highlight(...ranges));
    };
    queryTextMatches(text, query).then(show, () => {});
    return () => {
      isOver = true;
      highlights.delete(NAME);
    };
  }, [element, text, query]);
}
