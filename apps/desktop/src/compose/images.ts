// Pictures in the text of a message. Rust keeps them (`compose.rs` in the engine); the text only
// has their ID.
import { convertFileSrc } from "@tauri-apps/api/core";

/** Rust checks the same limit. */
export const MAX_PICTURE_BYTES = 10 * 1024 * 1024;
/**
 * All pictures in one message. Gmail and Outlook take messages of about 25 MB, and sending makes
 * pictures a third larger.
 */
export const MAX_TOTAL_BYTES = 18 * 1024 * 1024;
/** Wider pictures, such as photos, are shown at this width, which fits into most mail programs. */
export const MAX_WIDTH = 640;

export const PICTURE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];

export type PictureProblem = "not_a_picture" | "picture_too_large" | "pictures_too_large";

/** Why a file cannot be put into a message that already has `used` bytes of pictures. */
export function pictureProblem(
  file: { type: string; size: number },
  used: number,
): PictureProblem | null {
  if (!PICTURE_TYPES.includes(file.type)) {
    return "not_a_picture";
  }
  if (file.size > MAX_PICTURE_BYTES) {
    return "picture_too_large";
  }
  return used + file.size > MAX_TOTAL_BYTES ? "pictures_too_large" : null;
}

/** Where the editor shows a picture from. Only works in this application. */
export function pictureAddress(id: string): string {
  return convertFileSrc(id, "draft");
}

/** The ID in the `src` of a picture in the text of a message. */
export function pictureId(src: string | null): string | null {
  return /^cid:([0-9a-f]{32})$/.exec(src ?? "")?.[1] ?? null;
}

/** The width to show a picture at, or `null` if it cannot be decoded. */
export async function pictureWidth(file: Blob): Promise<number | null> {
  try {
    const picture = await createImageBitmap(file);
    const width = Math.min(picture.width, MAX_WIDTH);
    picture.close();
    return width;
  } catch {
    return null;
  }
}

/** The bytes of a `data:` address of a picture, or `null` if it is something else. */
export function dataPicture(src: string): File | null {
  const match = /^data:(image\/[a-z+.-]+);base64,([a-z0-9+/=\s]+)$/i.exec(src);
  if (!match) {
    return null;
  }
  try {
    const bytes = Uint8Array.from(atob(match[2] as string), (letter) => letter.charCodeAt(0));
    return new File([bytes], "", { type: (match[1] as string).toLowerCase() });
  } catch {
    return null;
  }
}
