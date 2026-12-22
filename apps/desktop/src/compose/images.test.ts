import { expect, test } from "vitest";

import {
  dataPicture,
  MAX_PICTURE_BYTES,
  MAX_TOTAL_BYTES,
  pictureId,
  pictureProblem,
} from "./images";

test("pictures are limited one by one and together", () => {
  const png = (size: number) => ({ type: "image/png", size });
  expect(pictureProblem(png(MAX_PICTURE_BYTES), 0)).toBeNull();
  expect(pictureProblem(png(MAX_PICTURE_BYTES + 1), 0)).toBe("picture_too_large");
  expect(pictureProblem(png(10), MAX_TOTAL_BYTES - 10)).toBeNull();
  expect(pictureProblem(png(11), MAX_TOTAL_BYTES - 10)).toBe("pictures_too_large");
  expect(pictureProblem({ type: "image/svg+xml", size: 1 }, 0)).toBe("not_a_picture");
  expect(pictureProblem({ type: "", size: 1 }, 0)).toBe("not_a_picture");
});

test("only addresses that Rust gave out are IDs", () => {
  const id = "0123456789abcdef0123456789abcdef";
  expect(pictureId(`cid:${id}`)).toBe(id);
  for (const bad of [null, id, "cid:", "cid:../x", `cid:${id}/x`, "https://example.com/x"]) {
    expect(pictureId(bad)).toBeNull();
  }
});

test("data addresses become files", async () => {
  const file = dataPicture("data:image/png;base64,iVBORw0KGgo=");
  expect(file?.type).toBe("image/png");
  expect([...new Uint8Array(await (file as File).arrayBuffer())].slice(0, 4)).toEqual([
    0x89, 0x50, 0x4e, 0x47,
  ]);
  expect(dataPicture("data:text/html;base64,eA==")).toBeNull();
  expect(dataPicture("data:image/png;base64,!")).toBeNull();
});
