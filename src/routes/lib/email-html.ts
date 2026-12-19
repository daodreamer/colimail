/**
 * Isolation of untrusted email HTML.
 *
 * Email bodies are attacker-controlled. They are displayed in an iframe that must never be
 * able to reach the application window, because that window exposes the Tauri commands
 * (account credentials, sending mail, file access). Three independent layers enforce this:
 *
 * 1. EMAIL_FRAME_SANDBOX gives the iframe an opaque origin, so it cannot access the parent.
 * 2. A Content Security Policy only runs the script carrying a random per-document nonce.
 * 3. Elements that could run code or navigate the iframe away are removed from the markup.
 *
 * The frame and the application only communicate through the messages defined below.
 */

/**
 * Sandbox flags for the email iframe.
 *
 * Never add `allow-same-origin`: combined with `allow-scripts` it disables the isolation.
 */
export const EMAIL_FRAME_SANDBOX = "allow-scripts";

const FORBIDDEN_ELEMENTS =
  "script, iframe, frame, frameset, object, embed, applet, template, meta[http-equiv]";

const MAX_SANITIZE_PASSES = 5;

/** Runs inside the iframe: reports link clicks and the content height to the parent. */
const FRAME_SCRIPT = `
(function () {
  function send(message) {
    window.parent.postMessage(message, '*');
  }
  document.addEventListener('click', function (e) {
    var link = e.target && e.target.closest && e.target.closest('a, area');
    if (!link) return;
    e.preventDefault();
    e.stopPropagation();
    var href = link.href;
    send({ type: 'OPEN_LINK', url: String(href && href.baseVal !== undefined ? href.baseVal : href) });
  }, true);
  // The frame may not have been laid out yet when it loads, so wait until it has a size.
  // Report it once: content sized in vh would otherwise grow with every report.
  window.addEventListener('load', function () {
    var observer = new ResizeObserver(function () {
      var height = document.documentElement.scrollHeight;
      if (height === 0) return;
      observer.disconnect();
      send({ type: 'CONTENT_HEIGHT', height: height });
    });
    observer.observe(document.documentElement);
  });
})();
`;

export type EmailFrameMessage =
  | { type: "open-link"; url: string }
  | { type: "content-height"; height: number };

function createNonce(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** Parse without running scripts or loading resources, in the standards mode srcdoc uses. */
function parse(html: string): Document {
  return new DOMParser().parseFromString(`<!DOCTYPE html>${html}`, "text/html");
}

function removeForbiddenElements(doc: Document): void {
  // The iframe treats <noscript> content as text while DOMParser treats it as elements.
  // Unwrapping it makes both parsers agree on the result.
  doc.querySelectorAll("noscript").forEach((el) => el.replaceWith(...el.childNodes));
  doc.querySelectorAll(FORBIDDEN_ELEMENTS).forEach((el) => el.remove());
}

/**
 * Remove forbidden elements until serializing and parsing again changes nothing, so markup
 * that mutates when it is parsed a second time cannot bring a removed element back.
 */
function sanitize(html: string): Document {
  let current = html;
  for (let pass = 0; pass < MAX_SANITIZE_PASSES; pass++) {
    const doc = parse(current);
    removeForbiddenElements(doc);
    const next = doc.documentElement.outerHTML;
    if (next === current) return doc;
    current = next;
  }

  // Markup that never settles is malformed or hostile: show its text only.
  const fallback = parse("<pre></pre>");
  fallback.querySelector("pre")!.textContent = parse(current).body?.textContent ?? "";
  return fallback;
}

/** Build the `srcdoc` document that displays an email body. */
export function buildEmailDocument(html: string): string {
  const doc = sanitize(html);
  const nonce = createNonce();

  const policy = doc.createElement("meta");
  policy.setAttribute("http-equiv", "Content-Security-Policy");
  policy.setAttribute(
    "content",
    `script-src 'nonce-${nonce}'; object-src 'none'; frame-src 'none'; connect-src 'none'`
  );

  const script = doc.createElement("script");
  script.setAttribute("nonce", nonce);
  script.textContent = FRAME_SCRIPT;

  // The policy only covers what follows it, so it has to come first.
  doc.head.prepend(policy, script);

  return `<!DOCTYPE html>${doc.documentElement.outerHTML}`;
}

/** Validate a message received from the email iframe. Returns null if it must be ignored. */
export function parseEmailFrameMessage(
  event: Pick<MessageEvent, "data" | "source">,
  frameWindow: Window | null | undefined
): EmailFrameMessage | null {
  if (!frameWindow || event.source !== frameWindow) return null;

  const data = event.data;
  if (data?.type === "OPEN_LINK" && typeof data.url === "string") {
    return isExternalUrl(data.url) ? { type: "open-link", url: data.url } : null;
  }
  if (data?.type === "CONTENT_HEIGHT" && Number.isFinite(data.height) && data.height > 0) {
    return { type: "content-height", height: data.height };
  }
  return null;
}

/** Relative links resolve against the application itself, which must not be opened. */
function isExternalUrl(value: string): boolean {
  try {
    const url = new URL(value);
    return (
      (url.protocol === "http:" || url.protocol === "https:") &&
      url.origin !== window.location.origin
    );
  } catch {
    return false;
  }
}
