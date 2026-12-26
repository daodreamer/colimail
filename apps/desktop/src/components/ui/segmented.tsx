// Two to four choices of which one applies, all in view. They are radio buttons, so the arrow keys
// move between them and Tab reaches them as one.
import { useCallback, useId, useLayoutEffect, useRef } from "react";

import { cn } from "@/lib/utils";
import { motion, springs } from "@/motion";

export type Segment<T extends string> = {
  value: T;
  label: string;
  /** The language of the label, if it is not that of the interface. */
  lang?: string;
};

export function Segmented<T extends string>({
  labelledBy,
  value,
  segments,
  onChange,
  disabled = false,
  className,
}: {
  /** The ID of the element that says what is chosen here. */
  labelledBy: string;
  /** Not known yet if undefined. */
  value: T | undefined;
  segments: readonly Segment<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
  className?: string;
}) {
  const name = useId();
  const group = useRef<HTMLFieldSetElement>(null);
  /** The middle of the pill, without a width, so that it can become wider while it moves. */
  const middle = useRef<HTMLDivElement>(null);
  const pill = useRef<HTMLDivElement>(null);
  const shown = useRef<{ value: T; x: number; width: number } | null>(null);
  const place = useCallback((current: T | undefined) => {
    const inputs = [...(group.current?.querySelectorAll("input") ?? [])];
    const chosen = inputs.find((input) => input.value === current)?.parentElement;
    if (current === undefined || !chosen || !middle.current || !pill.current) {
      return;
    }
    const width = chosen.offsetWidth;
    const x = chosen.offsetLeft + width / 2;
    const before = shown.current;
    if (before?.value === current && before.x === x && before.width === width) {
      return;
    }
    shown.current = { value: current, x, width };
    pill.current.style.width = `${width}px`;
    pill.current.style.marginLeft = `${-width / 2}px`;
    // It only slides because of a choice, not because the labels have changed or have just appeared.
    if (before && before.width > 0 && before.value !== current) {
      motion.to(middle.current, { x }, springs.slide);
    } else {
      motion.set(middle.current, { x });
    }
  }, []);
  useLayoutEffect(() => place(value));
  // In a dialog that is not open yet, nothing has a size.
  const latest = useRef(value);
  latest.current = value;
  useLayoutEffect(() => {
    if (!group.current || typeof ResizeObserver === "undefined") {
      return;
    }
    const observer = new ResizeObserver(() => place(latest.current));
    observer.observe(group.current);
    return () => observer.disconnect();
  }, [place]);
  return (
    <fieldset
      ref={group}
      role="radiogroup"
      aria-labelledby={labelledBy}
      disabled={disabled}
      aria-disabled={disabled || undefined}
      className={cn(
        "relative inline-flex min-w-0 shrink-0 rounded-full bg-accent p-0.5 disabled:opacity-50",
        className,
      )}
    >
      <div ref={middle} aria-hidden className="absolute top-0.5 left-0 h-7.5 w-0">
        <div ref={pill} className="h-full rounded-full bg-primary" />
      </div>
      {segments.map((segment) => (
        <label
          key={segment.value}
          lang={segment.lang}
          className={cn(
            "relative flex h-7.5 items-center rounded-full px-3 whitespace-nowrap",
            "has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-ring",
            segment.value === value ? "text-primary-foreground" : !disabled && "hover:bg-selected",
          )}
        >
          <input
            type="radio"
            name={name}
            className="sr-only"
            value={segment.value}
            checked={segment.value === value}
            onChange={() => onChange(segment.value)}
          />
          {segment.label}
        </label>
      ))}
    </fieldset>
  );
}
