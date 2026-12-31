// Shows what the user has clicked in a notification.
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef } from "react";

import { actionTakeTarget, queryFolders, queryPreferences, queryPromotionReason } from "./api";
import type { Place } from "./folders";

/** Sent when something was clicked. A window that was opened for it has to ask by itself. */
export const OPEN_EVENT = "open-mail";

/** Whether a message was sorted out of the inbox after the notification. */
async function isApart(messageId: number): Promise<boolean> {
  const [{ sortPromotions }, reason] = await Promise.all([
    queryPreferences(),
    queryPromotionReason(messageId),
  ]);
  return sortPromotions && reason !== null;
}

/** Calls `show` with the place to open and, if there is one, the message to choose. */
export function useMailTarget(show: (place: Place, messageId: number | null) => void): void {
  const latest = useRef(show);
  latest.current = show;
  useEffect(() => {
    const take = async () => {
      const target = await actionTakeTarget();
      if (target === null) {
        return;
      }
      if (target.accountId === null) {
        latest.current({ kind: "inboxes" }, null);
        return;
      }
      const { messageId } = target;
      if (messageId !== null && (await isApart(messageId))) {
        latest.current({ kind: "promotions" }, messageId);
        return;
      }
      const folders = await queryFolders(target.accountId);
      const folder = folders.find(({ role }) => role === "inbox");
      if (folder) {
        latest.current({ kind: "folder", folder }, messageId);
      }
    };
    // Without the message, the window is still useful.
    const tryToTake = () => void take().catch(() => {});
    tryToTake();
    const unlisten = listen(OPEN_EVENT, tryToTake);
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    return () => {
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, []);
}
