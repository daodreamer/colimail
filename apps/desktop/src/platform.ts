// Which system this runs on, for the few things that differ.
export type Platform = "windows" | "macos" | "linux";

/** Asked every time, not once when a module loads, so that tests can replace the answer. */
export function platform(): Platform {
  const { userAgent } = navigator;
  if (/Mac/.test(userAgent)) {
    return "macos";
  }
  return /Windows/.test(userAgent) ? "windows" : "linux";
}
