/**
 * Shows the HTML of a message, or of one that is quoted. The sandbox forbids scripts, forms and
 * access to the application; `allow-popups` lets links ask for a new window, which Rust answers.
 * Never add `allow-scripts` or `allow-same-origin` (DESIGN.md section 7).
 */
export function MessageFrame({ title, address }: { title: string; address: string }) {
  return (
    <iframe
      // A new frame for each address leaves no history behind.
      key={address}
      title={title}
      src={address}
      sandbox="allow-popups"
      referrerPolicy="no-referrer"
      // The page is always light. In another scheme, browsers make the frame opaque.
      className="min-h-0 w-full flex-1 border-0 bg-white [color-scheme:light]"
    />
  );
}
