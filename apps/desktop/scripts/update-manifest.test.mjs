// @vitest-environment node
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { afterEach, beforeEach, expect, test } from "vitest";

import { manifest } from "./update-manifest.mjs";

const VERSION = "2.0.0";
const FILES = [
  "Colimail_2.0.0_x64_en-US.msi",
  "Colimail_2.0.0_x64-setup.exe",
  "Colimail_aarch64.app.tar.gz",
  "Colimail_2.0.0_amd64.AppImage",
  "Colimail_2.0.0_amd64.deb",
  "Colimail-2.0.0-1.x86_64.rpm",
];

let directory = "";

function sign(file, version = VERSION) {
  const text = `untrusted comment: x\nRU\ntrusted comment: timestamp:1\tfile:${file}\tversion:${version}\nxx\n`;
  writeFileSync(join(directory, `${file}.sig`), Buffer.from(text).toString("base64"));
}

beforeEach(() => {
  directory = mkdtempSync(join(tmpdir(), "colimail-manifest-"));
  for (const file of [...FILES, "Colimail_2.0.0_aarch64.dmg"]) {
    writeFileSync(join(directory, file), file);
    sign(file);
  }
});

afterEach(() => rmSync(directory, { recursive: true }));

const make = () => manifest(directory, VERSION, "https://example.com/v2.0.0", "Notes", new Date(0));

test("every platform that v1.0.2 asks for has its file", () => {
  const { platforms, ...others } = make();
  expect(others).toEqual({ version: VERSION, notes: "Notes", pub_date: "1970-01-01T00:00:00.000Z" });
  // The `latest.json` of v1.0.2 has exactly these.
  expect(Object.keys(platforms).sort()).toEqual([
    "darwin-aarch64",
    "darwin-aarch64-app",
    "linux-x86_64",
    "linux-x86_64-appimage",
    "linux-x86_64-deb",
    "linux-x86_64-rpm",
    "windows-x86_64",
    "windows-x86_64-msi",
    "windows-x86_64-nsis",
  ]);
  const address = (name) => platforms[name].url.slice("https://example.com/v2.0.0/".length);
  expect(address("windows-x86_64")).toBe("Colimail_2.0.0_x64_en-US.msi");
  expect(address("windows-x86_64-nsis")).toBe("Colimail_2.0.0_x64-setup.exe");
  expect(address("linux-x86_64")).toBe("Colimail_2.0.0_amd64.AppImage");
});

test("a release that is not complete gets no manifest", () => {
  rmSync(join(directory, "Colimail_2.0.0_amd64.deb"));
  expect(make).toThrow("there are 0 files for linux-x86_64-deb");
});

test("files without a signature for this version are refused", () => {
  const file = "Colimail_2.0.0_amd64.deb";
  sign(file, "1.0.2");
  expect(make).toThrow(`${file} was not signed for version 2.0.0`);
  rmSync(join(directory, `${file}.sig`));
  expect(make).toThrow(`${file} has no signature`);
});
