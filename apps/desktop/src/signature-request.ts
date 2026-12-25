// Windows for writing send the user here to write a signature.
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";

import { actionTakeSignatureRequest } from "./api";

/** Rust sends it when {@link actionTakeSignatureRequest} has something. */
export const SIGNATURE_EVENT = "edit-signature";

/** Calls `open` with the account. A window that was just opened for this asks by itself. */
export function useSignatureRequest(open: (accountId: number) => void): void {
  const latest = useRef(open);
  latest.current = open;
  useEffect(() => {
    const take = () =>
      void actionTakeSignatureRequest().then(
        (accountId) => {
          if (accountId !== null) {
            latest.current(accountId);
          }
        },
        // The user can press the button once more.
        () => {},
      );
    const unlisten = listen(SIGNATURE_EVENT, take);
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    take();
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, []);
}
