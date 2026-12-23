// Two to four choices of which one applies, all in view. They are radio buttons, so the arrow keys
// move between them and Tab reaches them as one.
import { useId } from "react";

import { cn } from "@/lib/utils";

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
  className,
}: {
  /** The ID of the element that says what is chosen here. */
  labelledBy: string;
  value: T;
  segments: readonly Segment<T>[];
  onChange: (value: T) => void;
  className?: string;
}) {
  const name = useId();
  return (
    <fieldset
      role="radiogroup"
      aria-labelledby={labelledBy}
      className={cn("inline-flex min-w-0 shrink-0 rounded-full bg-accent p-0.5", className)}
    >
      {segments.map((segment) => (
        <label
          key={segment.value}
          lang={segment.lang}
          className={cn(
            "relative flex h-7.5 items-center rounded-full px-3 whitespace-nowrap",
            "has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-ring",
            segment.value === value ? "bg-primary text-primary-foreground" : "hover:bg-selected",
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
