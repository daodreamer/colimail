// Windows for writing send the user here to write a signature.
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";

import { actionTakeSignatureRequest } from "./api";

/** Rust sends it when {@link actionTakeSignatureRequest} has something. */
export const SIGNATURE_EVENT = "edit-signature";

/**
 * Calls `open` with what `take` returns, unless that is `null`, after this event. A window that was
 * just opened for this asks by itself.
 */
export function useRequest<T>(
  event: string,
  take: () => Promise<T | null>,
  open: (wanted: T) => void,
): void {
  const latest = useRef({ take, open });
  latest.current = { take, open };
  useEffect(() => {
    const ask = () =>
      void latest.current.take().then(
        (wanted) => {
          if (wanted !== null) {
            latest.current.open(wanted);
          }
        },
        // The user can press the button once more.
        () => {},
      );
    const unlisten = listen(event, ask);
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    ask();
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, [event]);
}

/** Calls `open` with the account. */
export function useSignatureRequest(open: (accountId: number) => void): void {
  useRequest(SIGNATURE_EVENT, actionTakeSignatureRequest, open);
}
