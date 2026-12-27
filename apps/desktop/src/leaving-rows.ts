// Rows that a command has removed from a list, and that are still shown because the list was not read since
// then. Nothing may be done with them, however long that takes. Time says nothing about it: a busy computer
// can need seconds for what usually takes a tenth of one.
import type { ListRows } from "./message-rows";

let reads = 0;
/** Call it when rows begin to be read. The number tells which reading has begun later. */
export const beginRead = (): number => ++reads;

export class LeavingRows {
  /** By `rowKey`: the last reading that had begun when the command was done. */
  private readonly since = new Map<number, number>();

  add(keys: Iterable<number>): void {
    for (const key of keys) {
      this.since.set(key, reads);
    }
  }

  /** Somebody has brought it back. */
  delete(key: number): void {
    this.since.delete(key);
  }

  /** Whether the row was removed, unless a later reading has found it all the same. */
  has(key: number, { readOf }: ListRows): boolean {
    const since = this.since.get(key);
    const read = since === undefined ? undefined : readOf(key);
    return since !== undefined && (read === undefined || read <= since);
  }

  /** Forgets those that the list has after all. Returns whether it still has others. */
  settle(rows: ListRows): boolean {
    let isWaiting = false;
    for (const key of this.since.keys()) {
      if (!this.has(key, rows)) {
        this.since.delete(key);
      } else if (rows.indexOf(key) !== undefined) {
        isWaiting = true;
      }
    }
    return isWaiting;
  }
}
