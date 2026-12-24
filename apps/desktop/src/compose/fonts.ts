// The fonts that can be chosen, and how they are called.
import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";

import { queryFonts } from "@/api";
import type { FontView } from "@/bindings/FontView";
import type { Locale } from "@/i18n";
import { keys } from "@/queries";
import { getSettings, updateSettings } from "@/settings";

const NONE: readonly FontView[] = [];
const MAX_RECENT = 10;
/** The Chinese fonts that people look for first. */
const USUAL = ["simsun", "microsoft yahei", "simhei", "kaiti", "fangsong", "dengxian", "pingfang sc", "songti sc", "kaiti sc", "heiti sc"];

export function useFonts(): readonly FontView[] {
  return useQuery({ queryKey: keys.fonts, queryFn: queryFonts }).data ?? NONE;
}

export const fontLabel = ({ family, chineseName }: FontView, locale: Locale) =>
  locale === "zh" ? (chineseName ?? family) : family;

/** Fonts in groups, in the order of the list. */
export function useFontGroups(locale: Locale): { chinese: FontView[]; western: FontView[] } {
  const fonts = useFonts();
  return useMemo(() => {
    const rank = ({ family }: FontView) => {
      const index = USUAL.indexOf(family.toLowerCase());
      return index === -1 ? USUAL.length : index;
    };
    const inOrder = (list: FontView[]) =>
      list.sort(
        (a, b) => rank(a) - rank(b) || fontLabel(a, locale).localeCompare(fontLabel(b, locale), locale),
      );
    return {
      chinese: inOrder(fonts.filter(({ isChinese }) => isChinese)),
      western: inOrder(fonts.filter(({ isChinese }) => !isChinese)),
    };
  }, [fonts, locale]);
}

export function rememberFont(family: string): void {
  const others = getSettings().recentFonts.filter((name) => name !== family);
  updateSettings({ recentFonts: [family, ...others].slice(0, MAX_RECENT) });
}
