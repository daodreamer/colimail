// A shadcn/ui button, without Radix's Slot, which nothing needs yet.
import { cva, type VariantProps } from "class-variance-authority";
import type { ComponentProps } from "react";

import { cn } from "@/lib/utils";

const buttonVariants = cva(
  [
    "inline-flex shrink-0 items-center justify-center gap-1.5 rounded-full text-sm whitespace-nowrap",
    // It gives way at once and springs back. `scale` leaves `transform` alone (rule U-3).
    "[transition:background-color_150ms,scale_280ms_cubic-bezier(.2,.9,.3,1)] active:scale-95 active:[transition-duration:60ms]",
    "motion-reduce:transition-none motion-reduce:active:scale-100",
    "disabled:pointer-events-none disabled:opacity-50",
    "[&_svg]:pointer-events-none [&_svg]:size-4 [&_svg]:shrink-0",
  ],
  {
    variants: {
      variant: {
        default: "bg-primary font-semibold text-primary-foreground hover:bg-primary/90",
        /** The main button of the ground. Not for cards. */
        ground:
          "bg-ground-primary font-semibold text-ground-primary-foreground hover:bg-ground-primary/90",
        soft: "bg-selected font-semibold hover:bg-selected/80",
        outline: "border border-input hover:bg-accent",
        destructive:
          "border border-destructive font-semibold text-destructive hover:bg-accent",
        ghost: "hover:bg-accent hover:text-accent-foreground",
      },
      size: {
        default: "h-8.5 px-3.5",
        sm: "h-7.5 px-3 text-xs",
        icon: "size-8.5",
        "icon-sm": "size-7.5",
      },
    },
    compoundVariants: [
      {
        variant: ["outline", "ghost"],
        // Icons are not heavier than text, unless they have a colour of their own.
        class: "[&_svg:not([class*=text-])]:text-muted-foreground",
      },
    ],
    defaultVariants: { variant: "default", size: "default" },
  },
);

export function Button({
  className,
  variant,
  size,
  type = "button",
  ...props
}: ComponentProps<"button"> & VariantProps<typeof buttonVariants>) {
  return (
    <button type={type} className={cn(buttonVariants({ variant, size }), className)} {...props} />
  );
}
