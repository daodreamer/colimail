// The search box above the message list.
import { Search as SearchIcon, X } from "lucide-react";
import type { KeyboardEvent, Ref } from "react";

import { Button } from "@/components/ui/button";
import { TextInput } from "@/components/ui/input";
import { useI18n } from "@/i18n";
import type { Search } from "@/search";
import { searchKey } from "@/shortcuts";

export function SearchBox({
  search,
  input,
  onLeave,
}: {
  search: Search;
  input: Ref<HTMLInputElement>;
  /** The arrow key goes on to the list. */
  onLeave: () => void;
}) {
  const { t } = useI18n();
  const onKeyDown = (event: KeyboardEvent) => {
    // These keys belong to the input method while it composes.
    if (event.nativeEvent.isComposing) {
      return;
    }
    const actions: Record<string, () => void> = {
      Enter: search.submit,
      Escape: search.clear,
      ArrowDown: onLeave,
    };
    const action = actions[event.key];
    if (action) {
      event.preventDefault();
      action();
    }
  };
  return (
    <search className="px-2.5 pt-2.5 pb-1.5">
      <div className="relative">
        <SearchIcon
          aria-hidden
          className="pointer-events-none absolute top-1/2 left-3.5 size-4 -translate-y-1/2 text-muted-foreground"
        />
        <TextInput
          ref={input}
          type="text"
          role="searchbox"
          aria-label={t("search.label")}
          placeholder={t("search.placeholder", { key: searchKey() })}
          autoComplete="off"
          spellCheck={false}
          className="pr-9 pl-9.5"
          value={search.text}
          onChange={(event) => search.setText(event.target.value)}
          onCompositionStart={() => search.setComposing(true)}
          onCompositionEnd={() => search.setComposing(false)}
          onKeyDown={onKeyDown}
        />
        {search.text !== "" && (
          <Button
            variant="ghost"
            size="icon-sm"
            className="absolute top-1 right-1 -outline-offset-2"
            aria-label={t("search.clear")}
            title={t("search.clear")}
            onClick={search.clear}
          >
            <X />
          </Button>
        )}
      </div>
    </search>
  );
}
