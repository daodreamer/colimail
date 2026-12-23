// The request to close a window for writing, which the page answers after saving.
import { listen } from "@tauri-apps/api/event";

/** Sent by `compose_window.rs` when the window should close. */
export const CLOSE_EVENT = "compose-close";

/** Calls `work` when the window should close, until the returned function is called. */
export function onClose(work: () => void): () => void {
  const unlisten = listen(CLOSE_EVENT, work);
  return () => {
    unlisten.then(
      (stop) => stop(),
      () => {},
    );
  };
}
