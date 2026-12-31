// What was searched for is marked where Rust found it, whatever the row makes of the texts.
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import type { MessageRow } from "@/bindings/MessageRow";
import type { Person } from "@/bindings/Person";
import type { RowMatches } from "@/bindings/RowMatches";
import { I18nProvider, translator, type Locale } from "@/i18n";
import { rowPeople, rowPeopleSpans } from "@/message-people";
import { ListRow } from "@/panes/ListRow";
import { message } from "@/test-world";

import SAMPLES from "../../../../crates/mail-store/tests/search-marks.json";
import { trimmedSpans, type Span } from "./marked";

afterEach(cleanup);

const spansOf = (marks: number[][]) => marks.map(([from = 0, to = 0]): [number, number] => [from, to]);
const NOTHING: RowMatches = { subject: [], preview: [], from: [], to: [], cc: [] };

function show(row: MessageRow, matches?: Partial<RowMatches>, language: Locale = "en") {
  const { container } = render(
    <I18nProvider language={language}>
      <ListRow
        row={row}
        rowKey={row.id}
        index={0}
        total={1}
        top={0}
        isDragged={false}
        isSelected={false}
        hasPill={false}
        isActive={false}
        hasMenu={false}
        isTrash={false}
        account={undefined}
        folderName={undefined}
        folderLabel={undefined}
        matches={matches && { ...NOTHING, ...matches }}
        onClick={() => {}}
        onDoubleClick={undefined}
        onMark={() => {}}
        onDelete={() => {}}
      />
    </I18nProvider>,
  );
  const option = container.querySelector("[role=option]") as HTMLElement;
  return {
    text: option.textContent,
    marked: [...option.querySelectorAll("[data-match]")].map((mark) => mark.textContent),
    roles: [...option.querySelectorAll("mark, [role]")].length,
  };
}

describe.each(SAMPLES)("$why: $query", ({ text, marks, marked }) => {
  const spans = spansOf(marks);
  test("is marked in every line, and the text stays the same", () => {
    const sender: Person = { name: text, email: "a@example.com" };
    const row = message(1, { subject: text, preview: text, from: [sender] });
    const found = show(row, {
      subject: spans,
      preview: spans,
      from: [{ name: spans, email: [] }],
    });
    // None of the samples has marks in the space around it.
    expect(found.marked).toEqual([...marked, ...marked, ...marked]);
    expect(found.roles).toBe(0);
    cleanup();
    expect(found.text).toBe(show(row).text);
  });
});

test("space around a text is left out, with what is marked in it", () => {
  const spans: Span[] = [[0, 1], [2, 4], [5, 8]];
  const cut = (text: string) =>
    trimmedSpans(text, spans).map(([from, to]) => text.trim().slice(from, to));
  expect(cut("  ab cd  ")).toEqual(["ab", "cd"]);
  // Rust does not call this one a space.
  expect(cut("\ufeff\ufeffab cd ")).toEqual(["ab", "cd"]);
  expect(cut("   ")).toEqual([]);
});

test("texts that stand in for missing ones are never marked", () => {
  const all: Span[] = [[0, 2]];
  const matches = {
    subject: all as [number, number][],
    from: [{ name: all as [number, number][], email: [] }],
  };
  const row = message(1, { subject: "   ", from: [{ name: "  ", email: "ab@example.com" }] });
  expect(show(row, matches).marked).toEqual([]);
  cleanup();
  expect(show(message(1, { subject: null, from: [], preview: null }), matches).marked).toEqual([]);
});

test("an address is marked only where the address is shown", () => {
  const found = { from: [{ name: [], email: [[0, 3]] as [number, number][] }] };
  expect(show(message(1, { from: [{ name: "Ada", email: "ada@x.org" }] }), found).marked).toEqual([]);
  cleanup();
  expect(show(message(1, { from: [{ name: null, email: "ada@x.org" }] }), found).marked).toEqual([
    "ada",
  ]);
});

describe.each(["en", "zh"] as const)("recipients in %s", (locale) => {
  const people: Person[] = [
    { name: " 👍 Ada", email: "a@x.org" },
    { name: null, email: "ada@x.org" },
    { name: "Bo Ada", email: "b@x.org" },
  ];
  const found = [
    { name: [[4, 7]] as [number, number][], email: [] },
    { name: [], email: [[0, 3]] as [number, number][] },
    { name: [[3, 6]] as [number, number][], email: [] },
  ];
  test.each([
    ["to", 3],
    ["to", 9],
    ["cc", 3],
    ["cc", 9],
  ] as const)("%s, of %i", (kind, count) => {
    const row = message(1, { isOutgoing: true, [kind]: people, [`${kind}Count`]: count });
    const t = translator(locale);
    const text = rowPeople(t, locale, row);
    const spans = rowPeopleSpans(t, locale, row, { ...NOTHING, [kind]: found });
    expect(spans.map(([from, to]) => text.slice(from, to))).toEqual(["Ada", "ada", "Ada"]);
    expect(show(row, { [kind]: found }, locale).marked).toEqual(["Ada", "ada", "Ada"]);
  });
  test("nobody", () => {
    const row = message(1, { isOutgoing: true });
    expect(rowPeopleSpans(translator(locale), locale, row, NOTHING)).toEqual([]);
  });
});

test("nothing is looked up for a list without a search", () => {
  const row = message(1, { subject: "Ada" });
  const trim = vi.spyOn(String.prototype, "trimStart");
  expect(show(row).marked).toEqual([]);
  expect(trim).not.toHaveBeenCalled();
});
