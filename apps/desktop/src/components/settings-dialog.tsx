// The settings of the whole application, in sections. Everything applies at once, so there is
// nothing to save. Those of an account are in `account-settings.tsx`.
import { useQuery, useQueryClient, type QueryKey } from "@tanstack/react-query";
import { useId, useState, type ReactNode } from "react";

import {
  actionChangePreferences,
  actionRequestQuit,
  actionSetAutostart,
  queryAutostart,
  queryPreferences,
} from "@/api";
import type { Preferences } from "@/bindings/Preferences";
import { Dialog } from "@/components/dialog";
import { ExportLogs } from "@/components/export-logs";
import { MasterPassword } from "@/components/master-password";
import { Button } from "@/components/ui/button";
import { UpdateCheck, useUpdate } from "@/components/updates";
import { errorMessage, useI18n } from "@/i18n";
import { keys } from "@/queries";
import { updateSettings, useSettings, type Language, type Theme } from "@/settings";

export function SettingsDialog({ onClose }: { onClose: () => void }) {
  const { t } = useI18n();
  return (
    <Dialog title={t("settings.label")} onClose={onClose}>
      {(close) => (
        <>
          <div className="relative max-h-[65vh] space-y-5 overflow-y-auto p-1 text-sm">
            <Appearance />
            <Notifications />
            <Background />
            <Updates />
            <Section title={t("settings.masterPassword")}>
              <MasterPassword />
            </Section>
            <Section title={t("logs.title")}>
              <p className="text-xs text-muted-foreground">{t("logs.hint")}</p>
              <ExportLogs variant="outline" />
            </Section>
          </div>
          <div className="mt-4 flex justify-between gap-2">
            <Button variant="outline" onClick={() => void actionRequestQuit().catch(() => {})}>
              {t("settings.quit")}
            </Button>
            <Button variant="outline" onClick={close}>
              {t("settings.close")}
            </Button>
          </div>
        </>
      )}
    </Dialog>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  const id = useId();
  return (
    <section aria-labelledby={id} className="space-y-2">
      <h3 id={id} className="font-semibold">
        {title}
      </h3>
      {children}
    </section>
  );
}

function Choice<T extends string>({
  label,
  value,
  onChange,
  children,
}: {
  label: string;
  value: T;
  onChange: (value: T) => void;
  children: ReactNode;
}) {
  const id = useId();
  return (
    <div className="flex items-center justify-between gap-4">
      <label htmlFor={id}>{label}</label>
      <select
        id={id}
        className="h-8 w-40 rounded-md border bg-background px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring"
        value={value}
        onChange={(event) => onChange(event.target.value as T)}
      >
        {children}
      </select>
    </div>
  );
}

function Check({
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
    <div className="flex gap-2">
      <input
        id={id}
        type="checkbox"
        className="mt-0.5 size-4 shrink-0 accent-primary outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
        checked={checked}
        disabled={disabled}
        aria-describedby={hint === undefined ? undefined : hintId}
        onChange={(event) => onChange(event.target.checked)}
      />
      <div className={disabled ? "opacity-50" : undefined}>
        <label htmlFor={id}>{label}</label>
        {hint !== undefined && (
          <p id={hintId} className="text-xs text-muted-foreground">
            {hint}
          </p>
        )}
      </div>
    </div>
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

function Problem({ error }: { error: unknown }) {
  const { t } = useI18n();
  return error === null ? null : (
    <p role="alert" className="text-destructive">
      {errorMessage(t, error)}
    </p>
  );
}

function Appearance() {
  const { t } = useI18n();
  const { theme, language } = useSettings();
  return (
    <Section title={t("settings.appearance")}>
      <Choice<Theme>
        label={t("settings.theme")}
        value={theme}
        onChange={(value) => updateSettings({ theme: value })}
      >
        <option value="system">{t("settings.theme.system")}</option>
        <option value="light">{t("settings.theme.light")}</option>
        <option value="dark">{t("settings.theme.dark")}</option>
      </Choice>
      <Choice<Language>
        label={t("settings.language")}
        value={language}
        onChange={(value) => updateSettings({ language: value })}
      >
        <option value="system">{t("settings.language.system")}</option>
        {/* Each language is named in itself. */}
        <option value="zh" lang="zh-CN">
          中文
        </option>
        <option value="en" lang="en">
          English
        </option>
      </Choice>
    </Section>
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
    <Section title={t("settings.notifications")}>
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
      <Problem error={error} />
    </Section>
  );
}

function Background() {
  const { t } = useI18n();
  const { value, update, error } = useStored(keys.autostart, queryAutostart, actionSetAutostart);
  return (
    <Section title={t("settings.background")}>
      <p className="text-xs text-muted-foreground">{t("settings.backgroundHint")}</p>
      <Check
        label={t("settings.autostart")}
        hint={t("settings.autostartHint")}
        checked={value ?? false}
        disabled={value === undefined}
        onChange={(enabled) => update(() => enabled)}
      />
      <Problem error={error} />
    </Section>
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
    <Section title={t("update.title")}>
      <UpdateCheck />
      {canUpdate ? (
        <Check
          label={t("update.automatic")}
          hint={t("update.automaticHint")}
          checked={value?.checkUpdates ?? false}
          disabled={value === undefined}
          onChange={(checkUpdates) => update((latest) => ({ ...latest, checkUpdates }))}
        />
      ) : (
        <p className="text-xs text-muted-foreground">{t("update.unsupported")}</p>
      )}
      <Problem error={error} />
    </Section>
  );
}
