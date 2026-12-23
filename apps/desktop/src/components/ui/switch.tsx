// Turns something on or off that applies at once. A choice that is only confirmed is a checkbox.
import type { ComponentProps } from "react";

import { cn } from "@/lib/utils";

export function Switch({ className, ...props }: Omit<ComponentProps<"input">, "type" | "role">) {
  return (
    <input
      type="checkbox"
      role="switch"
      className={cn(
        "relative h-5 w-9 shrink-0 appearance-none rounded-full border border-input bg-background transition-colors",
        "after:absolute after:top-[3px] after:left-[3px] after:size-3 after:rounded-full after:bg-input after:content-['']",
        "checked:border-primary checked:bg-primary checked:after:left-[19px] checked:after:bg-primary-foreground",
        "disabled:opacity-50 motion-reduce:transition-none",
        className,
      )}
      {...props}
    />
  );
}
