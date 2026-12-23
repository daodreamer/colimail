// A modal dialog for a short question.
import { useEffect, useId, useRef, type ReactNode } from "react";

/**
 * It is open as long as it is rendered. The children get a function that closes it, which calls
 * `onClose`, as Escape does.
 */
export function Dialog({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose: () => void;
  children: (close: () => void) => ReactNode;
}) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  useEffect(() => {
    if (!dialog.current?.open) {
      dialog.current?.showModal();
    }
  }, []);
  return (
    <dialog
      ref={dialog}
      aria-labelledby={titleId}
      className="on-card m-auto w-[26rem] max-w-[90vw] rounded-dialog border bg-background p-5.5 shadow-float backdrop:bg-shade"
      onClose={(event) => {
        // React also reports it for a dialog that was opened from this one.
        if (event.target === event.currentTarget) {
          onClose();
        }
      }}
    >
      <h2 id={titleId} className="mb-3 text-lg font-semibold">
        {title}
      </h2>
      {children(() => dialog.current?.close())}
    </dialog>
  );
}
