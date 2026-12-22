// Which links a message can have.

const SCHEMES = ["http:", "https:", "mailto:"];

/** The address of a link that is safe to send, or `null`. Relative ones lead nowhere in a message. */
export function safeLink(address: string): string | null {
  try {
    const url = new URL(address.trim());
    const isComplete = url.protocol === "mailto:" ? url.pathname !== "" : url.hostname !== "";
    // As the user or the page wrote it, because `href` would encode other letters.
    return SCHEMES.includes(url.protocol) && isComplete
      ? address.trim().replace(/[\t\r\n]/g, "")
      : null;
  } catch {
    return null;
  }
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
