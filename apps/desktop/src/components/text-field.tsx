// A formatted text in the settings: the signature of an account, or a template.
import { useEffect, useState, type ComponentProps } from "react";

type Editor = typeof import("@/compose/text-editor").default;

/**
 * Loads the editor only when it is needed. `Suspense` would hide it again, and the editor would
 * lose its place in the page.
 */
function useEditorModule(): Editor | null {
  const [editor, setEditor] = useState<{ component: Editor } | null>(null);
  useEffect(() => {
    let isGone = false;
    void import("@/compose/text-editor").then((module) => {
      if (!isGone) {
        setEditor({ component: module.default });
      }
    });
    return () => {
      isGone = true;
    };
  }, []);
  return editor?.component ?? null;
}

export function TextField(props: ComponentProps<Editor>) {
  const Editor = useEditorModule();
  return (
    <div className="rounded-group border bg-background focus-within:border-ring">
      {Editor ? <Editor {...props} /> : <div className="h-28" />}
    </div>
  );
}

/** The words of such a text in one line, or `null` if there is none. */
export function wordsOf(html: string | undefined): string | null {
  if (!html) {
    return null;
  }
  // Nothing in such a document is loaded or run.
  const { body } = new DOMParser().parseFromString(html, "text/html");
  for (const code of body.querySelectorAll("script, style")) {
    code.remove();
  }
  for (const line of body.querySelectorAll("p, br, li, h1, h2, h3, tr, pre, td, th")) {
    line.after(" ");
  }
  // It can consist of a line or an empty table.
  return body.textContent.replace(/\s+/g, " ").trim() || "…";
}
