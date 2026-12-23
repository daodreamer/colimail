// Reports errors of the page to the log. Messages of errors can quote anything, so only the kind of
// the error and its places in the scripts are reported.
import { actionReportPageError, errorCode } from "./api";

/** An error that comes again and again says nothing new. */
const MOST = 20;
let count = 0;

/** Where in the scripts of this application an error happened, the innermost place first. */
export function placesOf(error: Error, origin: string): string[] {
  let stack = error.stack ?? "";
  // It starts with the message in some browsers.
  const start = `${error.name}: ${error.message}`;
  if (stack.startsWith(start)) {
    stack = stack.slice(start.length);
  }
  const places: string[] = [];
  for (const line of stack.split("\n")) {
    const at = line.lastIndexOf(`${origin}/`);
    const place = at < 0 ? null : /\/([\w.-]+\.js:\d+:\d+)\)?\s*$/.exec(line.slice(at));
    if (place?.[1]) {
      places.push(place[1]);
    }
  }
  return places;
}

export function reportPageError(error: unknown, isFatal: boolean): void {
  if (count >= MOST) {
    return;
  }
  count += 1;
  const isError = error instanceof Error;
  const code = errorCode(error);
  actionReportPageError({
    name: isError ? error.name : "other",
    code: code === "unknown" ? null : code,
    places: isError ? placesOf(error, location.origin) : [],
    isFatal,
    // Then there is nowhere to report it to.
  }).catch(() => {});
}

/** Reports what nobody handles, from now on. */
export function reportPageErrors(): void {
  window.addEventListener("error", ({ error }) => {
    // Without one, it is a warning of the browser.
    if (error) {
      reportPageError(error, false);
    }
  });
  window.addEventListener("unhandledrejection", ({ reason }) => reportPageError(reason, false));
}
