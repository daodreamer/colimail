// The field for a signature in the settings. It has the editor of messages, so it is only loaded when
// somebody wants to see it. Pictures cannot be in it.
import { useQuery } from "@tanstack/react-query";
import { EditorContent, useEditor } from "@tiptap/react";
import { useEffect, useState, type CSSProperties } from "react";

import { queryPreferences } from "@/api";
import { keys } from "@/queries";

import { EditLink } from "./edit-link";
import { INPUT_RULES, signatureExtensions } from "./extensions";
import { showStacks } from "./formats";
import { useFonts } from "./fonts";
import { cleanPastedHtml } from "./paste";
import { isBlank } from "./signature";
import { Toolbar } from "./toolbar";
import { plainTextSlice } from "./use-body";

export default function SignatureEditor({
  label,
  html,
  onChange,
}: {
  label: string;
  /** What it starts with. */
  html: string;
  /** With an empty text if nothing is left. */
  onChange: (html: string) => void;
}) {
  const [isLinking, setLinking] = useState(false);
  const preferences = useQuery({ queryKey: keys.preferences, queryFn: queryPreferences }).data;
  const base = { font: preferences?.composeFont ?? "Arial", size: preferences?.composeSize ?? 14 };
  const fonts = useFonts();
  const stack =
    fonts.find(({ family }) => family === base.font)?.stack ??
    `"${base.font}", ${preferences?.composeFontKind ?? "sans-serif"}`;
  const editor = useEditor({
    extensions: signatureExtensions,
    injectCSS: false,
    enableInputRules: INPUT_RULES,
    enablePasteRules: false,
    coreExtensionOptions: { clipboardTextSerializer: { blockSeparator: "\n" } },
    content: html,
    // Whoever opens this wants to write.
    autofocus: "end",
    parseOptions: { preserveWhitespace: "full" },
    onUpdate: ({ editor: changed }) =>
      onChange(isBlank(changed.state.doc) ? "" : changed.getHTML()),
    editorProps: {
      attributes: {
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": label,
        class: "compose-body is-signature min-h-19",
      },
      clipboardTextParser: (text, context, _plain, view) => plainTextSlice(view, text, context),
      transformPastedHTML: (pasted) => cleanPastedHtml(pasted).html,
    },
  });
  useEffect(() => showStacks(fonts, editor), [fonts, editor]);
  return (
    <div
      className="flex flex-col"
      style={{ "--compose-font": stack, "--compose-size": `${base.size}px` } as CSSProperties}
      onKeyDown={(event) => {
        if (event.key.toLowerCase() === "k" && (event.ctrlKey || event.metaKey) && !event.shiftKey) {
          event.preventDefault();
          setLinking(true);
        }
      }}
    >
      <Toolbar
        // There is less room than in a window for writing.
        className="mx-2.5 [&_[data-panel=font]]:w-20"
        editor={editor}
        base={base}
        onLink={() => setLinking(true)}
      />
      <EditorContent editor={editor} className="max-h-60 overflow-y-auto" />
      {isLinking && <EditLink editor={editor} onClose={() => setLinking(false)} />}
    </div>
  );
}
