// Messages that wait for the time that the user has chosen, or have missed it.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";

import { queryOutbox } from "./api";
import type { OutboxEntry } from "./bindings/OutboxEntry";
import { keys } from "./queries";

export const useOutbox = (): readonly OutboxEntry[] =>
  useQuery({ queryKey: keys.outbox, queryFn: queryOutbox }).data ?? [];

export type Scheduled = OutboxEntry & { sendAt: number };

/** Not sent, because nothing could send it for too long. */
export const isMissed = (entry: OutboxEntry): entry is Scheduled =>
  entry.state === "failed" &&
  entry.code === "overdue" &&
  entry.sendAt !== null &&
  // Then the user has to be warned first.
  !entry.mayHaveArrived;

const isScheduled = (entry: OutboxEntry): entry is Scheduled =>
  entry.state === "scheduled" && entry.sendAt !== null;

/** Those that were missed come first, and then the next ones. */
export function scheduledOf(outbox: readonly OutboxEntry[]): Scheduled[] {
  const byTime = (a: Scheduled, b: Scheduled) => a.sendAt - b.sendAt || a.id - b.id;
  return [...outbox.filter(isMissed).sort(byTime), ...outbox.filter(isScheduled).sort(byTime)];
}

/** Timers can stand still while the computer sleeps, so the clock is looked at this often. */
const LOOK_MS = 30_000;
/** While the answer does not change. */
const AGAIN_MS = 1000;

/** Reads the outbox again when a message is due, because nothing else tells the page. */
export function useDueMessages(): void {
  const client = useQueryClient();
  const next = scheduledOf(useOutbox()).find(({ state }) => state === "scheduled")?.sendAt;
  useEffect(() => {
    if (next === undefined) {
      return;
    }
    let timer: ReturnType<typeof setTimeout>;
    const look = () => {
      clearTimeout(timer);
      const left = next * 1000 - Date.now();
      if (left <= 0) {
        void client.invalidateQueries({ queryKey: keys.outbox });
      }
      timer = setTimeout(look, left <= 0 ? AGAIN_MS : Math.min(left, LOOK_MS));
    };
    look();
    window.addEventListener("focus", look);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("focus", look);
    };
  }, [client, next]);
}
