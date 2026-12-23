// Copies the installers that `tauri build` has made on this system, with their signatures, into one
// directory, under the names that they have in a release. Also keeps the frontend with its source
// maps, which are needed to read the logs of this version.
//
// collect-release.mjs <directory>
import { execFileSync } from "node:child_process";
import { copyFileSync, globSync, mkdirSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const SYSTEMS = {
  win32: ["windows", ["nsis/*-setup.exe", "msi/*.msi"]],
  darwin: ["macos", ["macos/*.app.tar.gz"]],
  linux: ["linux", ["appimage/*.AppImage", "deb/*.deb", "rpm/*.rpm"]],
};

const [directory] = process.argv.slice(2);
if (!directory) {
  throw new Error("usage: collect-release.mjs <directory>");
}
const [system, installers] = SYSTEMS[process.platform];
const target = fileURLToPath(new URL("../../../target", import.meta.url));
const bundles = join(target, "release/bundle");
const release = resolve(directory);
mkdirSync(release, { recursive: true });

function copy(pattern) {
  const [file, ...others] = globSync(pattern, { cwd: bundles });
  if (!file || others.length > 0) {
    throw new Error(`expected one file for ${pattern}, found ${file ? others.length + 1 : 0}`);
  }
  // The updater looks for the processor in the name, which only this one does not have.
  const name = basename(file).replace(/^Colimail\.app/, "Colimail_aarch64.app");
  copyFileSync(join(bundles, file), join(release, name));
  console.log(name);
}

for (const pattern of installers) {
  copy(pattern);
  copy(`${pattern}.sig`);
}
if (system === "macos") {
  // Only for the first installation, so it has no signature for the updater.
  copy("dmg/*.dmg");
}
execFileSync("tar", ["-czf", `frontend-${system}.tar.gz`, "-C", target, "frontend"], {
  cwd: release,
  stdio: "inherit",
});
