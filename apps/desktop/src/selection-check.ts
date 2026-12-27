// Messages that were chosen can be deleted or moved by another program. Then they must not stay chosen,
// or what is done next would be for something that nobody sees. The list only has the rows around those
// that are shown, so the local database is asked, which only names what is certainly gone.
import { useCallback, useEffect, useRef } from "react";

/** This many are asked about at once, so that neither the window nor the database is busy for long. */
export const CHECKED_AT_ONCE = 10_000;
/** After asking about more than that, there is a break of this many times as long as it took. */
const BREAK = 4;

/** Which of these rows are certainly not in the list any more, by their `rowKey`. */
export type FindMissing = (keys: number[]) => Promise<readonly number[]>;

/**
 * Asks whenever `version` or `ids` change, one question after the other, and calls `onGone` with what is
 * gone. If something else was chosen meanwhile, it asks again instead. Returns a function that asks
 * again, for when `isGoing` has changed.
 */
export function useSelectionCheck({
  ids,
  current,
  version,
  findMissing,
  isGoing,
  onGone,
}: {
  ids: ReadonlySet<number>;
  /** What is chosen now, whether it has been rendered or not. */
  current: () => ReadonlySet<number>;
  /** Changes when rows may have left the list. */
  version: number;
  findMissing: FindMissing;
  /** Whether a command removes this row. That decides itself what is chosen afterwards. */
  isGoing: (key: number) => boolean;
  onGone: (keys: ReadonlySet<number>) => void;
}): () => void {
  const latest = useRef({ current, findMissing, isGoing, onGone });
  latest.current = { current, findMissing, isGoing, onGone };
  const state = useRef({ isMounted: false, isBusy: false, isWanted: false });

  const check = useCallback(() => {
    const now = state.current;
    now.isWanted = true;
    if (now.isBusy) {
      return;
    }
    now.isBusy = true;
    void (async () => {
      while (now.isWanted && now.isMounted) {
        now.isWanted = false;
        const chosen = latest.current.current();
        const isSame = () => now.isMounted && latest.current.current() === chosen;
        const begun = performance.now();
        let missing: number[] = [];
        try {
          for (const keys of parts(chosen)) {
            missing = missing.concat(await latest.current.findMissing(keys));
            if (!isSame()) {
              break;
            }
          }
        } catch {
          // Then nothing is known. The next change asks again.
          missing = [];
        }
        if (isSame()) {
          const gone = new Set(missing.filter((key) => !latest.current.isGoing(key)));
          if (gone.size > 0) {
            latest.current.onGone(gone);
          }
        } else {
          now.isWanted = true;
        }
        if (chosen.size > CHECKED_AT_ONCE) {
          const pause = BREAK * (performance.now() - begun);
          await new Promise((resolve) => setTimeout(resolve, pause));
        }
      }
      now.isBusy = false;
    })();
  }, []);

  useEffect(() => {
    state.current.isMounted = true;
    return () => {
      state.current.isMounted = false;
    };
  }, []);
  useEffect(check, [check, version, ids]);
  return check;
}

function* parts(keys: ReadonlySet<number>): Generator<number[]> {
  let part: number[] = [];
  for (const key of keys) {
    part.push(key);
    if (part.length === CHECKED_AT_ONCE) {
      yield part;
      part = [];
    }
  }
  if (part.length > 0) {
    yield part;
  }
}
