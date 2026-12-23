// Dialogs on their way out (DESIGN.md section 15.14). They are closed for everything but the eye, but
// the browser keeps the rest of the page from having the focus until they are gone. So the first key
// that is pressed ends that, and then goes to where the focus is again.
import { flushSync } from "react-dom";

const leaving = new Set<() => void>();

function onKeyDown(event: KeyboardEvent): void {
  // A key that is still held was meant for the dialog.
  if (event.repeat) {
    event.stopImmediatePropagation();
    event.preventDefault();
    return;
  }
  // What the key does has to see that the dialog is closed.
  flushSync(() => {
    for (const finish of [...leaving]) {
      finish();
    }
  });
  const target = document.activeElement ?? document.body;
  if (event.composedPath().includes(target)) {
    return;
  }
  event.stopImmediatePropagation();
  if (!target.dispatchEvent(new KeyboardEvent(event.type, event))) {
    event.preventDefault();
  }
}

/** Calls `finish` when a key is pressed, unless the returned function is called before. */
export function finishOnKey(finish: () => void): () => void {
  leaving.add(finish);
  // Before anybody else. Adding it again does nothing.
  window.addEventListener("keydown", onKeyDown, true);
  return () => {
    leaving.delete(finish);
    if (leaving.size === 0) {
      window.removeEventListener("keydown", onKeyDown, true);
    }
  };
}
