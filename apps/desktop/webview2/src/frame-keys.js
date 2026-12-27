// Runs in the frames of messages, in a world of its own: what is in the message cannot see it, and it
// changes nothing there (DESIGN.md section 7, D-141). `keys.rs` calls it once for every page.
(binding, origin, keys) => {
  if (location.origin !== origin || globalThis.isListening) {
    return;
  }
  globalThis.isListening = true;
  const tell = globalThis[binding];
  addEventListener(
    "keydown",
    (event) => {
      if (!event.isTrusted || event.isComposing || event.altKey || event.metaKey) {
        return;
      }
      const index = keys.findIndex(({ key, command = false }) =>
        command ? event.ctrlKey && event.key.toLowerCase() === key : !event.ctrlKey && event.key === key,
      );
      if (index !== -1) {
        // The browser has something else for some of them, such as its own search.
        event.preventDefault();
        // Not what was typed, only which key of the list it was.
        tell(JSON.stringify([index, event.shiftKey, event.repeat]));
      }
    },
    true,
  );
  // Until now, a key would be lost here.
  tell(JSON.stringify(location.pathname));
};
