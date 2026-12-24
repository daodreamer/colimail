// The sizes of text in messages, in pixels. This is also for the settings, which do not need the editor.

/** Offered in the list. Any other number can be typed. */
export const SIZES = [10, 11, 12, 13, 14, 16, 18, 20, 22, 24, 28, 32, 36, 48, 72] as const;
/** Rust has the same limits (`fonts.rs`). */
export const isSize = (size: number) => Number.isInteger(size) && size >= 6 && size <= 96;

/** The next size in the list, for the keys. */
export function stepSize(size: number, step: 1 | -1): number {
  const sizes = step === 1 ? SIZES : [...SIZES].reverse();
  return sizes.find((other) => (step === 1 ? other > size : other < size)) ?? size;
}
