// How settings look: groups with a heading, and in each of them rows with a line in between.
import { useId, type ReactNode, type Ref } from "react";

import { ErrorText } from "@/components/dialog";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";

const ROW = "flex min-h-11.5 flex-wrap items-center justify-between gap-x-4 gap-y-2 px-4 py-1.5";

export function Group({ title, children }: { title: string; children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id}>
      <h3 id={id} className="mb-1.5 px-3.5 text-[13px] font-semibold text-muted-foreground">
        {title}
      </h3>
      <div className="divide-y rounded-group border bg-group dark:border-transparent">
        {children}
      </div>
    </section>
  );
}

/** What it is about at the left, and what can be done at the right, or below if there is no room. */
export function Row({
  text,
  hint,
  controls,
  children,
}: {
  text?: ReactNode;
  hint?: ReactNode;
  controls?: Ref<HTMLDivElement>;
  children?: ReactNode;
}) {
  return (
    <div className={ROW}>
      <div className="min-w-0 flex-1 basis-56">
        {text}
        {hint}
      </div>
      {children !== undefined && (
        <div ref={controls} className="flex max-w-full flex-wrap items-center gap-2">
          {children}
        </div>
      )}
    </div>
  );
}

export function Hint({ children }: { children: ReactNode }) {
  return <p className="text-xs text-muted-foreground">{children}</p>;
}

/** A row with a switch. */
export function Check({
  label,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <div className={cn(ROW, "flex-nowrap")}>
      <label htmlFor={id} className={cn("min-w-0", disabled && "opacity-50")}>
        {label}
      </label>
      <Switch
        id={id}
        checked={checked}
        disabled={disabled}
        onChange={(event) => onChange(event.target.checked)}
      />
    </div>
  );
}

/** A row that is only there if something has gone wrong. */
export function ErrorRow({ children }: { children: string | null }) {
  return children === null ? null : (
    <div className={ROW}>
      <ErrorText>{children}</ErrorText>
    </div>
  );
}
