// Turns something on or off at once. A choice that has to be confirmed is a checkbox.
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
