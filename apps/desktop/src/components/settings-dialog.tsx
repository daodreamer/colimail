// The settings of the whole application, in groups. Everything applies at once, so there is
// nothing to save. Those of an account are in `account-settings.tsx`.
import { useQuery, useQueryClient, type QueryKey } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type ComponentProps, type RefObject } from "react";

import { isTroubled, statusText } from "@/account-status";
import { accountTags, tagClass } from "@/account-tags";
import {
  actionChangePreferences,
  actionRequestQuit,
  actionSetAutostart,
  queryAccounts,
  queryAutostart,
  queryPreferences,
} from "@/api";
import type { Preferences } from "@/bindings/Preferences";
import { Dialog } from "@/components/dialog";
import { ExportLogs } from "@/components/export-logs";
import { MasterPassword } from "@/components/master-password";
import { Check, ErrorRow, Group, Hint, Row } from "@/components/setting-rows";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { UpdateCheck, useUpdate } from "@/components/updates";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { keys } from "@/queries";
import { updateSettings, useSettings, type Language, type Theme } from "@/settings";

type AccountActions = {
  onAddAccount: () => void;
  onManageAccount: (accountId: number) => void;
};

/** The dialogs for accounts are opened by whoever renders this, and are on top of it. */
export function SettingsDialog({
  behind,
  onClose,
  ...accountActions
}: {
  /** The content of the window, which steps back. */
  behind?: RefObject<HTMLElement | null>;
  onClose: () => void;
} & AccountActions) {
  const { t } = useI18n();
  return (
    <Dialog kind="sheet" behind={behind} title={t("settings.label")} onClose={onClose}>
      {() => (
        <div className="space-y-4.5 text-sm">
          <Appearance />
          <Accounts {...accountActions} />
          <Notifications />
          <Background />
          <Updates />
          <Group title={t("settings.masterPassword")}>
            <MasterPassword />
          </Group>
          <Group title={t("logs.title")}>
            <Row text={<p>{t("logs.hint")}</p>}>
              <ExportLogs variant="outline" />
            </Row>
          </Group>
        </div>
      )}
    </Dialog>
  );
}

function Choice<T extends string>({
  label,
  ...choice
}: { label: string } & Pick<ComponentProps<typeof Segmented<T>>, "value" | "segments" | "onChange">) {
  const id = useId();
  return (
    <Row text={<span id={id}>{label}</span>}>
      <Segmented labelledBy={id} {...choice} />
    </Row>
  );
}

function Accounts({ onAddAccount, onManageAccount }: AccountActions) {
  const { t } = useI18n();
  const { data: accounts, isError } = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  const tags = useMemo(() => accountTags(accounts ?? []), [accounts]);
  const add = useRef<HTMLButtonElement>(null);
  const count = accounts?.length ?? 0;
  const before = useRef(count);
  useEffect(() => {
    // The button that has opened the dialog is gone if the account was removed there.
    if (count < before.current && document.activeElement === document.body) {
      add.current?.focus();
    }
    before.current = count;
  }, [count]);
  return (
    <Group title={t("settings.accounts")}>
      <ErrorRow>{isError ? t("accounts.loadFailed") : null}</ErrorRow>
      {accounts?.map((account) => {
        const { id, email } = account;
        const tag = tags.get(id);
        const change = t("accounts.change", { email });
        return (
          <Row
            key={id}
            text={
              <p>
                {/* The same as in the list. The address says it as well. */}
                {tag && (
                  <span aria-hidden className={cn("mr-2 text-xs font-semibold", tagClass(tag))}>
                    {tag.name}
                  </span>
                )}
                {email}
              </p>
            }
            hint={
              <p className={cn("text-xs", isTroubled(account) ? "text-destructive" : "text-muted-foreground")}>
                {statusText(t, account)}
              </p>
            }
          >
            <Button variant="outline" aria-label={change} title={change} onClick={() => onManageAccount(id)}>
              {t("settings.changeAccount")}
            </Button>
          </Row>
        );
      })}
      <Row text={accounts?.length === 0 && <p className="text-muted-foreground">{t("accounts.empty")}</p>}>
        <Button ref={add} variant="outline" onClick={onAddAccount}>
          <Plus aria-hidden />
          {t("add.title")}
        </Button>
      </Row>
    </Group>
  );
}

