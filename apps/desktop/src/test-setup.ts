// Runs before every test file. Nothing moves in tests, so they need not wait for it, and they show
// that everything works without (rule U-5 in DESIGN.md section 15.2). `motion.test.ts` changes that.
import { vi } from "vitest";

// Some files run without a page.
if (typeof window !== "undefined") {
  const { matchMedia } = window;
  vi.stubGlobal("matchMedia", (query: string) => {
    const list = matchMedia.call(window, query);
    if (query.includes("prefers-reduced-motion")) {
      Object.defineProperty(list, "matches", { value: query.includes("reduce)") });
    }
    return list;
  });
}
