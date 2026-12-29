import { platform } from "./platform";

/**
 * Hides the focus ring while the mouse is used, as browsers on Windows do. On macOS, a click on
 * a button focuses the pane around it, and focus from a script always shows the ring. The page
 * is marked while the mouse was used last, and `styles.css` hides the ring.
 */
export function hidePointerFocus(): () => void {
  if (platform() !== "macos") {
    return () => {};
  }
  const { dataset } = document.documentElement;
  const onPointer = () => {
    dataset.pointer = "";
  };
  const onKey = (event: KeyboardEvent) => {
    // A shortcut does not say that the user moves around with the keyboard.
    if (!event.metaKey && !event.ctrlKey && !event.altKey) {
      delete dataset.pointer;
    }
  };
  // Before anything else that they do can move the focus.
  window.addEventListener("pointerdown", onPointer, true);
  window.addEventListener("keydown", onKey, true);
  return () => {
    window.removeEventListener("pointerdown", onPointer, true);
    window.removeEventListener("keydown", onKey, true);
    delete dataset.pointer;
  };
}
