// Writes the `latest.json` that tells installed applications about a release (DESIGN.md section 12).
// v1 reads the same file, so its format and the names of the platforms must stay.
//
// update-manifest.mjs <directory with the files of the release> <version> <address of the files> <notes>
//
// `<notes>` is a file. v1 shows its text in a plain dialog, so it should be short.
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

/**
 * Which file is for which platform. An application asks for its system, its processor and how it was
 * installed. v1 only asks for the system and the processor, so on Windows it gets the MSI, which is
 * what its users were told to install.
 */
const PLATFORMS = [
  [/_x64_en-US\.msi$/, ["windows-x86_64-msi", "windows-x86_64"]],
  [/_x64-setup\.exe$/, ["windows-x86_64-nsis"]],
  [/_aarch64\.app\.tar\.gz$/, ["darwin-aarch64-app", "darwin-aarch64"]],
  [/_amd64\.AppImage$/, ["linux-x86_64-appimage", "linux-x86_64"]],
  [/_amd64\.deb$/, ["linux-x86_64-deb"]],
  [/\.x86_64\.rpm$/, ["linux-x86_64-rpm"]],
];

/** What the signature says about its file. The text is covered by the signature as well. */
function signedVersion(signature) {
  const comment = Buffer.from(signature, "base64").toString("utf8").split("\n")[2] ?? "";
  return comment.match(/\tversion:([^\t\r]+)/)?.[1];
}

/** `address` is that of the directory with the files. */
export function manifest(directory, version, address, notes, date = new Date()) {
  const files = readdirSync(directory);
  const platforms = {};
  for (const [pattern, names] of PLATFORMS) {
    const matching = files.filter((file) => pattern.test(file));
    if (matching.length !== 1) {
      throw new Error(`there are ${matching.length} files for ${names[0]} instead of one`);
    }
    const [file] = matching;
    // The one of macOS has no version in its name.
    if (!file.endsWith(".app.tar.gz") && !file.includes(version)) {
      throw new Error(`${file} is not from version ${version}`);
    }
    const signed = join(directory, `${file}.sig`);
    if (!existsSync(signed)) {
      throw new Error(`${file} has no signature`);
    }
    const signature = readFileSync(signed, "utf8").trim();
    if (signedVersion(signature) !== version) {
      throw new Error(`${file} was not signed for version ${version}`);
    }
    for (const name of names) {
      platforms[name] = { signature, url: `${address}/${encodeURIComponent(file)}` };
    }
  }
  return { version, notes, pub_date: date.toISOString(), platforms };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [directory, version, address, notes] = process.argv.slice(2);
  if (!notes) {
    throw new Error("usage: update-manifest.mjs <directory> <version> <address> <notes>");
  }
  const text = readFileSync(notes, "utf8").trim();
  const content = manifest(directory, version, address, text);
  writeFileSync(join(directory, "latest.json"), `${JSON.stringify(content, null, 2)}\n`);
  console.log(`Wrote latest.json for ${Object.keys(content.platforms).length} platforms.`);
}
