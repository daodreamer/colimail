// Which links a message can have.

const SCHEMES = ["http:", "https:", "mailto:"];
/** The protocols of the application. On Windows they are hosts instead, such as `mail.localhost`. */
const PROTOCOLS = ["mail", "draft", "tauri", "ipc"];

function parse(address: string): URL | null {
  try {
    return new URL(address);
  } catch {
    return null;
  }
}

/** Which protocol of the application an address belongs to, on any system. */
function protocolOf({ protocol, hostname, port }: URL): string | undefined {
  const isWeb = protocol === "http:" || protocol === "https:";
  // With a port, it is a server of somebody who develops something.
  const name = !isWeb
    ? protocol.slice(0, -1)
    : port === ""
      ? /^(.*)\.localhost\.*$/.exec(hostname)?.[1]
      : undefined;
  return PROTOCOLS.find((protocol) => protocol === name);
}

/**
 * The real address of a link that was copied out of a message, where the browser only knows an
 * internal one. `null` if it cannot be opened. Other links stay as they are. Rust has the same
 * rules and tests.
 */
export function realLink(address: string): string | null {
  const url = parse(address.trim());
  const protocol = url && protocolOf(url);
  if (!url || !protocol) {
    return address.trim();
  }
  if (protocol !== "mail" || url.pathname !== "/link") {
    return null;
  }
  let real: URL | null;
  try {
    // A percent sign without a number stays one.
    const query = url.search.slice(1).replace(/%(?![0-9a-f]{2})/gi, "%25");
    real = parse(decodeURIComponent(query).trim());
  } catch {
    return null;
  }
  // Its own addresses can never be opened from a message.
  const isOwn = (host: string) => host === "" || /\.localhost\.*$/.test(host);
  return real && (real.protocol === "mailto:" || (SCHEMES.includes(real.protocol) && !isOwn(real.hostname)))
    ? real.href
    : null;
}

/**
 * The address of a link that is safe to send, or `null`. Relative ones are not, and internal
 * ones are resolved.
 */
export function safeLink(address: string): string | null {
  const real = realLink(address);
  const url = real === null ? null : parse(real);
  if (real === null || !url) {
    return null;
  }
  const isComplete = url.protocol === "mailto:" ? url.pathname !== "" : url.hostname !== "";
  // As the user or the page wrote it, because `href` would encode other letters.
  return SCHEMES.includes(url.protocol) && isComplete ? real.replace(/[\t\r\n]/g, "") : null;
}

/** A pasted text, which can be the internal address of a link on some systems. */
export function realText(text: string): string {
  const address = text.trim();
  const real = /\s/.test(address) ? null : realLink(address);
  return real === null || real === address ? text : real;
}

/** The link that somebody means who types an address without `https://` or `mailto:`. */
export function typedLink(text: string): string | null {
  const typed = text.trim();
  if (typed === "" || /\s/.test(typed)) {
    return null;
  }
  const hasScheme = /^[a-z][a-z0-9+.-]*:(?!\d)/i.test(typed);
  if (hasScheme) {
    return safeLink(typed);
  }
  if (/^[^@/]+@[^@/]+\.[^@/]+$/.test(typed)) {
    return safeLink(`mailto:${typed}`);
  }
  return /^(localhost|[^/?#]+\.[^/?#]+)/i.test(typed) ? safeLink(`https://${typed}`) : null;
}
