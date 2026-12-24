// The colours that text in a message can have. These are what recipients get, on white. On the screen,
// `styles.css` has a variable for each of them, which is a lighter one in the dark theme.
//
// This is the only source with fixed colours, because it is about messages and not about the
// interface (`style-rules.test.ts`).

export const INKS = {
  gray: "#566167",
  red: "#c5221f",
  orange: "#a34400",
  gold: "#7d5a00",
  green: "#1a6e2e",
  teal: "#0b6e80",
  blue: "#1a5fb4",
  purple: "#7b3fa0",
  pink: "#b0256b",
} as const;

export const MARKERS = {
  yellow: "#fff2a8",
  green: "#d3f2c8",
  teal: "#c9f0f2",
  blue: "#d6e6ff",
  pink: "#ffd9e6",
} as const;

export type Ink = keyof typeof INKS;
export type Marker = keyof typeof MARKERS;

/** The name of a colour as a style has it, which browsers write in another way than it was given. */
export function colorName<Name extends string>(
  colors: Record<Name, string>,
  value: string,
): Name | null {
  const parts = /^rgb\((\d+), ?(\d+), ?(\d+)\)$/.exec(value);
  const hex = parts
    ? `#${parts
        .slice(1)
        .map((part) => Number(part).toString(16).padStart(2, "0"))
        .join("")}`
    : value.toLowerCase();
  return (Object.keys(colors) as Name[]).find((name) => colors[name] === hex) ?? null;
}
