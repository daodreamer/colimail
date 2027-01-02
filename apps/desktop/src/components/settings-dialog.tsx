// The settings of the whole application. Everything applies at once.
import { useQuery, useQueryClient, type QueryKey } from "@tanstack/react-query";
import { Plus } from "lucide-react";
import { useEffect, useId, useMemo, useRef, useState, type ComponentProps, type RefObject } from "react";

import { isTroubled, statusText } from "@/account-status";
import { accountTags, tagClass } from "@/account-tags";
import { About } from "@/components/about";
import {
  actionChangePreferences,
  actionDistrustSender,
  actionPlaySound,
  actionRequestQuit,
  actionSetAutostart,
  queryAccounts,
  queryAutostart,
  queryPreferences,
  queryTrustedSenders,
} from "@/api";
import type { AccountView } from "@/bindings/AccountView";
import type { MailSound } from "@/bindings/MailSound";
import type { Preferences } from "@/bindings/Preferences";
import { Dialog, ErrorText } from "@/components/dialog";
import { ExportLogs } from "@/components/export-logs";
import { MasterPassword } from "@/components/master-password";
import { useSignatureRow } from "@/components/signature-settings";
import { Check, ErrorRow, Group, Hint, Row } from "@/components/setting-rows";
import { Templates, type TemplateQuestion } from "@/components/templates";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { UpdateCheck, useUpdate } from "@/components/updates";
import { errorMessage, useI18n } from "@/i18n";
import { fontLabel, useFontGroups } from "@/compose/fonts";
import { SIZES } from "@/compose/sizes";
import { cn } from "@/lib/utils";
import { platform } from "@/platform";
import { keys, refreshPictures } from "@/queries";
import { updateSettings, useSettings, type Language, type Theme } from "@/settings";

type AccountActions = {
  onAddAccount: () => void;
  onManageAccount: (accountId: number) => void;
};

/** The dialogs for accounts are rendered by the parent, on top of this one. */
export function SettingsDialog({
  behind,
  onEditSignature,
  templatesRequest = 0,
  onTemplate,
  onClose,
  ...accountActions
}: {
  /** The content of the window, which steps back. */
  behind?: RefObject<HTMLElement | null>;
  onEditSignature: (accountId: number) => void;
  /** Changes when the user wants to see the templates. */
  templatesRequest?: number;
  onTemplate: (question: TemplateQuestion) => void;
  onClose: () => void;
} & AccountActions) {
  const { t } = useI18n();
  return (
    <Dialog kind="sheet" behind={behind} title={t("settings.label")} onClose={onClose}>
      {() => (
        <div className="space-y-4.5 text-sm">
          <Appearance />
          <Writing />
          <Signatures onEdit={onEditSignature} />
          <Templates request={templatesRequest} onAsk={onTemplate} />
          <Accounts {...accountActions} />
          <Sorting />
          <Pictures />
          <Notifications />
          <Background />
          <Updates />
          <Group title={t("settings.masterPassword")}>
            <MasterPassword />
          </Group>
          <Group title={t("logs.title")}>
            <Row>
              <ExportLogs variant="outline" />
            </Row>
          </Group>
          <About />
        </div>
      )}
    </Dialog>
  );
}

