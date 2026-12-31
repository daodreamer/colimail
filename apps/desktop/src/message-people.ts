// The people in the row of a message. For messages of the user it is the recipients, because their
// own name says nothing.
import type { MessageRow } from "./bindings/MessageRow";
import type { Person } from "./bindings/Person";
import type { PersonMatches } from "./bindings/PersonMatches";
import type { RowMatches } from "./bindings/RowMatches";
import { trimmedSpans, type Span } from "./components/marked";
import { personName } from "./format";
import type { Locale, Translate } from "./i18n";

const separator = (locale: Locale) => (locale === "zh" ? "、" : ", ");

/** The first of `count` people, and how many there are if that is more. */
export function someNames(
  t: Translate,
  locale: Locale,
  people: readonly Person[],
  count: number,
): string {
  const names = people.map(personName).join(separator(locale));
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

/** Where `rowPeople` shows what was searched for. */
export function rowPeopleSpans(
  t: Translate,
  locale: Locale,
  row: MessageRow,
  matches: RowMatches,
): readonly Span[] {
  if (!row.isOutgoing) {
    return row.from[0] ? nameSpans(row.from[0], matches.from[0]) : [];
  }
  const [people, count, found] =
    row.toCount > 0 ? [row.to, row.toCount, matches.to] : [row.cc, row.ccCount, matches.cc];
  // Without values, the text still has the place for the names.
  let start = t("people.to").indexOf("{names}");
  if (count > people.length) {
    start += t("people.more").indexOf("{names}");
  }
  return people.flatMap((person, index) => {
    const at = start;
    start += personName(person).length + separator(locale).length;
    return nameSpans(person, found[index]).map(([from, to]): Span => [at + from, at + to]);
  });
}

/** The same for `personName`. */
function nameSpans({ name }: Person, matches: PersonMatches | undefined): readonly Span[] {
  if (!matches) {
    return [];
  }
  return name?.trim() ? trimmedSpans(name, matches.name) : matches.email;
}
