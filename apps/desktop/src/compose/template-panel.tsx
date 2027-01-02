// The list of templates that the toolbar opens.
import { BookmarkPlus, Settings2 } from "lucide-react";
import type { ReactNode } from "react";

import type { TemplateView } from "@/bindings/TemplateView";
import { useTemplates } from "@/components/templates";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

const ITEM =
  "flex h-8 w-full items-center gap-2.5 rounded-item px-2.5 text-left -outline-offset-2 enabled:hover:bg-accent focus:bg-accent disabled:text-muted-foreground disabled:opacity-60";
const ICON = "size-4 shrink-0 text-muted-foreground";

export function TemplatePanel({
  canSave,
  onInsert,
  onSave,
  onManage,
}: {
  /** Whether something is selected that can be one. */
  canSave: boolean;
  onInsert: (template: TemplateView) => void;
  onSave: () => void;
  onManage: () => void;
}) {
  const { t } = useI18n();
  const { list, error } = useTemplates();
  const isEmpty = list?.length === 0;
  const item = (text: string, icon: ReactNode, work: () => void, isDisabled = false) => (
    <button
      type="button"
      role="menuitem"
      tabIndex={-1}
      disabled={isDisabled}
      className={ITEM}
      onClick={work}
    >
      {icon}
      <span className="min-w-0 flex-1 truncate">{text}</span>
    </button>
  );
  return (
    <div className="w-64 max-w-full">
      {(isEmpty || error) && (
        <p className="px-2.5 py-1.5 text-xs text-muted-foreground">
          {error ? errorMessage(t, error) : t("template.none")}
        </p>
      )}
      <div
        role="group"
        aria-label={t("template.insert")}
        className="relative max-h-[min(20rem,45vh)] overflow-y-auto"
      >
        {list?.map((template) => (
          <button
            key={template.id}
            type="button"
            role="menuitem"
            tabIndex={-1}
            title={template.name}
            // There is nothing to insert.
            disabled={template.html === ""}
            className={ITEM}
            onClick={() => onInsert(template)}
          >
            <span className="min-w-0 flex-1 truncate">{template.name}</span>
          </button>
        ))}
      </div>
      <div role="group" className={cn(list && "mt-1 border-t pt-1")}>
        {item(t("template.saveSelection"), <BookmarkPlus aria-hidden className={ICON} />, onSave, !canSave)}
        {item(t("template.manage"), <Settings2 aria-hidden className={ICON} />, onManage)}
      </div>
    </div>
  );
}
