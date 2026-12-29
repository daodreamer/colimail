// Moves the source maps out of `dist`, so that they do not go into the program. They are needed to
// read the positions in logs.
import { cpSync, globSync, mkdirSync, renameSync, rmSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";

const desktop = fileURLToPath(new URL("..", import.meta.url));
const dist = join(desktop, "dist");
const kept = join(desktop, "../../target/frontend");

rmSync(kept, { recursive: true, force: true });
mkdirSync(join(kept, "maps"), { recursive: true });
const maps = globSync("**/*.map", { cwd: dist });
if (maps.length === 0) {
  throw new Error("the build has no source maps");
}
for (const map of maps) {
  renameSync(join(dist, map), join(kept, "maps", basename(map)));
}
cpSync(dist, join(kept, "dist"), { recursive: true });
console.log(`Kept ${maps.length} source maps in target/frontend.`);
