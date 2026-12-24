// Who is behind a message, in the one line that lists have for it. What the user has written themselves
// says whom it is for, because their own name on every row says nothing.
import type { MessageRow } from "./bindings/MessageRow";
import type { Person } from "./bindings/Person";
import { personName } from "./format";
import type { Locale, Translate } from "./i18n";

/** The first of `count` people, and how many there are if that is more. */
export function someNames(
  t: Translate,
  locale: Locale,
  people: readonly Person[],
  count: number,
): string {
  const names = people.map(personName).join(locale === "zh" ? "、" : ", ");
  return count > people.length ? t("people.more", { names, count: count - people.length }) : names;
}

export function rowPeople(t: Translate, locale: Locale, row: MessageRow): string {
  if (!row.isOutgoing) {
    return row.from[0] ? personName(row.from[0]) : t("list.unknownSender");
  }
  const [people, count] = row.toCount > 0 ? [row.to, row.toCount] : [row.cc, row.ccCount];
  return count > 0
    ? t("people.to", { names: someNames(t, locale, people, count) })
    : t("people.none");
}
