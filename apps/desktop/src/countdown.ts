import { useEffect, useState } from "react";

/** How many seconds are left until `end`, in milliseconds as from `Date.now`. At most `longest`. */
export function useSecondsUntil(end: number, longest: number): number {
  const [now, setNow] = useState(() => Date.now());
  const isWaiting = end > now;
  useEffect(() => {
    if (end <= Date.now()) {
      return;
    }
    const timer = setInterval(() => setNow(Date.now()), 500);
    return () => clearInterval(timer);
  }, [end, isWaiting]);
  // Until the next tick, `now` can be older than `end`.
  return Math.min(Math.max(0, Math.ceil((end - now) / 1000)), longest);
}
