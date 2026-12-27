import { platform } from "./platform";

/**
 * Keeps the frame of the focus away from whoever uses the mouse, as the browser on Windows does by itself.
 *
 * On macOS, a click on a button does not give it the focus but the pane around it, and what gets the
 * focus from a script always shows it. So the whole sidebar had a frame once the settings were closed.
 * While the mouse was used last, the page is marked, and `styles.css` leaves the frame out.
 *
 * The other systems are left alone.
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
