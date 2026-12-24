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
  text: ReactNode;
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

export function Hint({ id, children }: { id?: string; children: ReactNode }) {
  return (
    <p id={id} className="text-xs text-muted-foreground">
      {children}
    </p>
  );
}

/** A row with a switch. */
export function Check({
  label,
  hint,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  const hintId = useId();
  return (
    <div className={cn(ROW, "flex-nowrap")}>
      <div className={cn("min-w-0", disabled && "opacity-50")}>
        <label htmlFor={id}>{label}</label>
        {hint !== undefined && <Hint id={hintId}>{hint}</Hint>}
      </div>
      <Switch
        id={id}
        checked={checked}
        disabled={disabled}
        aria-describedby={hint === undefined ? undefined : hintId}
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
