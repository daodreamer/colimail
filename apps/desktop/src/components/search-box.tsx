// The search box above the message list.
import { Search as SearchIcon, X } from "lucide-react";
import type { KeyboardEvent, Ref } from "react";

import type { AccountView } from "@/bindings/AccountView";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";
import type { Search } from "@/search";
import { SEARCH_KEY } from "@/shortcuts";

export function SearchBox({
  search,
  accounts,
  input,
  onLeave,
}: {
  search: Search;
  accounts: readonly AccountView[];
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
    <search className="space-y-1.5 border-b p-2">
      <div className="relative">
        <SearchIcon
          aria-hidden
          className="pointer-events-none absolute top-1/2 left-2 size-4 -translate-y-1/2 text-muted-foreground"
        />
        <input
          ref={input}
          type="text"
          role="searchbox"
          aria-label={t("search.label")}
          placeholder={t("search.placeholder", { key: SEARCH_KEY })}
          autoComplete="off"
          spellCheck={false}
          className="h-8 w-full rounded-md border bg-background px-8 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring"
          value={search.text}
          onChange={(event) => search.setText(event.target.value)}
          onCompositionStart={() => search.setComposing(true)}
          onCompositionEnd={() => search.setComposing(false)}
          onKeyDown={onKeyDown}
        />
        {search.text !== "" && (
          <Button
            variant="ghost"
            size="icon"
            className="absolute top-1/2 right-0.5 -translate-y-1/2"
            aria-label={t("search.clear")}
            title={t("search.clear")}
            onClick={search.clear}
          >
            <X />
          </Button>
        )}
      </div>
      {search.query !== "" && accounts.length > 1 && (
        <select
          aria-label={t("search.account")}
          className="h-7 w-full rounded-md border bg-background px-1.5 text-xs text-foreground outline-none focus-visible:ring-2 focus-visible:ring-ring"
          value={search.accountId ?? ""}
          onChange={(event) =>
            search.setAccountId(event.target.value === "" ? null : Number(event.target.value))
          }
        >
          <option value="">{t("search.allAccounts")}</option>
          {accounts.map((account) => (
            <option key={account.id} value={account.id}>
              {account.email}
            </option>
          ))}
        </select>
      )}
    </search>
  );
}
