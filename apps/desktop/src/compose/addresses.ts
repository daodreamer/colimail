// Reading the addresses that somebody types or pastes into To, Cc and Bcc.

/** Somebody to send to. `address` is what was typed if it is not a valid address. */
export type Recipient = { name: string | null; address: string; isValid: boolean };

/** What separates addresses, with the forms that Chinese input methods produce. */
const SEPARATOR = /[,;，；、\r\n]/;
const OPEN = /[<＜〈《]/;
const CLOSE = /[>＞〉》]/;
const QUOTES: Record<string, string> = { '"': '"', "“": "”" };

/**
 * Splits text where one address ends, but not inside quotes or angle brackets. While somebody is
 * typing, the end of a quote may still come. Otherwise a quote without an end is just a character.
 */
function split(text: string, isTyping = false): string[] {
  const parts: string[] = [];
  let part = "";
  let quote: string | null = null;
  let inBrackets = false;
  const characters = [...text];
  characters.forEach((character, index) => {
    if (quote !== null) {
      if (character === quote && characters[index - 1] !== "\\") {
        quote = null;
      }
    } else if (QUOTES[character] !== undefined && part.trim() === "") {
      // Without its end, it is an ordinary character.
      const end = QUOTES[character];
      quote = characters.indexOf(end, index + 1) === -1 && !isTyping ? null : end;
    } else if (OPEN.test(character)) {
      inBrackets = true;
    } else if (CLOSE.test(character)) {
      inBrackets = false;
    } else if (SEPARATOR.test(character) && (!inBrackets || /[\r\n]/.test(character))) {
      inBrackets = false;
      parts.push(part);
      part = "";
      return;
    }
    part += character;
  });
  parts.push(part);
  return parts;
}

/** Whether somebody who typed this has finished an address. */
export function hasEnded(text: string): boolean {
  return split(text, true).length > 1;
}

/** Full-width letters and signs become ordinary ones. */
const normalize = (address: string) =>
  address
    .normalize("NFKC")
    .replace(/。/g, ".")
    .replace(/^mailto:/i, "")
    .trim();

const LOCAL = /^[a-z0-9!#$%&'*+/=?^_`{|}~-]+(\.[a-z0-9!#$%&'*+/=?^_`{|}~-]+)*$/i;
const LABEL = /^[\p{L}\p{N}]([\p{L}\p{N}\p{M}-]*[\p{L}\p{N}\p{M}])?$/u;

/**
 * Whether mail can be sent to an address. Domains may use any letters, but the part before the `@`
 * may not, because few servers support that.
 */
export function isValidAddress(address: string): boolean {
  const at = address.lastIndexOf("@");
  const local = address.slice(0, at);
  const labels = address.slice(at + 1).split(".");
  return (
    at > 0 &&
    address.length <= 254 &&
    local.length <= 64 &&
    LOCAL.test(local) &&
    labels.length >= 2 &&
    labels.every((label) => label.length <= 63 && LABEL.test(label)) &&
    !/^\d+$/.test(labels.at(-1) as string)
  );
}

function recipient(name: string, text: string): Recipient {
  const address = normalize(text);
  const plain = name
    .trim()
    .replace(/^["“'](.*)["”']$/s, "$1")
    .replace(/\\(["\\])/g, "$1")
    .trim();
  return {
    // Many programs repeat the address as the name.
    name: plain === "" || normalize(plain) === address ? null : plain,
    address,
    isValid: isValidAddress(address),
  };
}

function parseOne(text: string): Recipient[] {
  // `Name <address>`, also with nothing between two of them.
  const named = [...text.matchAll(/([^<＜〈《>＞〉》]*)[<＜〈《]([^>＞〉》]*)[>＞〉》]/g)];
  if (named.length > 0) {
    const matched = named.map((match) => match[0]).join("").length;
    if (matched === text.trim().length) {
      return named.map((match) => recipient(match[1] as string, match[2] as string));
    }
  }
  // Addresses with only spaces between them.
  const words = text.split(/[\s\u3000]+/).map(normalize);
  if (words.length > 1 && words.every(isValidAddress)) {
    return words.map((word) => recipient("", word));
  }
  // `Name address`, as copied from tables.
  const last = words.at(-1) as string;
  if (words.length > 1 && isValidAddress(last)) {
    return [recipient(text.trim().replace(/[\s\u3000]+\S+$/, ""), last)];
  }
  return [recipient("", text)];
}

/** All addresses in a text. What is not an address is returned too, as not valid. */
export function parseRecipients(text: string): Recipient[] {
  const parts = split(text).map((part) => part.trim());
  return parts.filter((part) => part !== "").flatMap(parseOne);
}

/** The text that `parseRecipients` turns into the same recipient, for changing it. */
export function formatRecipient({ name, address }: Recipient): string {
  if (name === null) {
    return address;
  }
  const isPlain = /^[\p{L}\p{N}\p{M} ._'-]*$/u.test(name);
  return `${isPlain ? name : `"${name.replace(/(["\\])/g, "\\$1")}"`} <${address}>`;
}

/** Adds recipients, without those that are already there. */
export function addRecipients(
  list: readonly Recipient[],
  added: readonly Recipient[],
): Recipient[] {
  const result = [...list];
  for (const item of added) {
    const key = item.address.toLowerCase();
    if (!result.some(({ address }) => address.toLowerCase() === key)) {
      result.push(item);
    }
  }
  return result;
}
