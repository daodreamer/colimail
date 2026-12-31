// Runs in the frames of messages, in the same world as `frame-keys.js`. It marks text without
// changing the page, so copying, printing and the layout stay as they are.
(world, origin) => {
  // What has this as its ID in a message is not a property of its own.
  if (location.origin !== origin || Object.hasOwn(globalThis, world)) {
    return;
  }
  // As in the search index. What comes after that is not found either.
  const MAX_LENGTH = 1_000_000;
  // The styles of a message could hide the words if they knew the name.
  const name = `m${crypto.getRandomValues(new Uint32Array(4)).join("-")}`;
  let nodes = [];
  let hasStyle = false;
  globalThis[world] = {
    /** The texts of the page, in order. */
    texts: () => {
      nodes = [];
      const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
      let length = 0;
      while (length < MAX_LENGTH && walker.nextNode()) {
        const node = walker.currentNode;
        if (!/^(style|title|script)$/i.test(node.parentNode.nodeName) && node.data.trim() !== "") {
          nodes.push(node);
          length += node.length;
        }
      }
      return nodes.map((node) => node.data);
    },
    /** Marks these places, each `[text, from, to]`, and nothing else. */
    mark: (places) => {
      CSS.highlights.delete(name);
      if (places.length === 0) {
        return;
      }
      if (!hasStyle) {
        hasStyle = true;
        const style = new CSSStyleSheet();
        // Messages are always light, but their letters can have any colour.
        style.replaceSync(
          `::highlight(${name}) { background-color: #ffd75e; color: #11272c; -webkit-text-fill-color: #11272c; }`,
        );
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, style];
      }
      const ranges = places.map(
        ([text, startOffset, endOffset]) =>
          new StaticRange({
            startContainer: nodes[text],
            startOffset,
            endContainer: nodes[text],
            endOffset,
          }),
      );
      CSS.highlights.set(name, new Highlight(...ranges));
    },
  };
};
