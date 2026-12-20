// Applies the theme setting to the page: the `dark` class on <html>, which styles.css uses.
import { useEffect } from "react";

import { getSettings, type Theme } from "./settings";

const DARK_QUERY = "(prefers-color-scheme: dark)";

function systemIsDark(): boolean {
  return typeof matchMedia === "function" && matchMedia(DARK_QUERY).matches;
}

export function applyTheme(theme: Theme = getSettings().theme): void {
  const dark = theme === "dark" || (theme === "system" && systemIsDark());
  document.documentElement.classList.toggle("dark", dark);
}

/** Keeps the page in the chosen theme, following the system while the setting says so. */
export function useTheme(theme: Theme): void {
  useEffect(() => {
    applyTheme(theme);
    if (theme !== "system" || typeof matchMedia !== "function") {
      return;
    }
    const media = matchMedia(DARK_QUERY);
    const follow = () => applyTheme(theme);
    media.addEventListener("change", follow);
    return () => media.removeEventListener("change", follow);
  }, [theme]);
}
