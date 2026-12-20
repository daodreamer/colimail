// Translation of interface texts. The language comes from the setting, or else from the system.
import { createContext, useContext, useEffect, useMemo, type ReactNode } from "react";

import { errorCode } from "../api";
import type { Language } from "../settings";
import { en, type MessageKey, type Messages } from "./en";
import { zh } from "./zh";

export type Locale = "en" | "zh";
export type { MessageKey };

const catalogs: Record<Locale, Messages> = { en, zh };

/** The language to show for a setting, given the languages the system prefers. */
export function resolveLocale(setting: Language, preferred: readonly string[]): Locale {
  if (setting !== "system") {
    return setting;
  }
  for (const tag of preferred) {
    const language = tag.toLowerCase().split("-")[0];
    if (language === "zh" || language === "en") {
      return language;
    }
  }
  return "en";
}

export function systemLanguages(): readonly string[] {
  if (typeof navigator === "undefined") {
    return [];
  }
  return navigator.languages.length > 0 ? navigator.languages : [navigator.language];
}

export type Translate = (key: MessageKey, values?: Record<string, string | number>) => string;

export function translator(locale: Locale): Translate {
  const catalog = catalogs[locale];
  return (key, values) =>
    catalog[key].replace(/\{(\w+)\}/g, (whole, name: string) =>
      values && name in values ? String(values[name]) : whole,
    );
}

/** The text for the stable code of an error (`ApiError.code`). */
export function errorMessage(t: Translate, codeOrError: unknown): string {
  const code = typeof codeOrError === "string" ? codeOrError : errorCode(codeOrError);
  const key = `error.${code}`;
  return key in en ? t(key as MessageKey) : t("error.unknown");
}

type I18n = { locale: Locale; t: Translate };

const I18nContext = createContext<I18n>({ locale: "en", t: translator("en") });

export function I18nProvider({ language, children }: { language: Language; children: ReactNode }) {
  const locale = resolveLocale(language, systemLanguages());
  const value = useMemo(() => ({ locale, t: translator(locale) }), [locale]);
  useEffect(() => {
    document.documentElement.lang = locale === "zh" ? "zh-CN" : "en";
  }, [locale]);
  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18n {
  return useContext(I18nContext);
}
