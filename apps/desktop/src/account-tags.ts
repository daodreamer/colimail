// Short names and colours for accounts, where the whole address would take too much room.

/** How many colours there are: `--tag-1` to `--tag-6` in `styles.css`. */
export const TAG_COLORS = 6;

export type AccountTag = {
  /** Always shown, because a colour alone cannot be told apart by everybody. */
  name: string;
  /** From 1 to `TAG_COLORS`. */
  color: number;
};

const CLASSES = [
  "text-tag-1",
  "text-tag-2",
  "text-tag-3",
  "text-tag-4",
  "text-tag-5",
  "text-tag-6",
];

/** The class for the colour of a tag. */
export const tagClass = ({ color }: AccountTag) => CLASSES[color - 1];

/** From short to long. The last one is different for every account. */
const NAMES: readonly ((address: string) => string)[] = [
  (address) => address.slice(address.lastIndexOf("@") + 1).split(".")[0] ?? "",
  (address) => address.slice(0, Math.max(0, address.lastIndexOf("@"))),
  (address) => address,
];

/**
 * The tag of each account, by its ID. The name is the first part of the domain. Where that is not
 * unique, it is what is before the `@`, and where that is not unique either, the whole address.
 */
export function accountTags(
  accounts: readonly { id: number; email: string }[],
): ReadonlyMap<number, AccountTag> {
  const sorted = [...accounts].sort((a, b) => a.id - b.id);
  const lengths = sorted.map(() => 0);
  const name = (index: number) => NAMES[lengths[index] ?? 0]?.(sorted[index]?.email ?? "") ?? "";
  for (let longest = 1; longest < NAMES.length; longest++) {
    const names = sorted.map((_, index) => name(index).toLowerCase());
    names.forEach((own, index) => {
      const isUnique = own !== "" && names.indexOf(own) === names.lastIndexOf(own);
      // Another name that was unique so far can be the same as one that has just become longer.
      // Then only the longer one goes on, so that names change as little as possible.
      if (!isUnique && lengths[index] === longest - 1) {
        lengths[index] = longest;
      }
    });
  }
  return new Map(
    sorted.map(({ id }, index) => [id, { name: name(index), color: (index % TAG_COLORS) + 1 }]),
  );
}