function Choice<T extends string>({
  label,
  ...choice
}: { label: string } & Pick<
  ComponentProps<typeof Segmented<T>>,
  "value" | "segments" | "onChange" | "disabled"
>) {
  const id = useId();
  return (
    <Row
      text={
        <span id={id} className={cn(choice.disabled && "opacity-50")}>
          {label}
        </span>
      }
    >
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

function Signatures({ onEdit }: { onEdit: (accountId: number) => void }) {
  const { t } = useI18n();
  const { data: accounts } = useQuery({ queryKey: keys.accounts, queryFn: queryAccounts });
  if (!accounts || accounts.length === 0) {
    return null;
  }
  return (
    <Group title={t("signature.all")}>
      {accounts.map((account) => (
        <SignatureRow key={account.id} account={account} onEdit={onEdit} />
      ))}
    </Group>
  );
}

function SignatureRow({
  account,
  onEdit,
}: {
  account: AccountView;
  onEdit: (accountId: number) => void;
}) {
  const { t } = useI18n();
  const { text, button, error } = useSignatureRow(account, onEdit);
  const hint = error ? <ErrorText>{errorMessage(t, error)}</ErrorText> : text;
  return (
    <Row text={<p className="truncate">{account.email}</p>} hint={hint}>
      {button}
    </Row>
  );
}

/** A value that Rust keeps. It is shown as changed at once, and reset if that fails. */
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

/** How the text of new messages looks. */
function Writing() {
  const { t, locale } = useI18n();
  const fontId = useId();
  const sizeId = useId();
  const { chinese, western } = useFontGroups(locale);
  const { value, update, error } = useStored<Preferences>(
    keys.preferences,
    queryPreferences,
    actionChangePreferences,
  );
  const sets = [
    { title: t("format.fonts.chinese"), fonts: chinese },
    { title: t("format.fonts.western"), fonts: western },
  ].filter(({ fonts }) => fonts.length > 0);
  const all = [...chinese, ...western];
  const font = value?.composeFont ?? "";
  const size = value?.composeSize ?? 0;
  const sizes: readonly number[] = SIZES;
  return (
    <Group title={t("settings.compose")}>
      <Row text={<label htmlFor={fontId}>{t("settings.composeFont")}</label>}>
        <Select
          id={fontId}
          size="sm"
          className="w-52"
          value={font}
          disabled={value === undefined}
          onChange={(event) => {
            const chosen = all.find(({ family }) => family === event.target.value);
            if (chosen) {
              const { family: composeFont, kind: composeFontKind } = chosen;
              update((latest) => ({ ...latest, composeFont, composeFontKind }));
            }
          }}
        >
          {/* It may not be installed, or the list may not be loaded yet. */}
          {!all.some(({ family }) => family === font) && <option value={font}>{font}</option>}
          {(locale === "zh" ? sets : sets.reverse()).map(({ title, fonts }) => (
            <optgroup key={title} label={title}>
              {fonts.map((item) => (
                <option key={item.family} value={item.family}>
                  {fontLabel(item, locale)}
                </option>
              ))}
            </optgroup>
          ))}
        </Select>
      </Row>
      <Row text={<label htmlFor={sizeId}>{t("settings.composeSize")}</label>}>
        <Select
          id={sizeId}
          size="sm"
          className="w-24"
          value={size}
          disabled={value === undefined}
          onChange={(event) => {
            const composeSize = Number(event.target.value);
            update((latest) => ({ ...latest, composeSize }));
          }}
        >
          {(sizes.includes(size) ? sizes : [size, ...sizes]).map((item) => (
            <option key={item} value={item}>
              {item}
            </option>
          ))}
        </Select>
      </Row>
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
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
        checked={value?.notifyDetails ?? false}
        disabled={!value?.notify}
        onChange={(notifyDetails) => update((latest) => ({ ...latest, notifyDetails }))}
      />
      {/* On Linux, the desktop decides. */}
      {platform() !== "linux" && (
        <Choice<MailSound>
          label={t("settings.notifySound")}
          value={value?.notifySound}
          segments={[
            { value: "wings", label: t("settings.notifySound.wings") },
            { value: "bird", label: t("settings.notifySound.bird") },
            { value: "layers", label: t("settings.notifySound.layers") },
            { value: "paper", label: t("settings.notifySound.paper") },
          ]}
          disabled={!value?.notify}
          onChange={(notifySound) => {
            void actionPlaySound(notifySound).catch(() => {});
            update((latest) => ({ ...latest, notifySound }));
          }}
        />
      )}
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </Group>
  );
}

function Sorting() {
  const { t } = useI18n();
  const { value, update, error } = useStored<Preferences>(
    keys.preferences,
    queryPreferences,
    actionChangePreferences,
  );
  return (
    <Group title={t("role.inbox")}>
      <Check
        label={t("settings.sortPromotions")}
        checked={value?.sortPromotions ?? false}
        disabled={value === undefined}
        onChange={(sortPromotions) => update((latest) => ({ ...latest, sortPromotions }))}
      />
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </Group>
  );
}

function Pictures() {
  const { t } = useI18n();
  const client = useQueryClient();
  const { value, update, error } = useStored<Preferences>(
    keys.preferences,
    queryPreferences,
    async (preferences) => {
      await actionChangePreferences(preferences);
      await refreshPictures(client);
    },
  );
  const trusted = useQuery({ queryKey: keys.trustedSenders, queryFn: queryTrustedSenders });
  const [failure, setFailure] = useState<unknown>(null);
  const list = useRef<HTMLUListElement>(null);
  const distrust = async (address: string, button: HTMLElement) => {
    setFailure(null);
    try {
      await actionDistrustSender(address);
    } catch (reason) {
      setFailure(reason);
      return;
    }
    if (document.activeElement === button) {
      // The focus goes to the next one, or the one before, or else the switch.
      const buttons = [...(list.current?.querySelectorAll("button") ?? [])];
      const index = buttons.findIndex((other) => other === button);
      const above = list.current?.closest("section")?.querySelector("input");
      (buttons[index + 1] ?? buttons[index - 1] ?? above)?.focus();
    }
    await refreshPictures(client);
  };
  const problem = error ?? trusted.error ?? failure;
  return (
    <Group title={t("settings.pictures")}>
      <Check
        label={t("settings.showPictures")}
        checked={value?.showPictures ?? false}
        disabled={value === undefined}
        onChange={(showPictures) => update((latest) => ({ ...latest, showPictures }))}
      />
      {trusted.data !== undefined && trusted.data.length > 0 && (
        <div className="px-4 py-2.5">
          <p className="mb-1">{t("settings.trustedSenders")}</p>
          <ul ref={list} aria-label={t("settings.trustedSenders")}>
            {trusted.data.map((address) => (
              <li key={address} className="flex min-h-9 items-center justify-between gap-4 py-0.5">
                <span title={address} className="min-w-0 truncate text-muted-foreground">
                  {address}
                </span>
                <Button
                  variant="outline"
                  size="sm"
                  aria-label={t("settings.distrustSender", { address })}
                  onClick={({ currentTarget }) => void distrust(address, currentTarget)}
                >
                  {t("settings.distrust")}
                </Button>
              </li>
            ))}
          </ul>
        </div>
      )}
      <ErrorRow>{problem ? errorMessage(t, problem) : null}</ErrorRow>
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
          checked={value?.checkUpdates ?? false}
          disabled={value === undefined}
          onChange={(checkUpdates) => update((latest) => ({ ...latest, checkUpdates }))}
        />
      )}
      <ErrorRow>{error && errorMessage(t, error)}</ErrorRow>
    </Group>
  );
}
