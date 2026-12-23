// The state of an account in words.
import type { AccountView } from "./bindings/AccountView";
import { errorMessage, type useI18n } from "./i18n";

type Translate = ReturnType<typeof useI18n>["t"];

/** Whether the user should know about the state without looking for it. */
export function isTroubled({ status: { state } }: AccountView): boolean {
  return state === "retrying" || state === "login_required" || state === "failed";
}

/** The state, and the reason if there is one. */
export function statusText(t: Translate, { status: { state, code } }: AccountView): string {
  return t(`state.${state}`) + (code ? ` · ${errorMessage(t, code)}` : "");
}
