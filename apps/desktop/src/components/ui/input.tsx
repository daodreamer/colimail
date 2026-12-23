// Fields for text, and lists to choose from. `Field` in `account-form.tsx` adds a label.
import { ChevronDown } from "lucide-react";
import type { ComponentProps } from "react";

import { cn } from "@/lib/utils";

const look =
  "w-full min-w-0 rounded-full border border-input bg-background text-foreground -outline-offset-1 disabled:opacity-50 aria-invalid:border-destructive";

export function TextInput({ className, ...props }: ComponentProps<"input">) {
  return (
    <input
      className={cn(look, "h-9.5 px-3.5 placeholder:text-muted-foreground", className)}
      {...props}
    />
  );
}

/** The list of the system, which also opens outside of the window. */
export function Select({
  className,
  size = "default",
  ...props
}: Omit<ComponentProps<"select">, "size"> & { size?: "default" | "sm" }) {
  return (
    <span className={cn("relative inline-flex min-w-0", className)}>
      <select
        className={cn(
          look,
          "appearance-none truncate pr-8",
          size === "sm" ? "h-7.5 pl-3 text-xs" : "h-9.5 pl-3.5",
        )}
        {...props}
      />
      <ChevronDown
        aria-hidden
        className="pointer-events-none absolute top-1/2 right-3 size-4 -translate-y-1/2 text-muted-foreground"
      />
    </span>
  );
}
