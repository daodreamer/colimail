// What a list shows in its middle when it has no rows.
import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

export function Empty({ icon: Icon, children }: { icon: LucideIcon; children: ReactNode }) {
  return (
    <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 overflow-y-auto px-6 pb-10 text-center text-muted-foreground">
      <Icon aria-hidden className="size-8 shrink-0" />
      {children}
    </div>
  );
}
