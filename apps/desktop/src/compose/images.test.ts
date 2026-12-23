import { expect, test } from "vitest";

import { dataPicture, MAX_PICTURE_BYTES, pictureId, pictureProblem } from "./images";

test("only common pictures of a sensible size are taken", () => {
  const png = (size: number) => ({ type: "image/png", size });
  expect(pictureProblem(png(MAX_PICTURE_BYTES))).toBeNull();
  expect(pictureProblem(png(MAX_PICTURE_BYTES + 1))).toBe("picture_too_large");
  expect(pictureProblem({ type: "image/svg+xml", size: 1 })).toBe("not_a_picture");
  expect(pictureProblem({ type: "", size: 1 })).toBe("not_a_picture");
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
