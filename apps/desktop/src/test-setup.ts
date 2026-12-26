// Runs before every test file. Nothing moves in tests, so they need not wait for it, and they show
// that everything works without (rule U-5 in DESIGN.md section 15.2). `motion.test.ts` changes that.
import { afterEach, beforeEach } from "vitest";

// Some files run without a page.
if (typeof window !== "undefined") {
  const { matchMedia } = window;
  // Not a stub of Vitest, which a test that cleans up after itself would take away for the next one.
  window.matchMedia = (query: string) => {
    const list = matchMedia.call(window, query);
    if (query.includes("prefers-reduced-motion")) {
      Object.defineProperty(list, "matches", { value: query.includes("reduce)") });
    }
    return list;
  };

  // Nobody can end a test that takes too long. It goes on in the page of the next one, where it would
  // press keys and buttons. So what it waits for never comes once it is over.
  const { configure, getConfig } = await import("@testing-library/react");
  const { asyncWrapper } = getConfig();
  let current = 0;
  beforeEach(() => void current++);
  afterEach(() => void current++);
  configure({
    asyncWrapper: async (work) => {
      const own = current;
      try {
        return await asyncWrapper(work);
      } finally {
        if (own !== current) {
          await new Promise(() => {});
        }
      }
    },
  });
}
