import { fileURLToPath } from "node:url";

import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  // The same alias as in tsconfig.json, which shadcn/ui components expect.
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  // Keep Rust errors visible when running under `tauri dev`.
  clearScreen: false,
  server: {
    // v1 uses 1420. The port must match `devUrl` in tauri.conf.json.
    port: 1430,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
  // Compose windows have a page of their own.
  build: {
    rolldownOptions: { input: ["index.html", "compose.html"] },
    // The CSP does not allow `data:` addresses, which small files would become.
    assetsInlineLimit: 0,
  },
  test: {
    environment: "happy-dom",
    // Frames show messages, which only the application serves.
    environmentOptions: { happyDOM: { settings: { disableIframePageLoading: true } } },
    setupFiles: ["src/test-setup.ts"],
    restoreMocks: true,
  },
});
