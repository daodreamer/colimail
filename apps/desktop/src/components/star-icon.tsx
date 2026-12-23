// The star of a message. It bounces when it changes, however that was done.
import { Star } from "lucide-react";
import { useLayoutEffect, useRef } from "react";

import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";

export function StarIcon({ flagged, className }: { flagged: boolean; className?: string }) {
  const moved = useRef<HTMLSpanElement>(null);
  const before = useRef(flagged);
  useLayoutEffect(() => {
    if (moved.current && before.current !== flagged) {
      before.current = flagged;
      motion.set(moved.current, { s: 0.6 });
      motion.to(moved.current, { s: 1 }, springs.pop);
    }
  }, [flagged]);
  return (
    <span ref={moved} className="inline-flex">
      <Star aria-hidden className={cn(className, flagged && "fill-star text-star")} />
    </span>
  );
}
