// Saves the message if an error makes the window unusable.
import { actionCloseComposition } from "@/api";
import type { Recovery } from "@/components/error-boundary";

import { onClose } from "./closing";

/** What was taken out of the window in time. */
export type Rescue = {
  /** Returns whether everything is saved. Can be called again. */
  save: () => Promise<boolean>;
  /** Waits until files that were being added are complete, or have failed. */
  settled: () => Promise<void>;
};

let rescue: (() => Rescue) | null = null;

/** Sets how to take the message out of the window. */
export function setRescue(work: () => Rescue): void {
  rescue = work;
}

export const composeRecovery: Recovery = {
  // Without a message, nothing can be lost.
  rescue: () => rescue?.() ?? null,
  onClose,
  close: actionCloseComposition,
};
