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

type Rgb = readonly [number, number, number];

let canvas: CanvasRenderingContext2D | null | undefined;

/** Returns `null` for what cannot be seen or is not known. */
function parse(value: string): Rgb | null {
  const parts = /^rgba?\(([\d.]+)[, ]+([\d.]+)[, ]+([\d.]+)(?:[,/ ]+([\d.]+)(%?))?\)$/.exec(value);
  if (parts) {
    const alpha = parts[4] === undefined ? 1 : Number(parts[4]) / (parts[5] ? 100 : 1);
    return alpha < 0.3 ? null : [Number(parts[1]), Number(parts[2]), Number(parts[3])];
  }
  const hex = /^#([0-9a-f]{2})([0-9a-f]{2})([0-9a-f]{2})$/i.exec(value);
  if (hex) {
    return [1, 2, 3].map((part) => Number.parseInt(hex[part] as string, 16)) as unknown as Rgb;
  }
  // Names and the like. A canvas knows all of them.
  canvas ??= document.createElement("canvas").getContext("2d");
  if (!canvas || value === "" || value === "transparent") {
    return null;
  }
  canvas.fillStyle = "transparent";
  canvas.fillStyle = value;
  const known = String(canvas.fillStyle);
  return known === value ? null : parse(known);
}

/** Lightness, colourfulness and hue (in degrees) as people see them, in the space called OKLCH. */
function look([red, green, blue]: Rgb): { light: number; chroma: number; hue: number } {
  const [r = 0, g = 0, b = 0] = [red, green, blue].map((part) => {
    const share = part / 255;
    return share <= 0.04045 ? share / 12.92 : ((share + 0.055) / 1.055) ** 2.4;
  });
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  const x = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
  const y = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
  return {
    light: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    chroma: Math.hypot(x, y),
    hue: (Math.atan2(y, x) * 180) / Math.PI,
  };
}

function nearest<Name extends string>(
  colors: Partial<Record<Name, string>>,
  hue: number,
): Name | null {
  let best: { name: Name; distance: number } | null = null;
  for (const [name, value] of Object.entries(colors) as [Name, string][]) {
    const rgb = parse(value);
    const difference = Math.abs((rgb ? look(rgb).hue : 0) - hue) % 360;
    const distance = Math.min(difference, 360 - difference);
    if (best === null || distance < best.distance) {
      best = { name, distance };
    }
  }
  return best?.name ?? null;
}

const exact = <Name extends string>(colors: Record<Name, string>, rgb: Rgb): Name | null =>
  (Object.keys(colors) as Name[]).find((name) => parse(colors[name])?.join() === rgb.join()) ?? null;

/**
 * The colour of text in a style, as one of ours: the same, or else the one with the closest hue, so that
 * red stays red and can be read in both themes. `null` is the usual colour, also for black and white.
 */
export function inkOf(value: string): Ink | null {
  const rgb = parse(value);
  if (rgb === null) {
    return null;
  }
  const { light, chroma, hue } = look(rgb);
  const { gray: _, ...colors } = INKS;
  const known = exact(INKS, rgb);
  if (known !== null) {
    return known;
  }
  // Many pages have text that is almost black or gray, with a touch of blue.
  if (chroma < 0.06) {
    return light > 0.42 && light < 0.8 ? "gray" : null;
  }
  return nearest<Ink>(colors, hue);
}

/** The same for what is behind text. White, gray and dark areas are parts of a page and not marked. */
export function markerOf(value: string): Marker | null {
  const rgb = parse(value);
  if (rgb === null) {
    return null;
  }
  const { light, chroma, hue } = look(rgb);
  const known = exact(MARKERS, rgb);
  return known ?? (chroma < 0.02 || light < 0.6 ? null : nearest<Marker>(MARKERS, hue));
}