/** A value that Rust keeps. It is shown as changed at once, and as it was if that fails. */
function useStored<T>(queryKey: QueryKey, query: () => Promise<T>, change: (value: T) => Promise<void>) {
  const client = useQueryClient();
  const { data, error } = useQuery({ queryKey, queryFn: query });
  const [failure, setFailure] = useState<unknown>(null);
  const update = (next: (value: T) => T) => {
    // Another change may not have been rendered yet.
    const latest = client.getQueryData<T>(queryKey);
    if (latest === undefined) {
      return;
    }
    const value = next(latest);
    setFailure(null);
    client.setQueryData(queryKey, value);
    change(value)
      .catch(setFailure)
      .finally(() => void client.invalidateQueries({ queryKey }));
  };
  return { value: data, update, error: failure ?? error };
}

function Appearance() {
  const { t } = useI18n();
  const { theme, language, conversations } = useSettings();
  return (
    <Group title={t("settings.appearance")}>
      <Choice<Theme>
        label={t("settings.theme")}
        value={theme}
        segments={[
          { value: "system", label: t("settings.theme.system") },
          { value: "light", label: t("settings.theme.light") },
          { value: "dark", label: t("settings.theme.dark") },
        ]}
        onChange={(value) => updateSettings({ theme: value })}
      />
      <Choice<Language>
        label={t("settings.language")}
        value={language}
        segments={[
          { value: "system", label: t("settings.language.system") },
          // Each language is named in itself.
          { value: "zh", label: "中文", lang: "zh-CN" },
          { value: "en", label: "English", lang: "en" },
        ]}
        onChange={(value) => updateSettings({ language: value })}
      />
      <Check
        label={t("settings.conversations")}
        checked={conversations}
        onChange={(value) => updateSettings({ conversations: value })}
      />
    </Group>
  );
}

function Notifications() {
  const { t } = useI18n();
  const { value, update, error } = useStored<Preferences>(
    keys.preferences,
    queryPreferences,
    actionChangePreferences,
  );
  return (
    <Group title={t("settings.notifications")}>
      <Check
        label={t("settings.notify")}
        checked={value?.notify ?? false}
        disabled={value === undefined}
        onChange={(notify) => update((latest) => ({ ...latest, notify }))}
      />
      <Check
        label={t("settings.notifyDetails")}
        hint={t("settings.notifyDetailsHint")}
        checked={value?.notifyDetails ?? false}
        disabled={!value?.notify}
        onChange={(notifyDetails) => update((latest) => ({ ...latest, notifyDetails }))}
      />
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </Group>
  );
}

function Background() {
  const { t } = useI18n();
  const { value, update, error } = useStored(keys.autostart, queryAutostart, actionSetAutostart);
  return (
    <Group title={t("settings.background")}>
      <Row text={<Hint>{t("settings.backgroundHint")}</Hint>}>
        <Button variant="outline" onClick={() => void actionRequestQuit().catch(() => {})}>
          {t("settings.quit")}
        </Button>
      </Row>
      <Check
        label={t("settings.autostart")}
        hint={t("settings.autostartHint")}
        checked={value ?? false}
        disabled={value === undefined}
        onChange={(enabled) => update(() => enabled)}
      />
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </Group>
  );
}

function Updates() {
  const { t } = useI18n();
  const canUpdate = useUpdate().kind !== "unsupported";
  const { value, update, error } = useStored<Preferences>(
    keys.preferences,
    queryPreferences,
    actionChangePreferences,
  );
  return (
    <Group title={t("update.title")}>
      <UpdateCheck isRow />
      {canUpdate && (
        <Check
          label={t("update.automatic")}
          hint={t("update.automaticHint")}
          checked={value?.checkUpdates ?? false}
          disabled={value === undefined}
          onChange={(checkUpdates) => update((latest) => ({ ...latest, checkUpdates }))}
        />
      )}
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </Group>
  );
}
