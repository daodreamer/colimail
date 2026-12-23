// The gap between two panes, which changes the width of the one before it.
import { useRef, type KeyboardEvent, type PointerEvent } from "react";

import { cn } from "@/lib/utils";

const KEY_STEP = 16;

export function clampWidth(width: number, min: number, max: number): number {
  return Math.round(Math.min(Math.max(width, min), Math.max(min, max)));
}

export function Splitter({
  label,
  width,
  min,
  max,
  onChange,
}: {
  label: string;
  width: number;
  min: number;
  max: number;
  onChange: (width: number) => void;
}) {
  const drag = useRef<{ x: number; width: number } | null>(null);

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if (event.button !== 0) {
      return;
    }
    event.currentTarget.setPointerCapture(event.pointerId);
    drag.current = { x: event.clientX, width };
    event.preventDefault();
  };
  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (drag.current) {
      onChange(clampWidth(drag.current.width + event.clientX - drag.current.x, min, max));
    }
  };
  const onPointerUp = () => {
    drag.current = null;
  };
  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const change: Record<string, number> = {
      ArrowLeft: width - KEY_STEP,
      ArrowRight: width + KEY_STEP,
      Home: min,
      End: max,
    };
    const next = change[event.key];
    if (next !== undefined) {
      event.preventDefault();
      onChange(clampWidth(next, min, max));
    }
  };

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={width}
      aria-valuemin={min}
      aria-valuemax={max}
      tabIndex={0}
      className={cn(
        // The focus is around what can be seen of it, not around the whole gap.
        "relative w-2.5 shrink-0 cursor-col-resize touch-none outline-transparent",
        // Only what is needed to find it, in the middle of the gap.
        "after:absolute after:top-1/2 after:left-1/2 after:h-10 after:w-0.75 after:-translate-1/2",
        "after:rounded-full after:bg-ground-muted after:opacity-0 after:content-['']",
        "hover:after:opacity-100 focus-visible:after:opacity-100 active:after:opacity-100",
        "focus-visible:after:outline-2 focus-visible:after:outline-offset-1 focus-visible:after:outline-ring",
      )}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onKeyDown={onKeyDown}
    />
  );
}
