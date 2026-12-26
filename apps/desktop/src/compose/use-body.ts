// The editor for the text of a message, with everything that pasting and dropping needs.
import { Fragment, Slice, type ResolvedPos } from "@tiptap/pm/model";
import { TextSelection } from "@tiptap/pm/state";
import type { EditorView } from "@tiptap/pm/view";
import { useEditor, type Editor } from "@tiptap/react";
import { useRef, useState } from "react";

import { actionAddPicture, errorCode } from "@/api";

import { extensions, INPUT_RULES } from "./extensions";
import { splitPictures, transferred, type Transferred } from "./files";
import { dataPicture, pictureProblem, pictureWidth } from "./images";
import { realText, safeLink } from "./links";
import { cleanPastedHtml, embeddedPictures, replaceEmbedded } from "./paste";
import { isBlank } from "./signature";

/** Something to tell the user about pictures: the code of an error, or how many were left out. */
export type PictureNotice =
  | { kind: "error"; code: string; name: string }
  | { kind: "dropped"; count: number }
  /** The same for a draft that another program wrote. */
  | { kind: "missing"; count: number };

/** Runs `work` once no text is being composed, because changing the document would disturb it. */
export function afterComposition(view: EditorView, work: () => void): void {
  if (view.isDestroyed) {
    return;
  }
  if (view.composing) {
    setTimeout(() => afterComposition(view, work), 20);
  } else {
    work();
  }
}

/**
 * Every line is a paragraph, also empty ones, which ProseMirror would leave out. The text gets the
 * formats that typing would have at `place`.
 */
export function plainTextSlice(view: EditorView, text: string, place: ResolvedPos): Slice {
  const marks = view.state.storedMarks ?? place.marks();
  const { paragraph } = view.state.schema.nodes;
  const lines = realText(text).replace(/(\r\n?|\n)$/, "").split(/\r\n?|\n/);
  const nodes = lines.map((line) =>
    paragraph?.create(null, line === "" ? null : view.state.schema.text(line, marks)),
  );
  return new Slice(Fragment.from(nodes.filter((node) => node !== undefined)), 1, 1);
}

export type Body = {
  editor: Editor;
  /** The user has written nothing. There can be a signature. */
  isEmpty: boolean;
  notice: PictureNotice | null;
  dismissNotice: () => void;
  addPictures: (files: readonly File[]) => void;
  /**
   * Adds the message that is quoted to the end of the text, after a few words about it. What the
   * editor cannot represent gets lost. Returns once it is there.
   */
  addQuote: (intro: string, html: string, isAnswered: boolean) => Promise<void>;
  /** Waits until all pictures are there that were added so far. */
  settled: () => Promise<void>;
};

/** The text to start with, and the pictures that it can refer to. */
export type BodyStart = {
  html: string;
  /** Somebody else has written it, so it is treated as if it had been pasted. */
  isRaw: boolean;
  pictures: readonly { id: string; size: number }[];
};

export const EMPTY_BODY: BodyStart = { html: "", isRaw: false, pictures: [] };

/** `onFiles` gets what is dropped or pasted into the text but cannot be shown there. */
export function useBody(
  label: string,
  start: BodyStart,
  onChange: () => void,
  onFiles: (what: Transferred) => void,
): Body {
  const [initial] = useState(() => {
    if (!start.isRaw) {
      return { html: start.html, droppedPictures: 0 };
    }
    const known = new Set(start.pictures.map(({ id }) => id));
    return cleanPastedHtml(start.html, (id) => known.has(id), true);
  });
  const [isEmpty, setEmpty] = useState(initial.html === "");
  const [notice, setNotice] = useState<PictureNotice | null>(
    initial.droppedPictures > 0 ? { kind: "missing", count: initial.droppedPictures } : null,
  );
  /** The IDs of all pictures that this message ever had. */
  const known = useRef(new Set(start.pictures.map(({ id }) => id)));
  /** Whether the user should go on reading why a picture was not taken. */
  const isExplained = useRef(false);
  /** While the keys are held that only paste the text, which is then not an address for a link. */
  const wantsText = useRef(false);
  // One after the other, so that they keep their order.
  const queue = useRef(Promise.resolve());

  /** Gives a picture to Rust. Returns its ID, or `null` after telling the user why not. */
  const keep = async (file: File) => {
    const problem = pictureProblem(file);
    if (problem !== null) {
      setNotice({ kind: "error", code: problem, name: file.name });
      return null;
    }
    try {
      const id = await actionAddPicture(new Uint8Array(await file.arrayBuffer()));
      known.current.add(id);
      return id;
    } catch (error) {
      setNotice({ kind: "error", code: errorCode(error), name: file.name });
      return null;
    }
  };
  const enqueue = (work: () => Promise<void>) => {
    queue.current = queue.current.then(work).catch((error: unknown) => {
      console.error("cannot add a picture", error);
      setNotice({ kind: "error", code: "unknown", name: "" });
    });
  };
  const addFiles = (view: EditorView, files: readonly File[]) => {
    setNotice(null);
    for (const file of files) {
      enqueue(async () => {
        const id = await keep(file);
        if (id === null) {
          return;
        }
        const width = await pictureWidth(file);
        // Browsers call pictures from the clipboard this.
        const alt = file.name === "image.png" ? null : file.name || null;
        await new Promise<void>((done) => {
          afterComposition(view, () => {
            const node = view.state.schema.nodes.picture?.create({ id, alt, width });
            if (node) {
              view.dispatch(view.state.tr.replaceSelectionWith(node, false).scrollIntoView());
            }
            done();
          });
          // Nothing more happens if the editor is gone.
          if (view.isDestroyed) {
            done();
          }
        });
      });
    }
  };
  const takeFiles = (view: EditorView, { files, folders }: Transferred) => {
    const { pictures, others } = splitPictures(files);
    addFiles(view, pictures);
    if (others.length + folders.length > 0) {
      onFiles({ files: others, folders });
    }
  };
  const pasteEmbedded = (view: EditorView, html: string, addresses: readonly string[]) => {
    enqueue(async () => {
      const ids = new Map<string, string>();
      for (const address of addresses) {
        const file = dataPicture(address);
        const id = file && (await keep(file));
        if (id) {
          ids.set(address, id);
        }
      }
      const hasFailed = ids.size < addresses.length;
      afterComposition(view, () => {
        isExplained.current = hasFailed;
        view.pasteHTML(replaceEmbedded(html, ids));
        isExplained.current = false;
      });
    });
  };

  const addQuote = (intro: string, html: string, isAnswered: boolean) =>
    new Promise<void>((done) => {
      const cleaned = cleanPastedHtml(html, (id) => known.current.has(id));
      const about = document.implementation.createHTMLDocument("").createElement("p");
      for (const line of intro.split("\n")) {
        about.append(...(about.hasChildNodes() ? [document.createElement("br")] : []), line);
      }
      const quoted = isAnswered ? `<blockquote>${cleaned.html}</blockquote>` : cleaned.html;
      afterComposition(editor.view, () => {
        editor
          .chain()
          .insertContentAt(editor.state.doc.content.size, `${about.outerHTML}${quoted}`)
          .focus("start")
          .run();
        setNotice(
          cleaned.droppedPictures > 0 ? { kind: "missing", count: cleaned.droppedPictures } : null,
        );
        done();
      });
    });

  const onPaste = (view: EditorView, event: ClipboardEvent) => {
    const data = event.clipboardData;
    if (!data) {
      return false;
    }
    const html = data.getData("text/html");
    const text = data.getData("text/plain").trim();
    const link = /\s/.test(text) ? null : safeLink(text);
    const { selection, schema, tr } = view.state;
    if (link !== null && !selection.empty && schema.marks.link && !wantsText.current) {
      view.dispatch(
        tr.addMark(selection.from, selection.to, schema.marks.link.create({ href: link })),
      );
      return true;
    }
    const { files, folders } = transferred(data);
    // Office adds a picture of what was copied, and browsers add the address of a copied picture.
    const count = files.length + folders.length;
    if (count > 0 && (html === "" || !cleanPastedHtml(html).hasContent)) {
      takeFiles(view, { files, folders });
      return true;
    }
    const embedded = embeddedPictures(html);
    if (embedded.length > 0) {
      setNotice(null);
      pasteEmbedded(view, html, embedded);
      return true;
    }
    return false;
  };
  const onDrop = (view: EditorView, event: DragEvent, isMoved: boolean) => {
    const { files, folders } = transferred(event.dataTransfer);
    // Dragging a picture within the text also offers it as a file.
    if (isMoved || files.length + folders.length === 0) {
      return false;
    }
    event.preventDefault();
    const place = view.posAtCoords({ left: event.clientX, top: event.clientY });
    if (place) {
      const { doc, tr } = view.state;
      view.dispatch(tr.setSelection(TextSelection.near(doc.resolve(place.pos))));
    }
    view.focus();
    takeFiles(view, { files, folders });
    return true;
  };

  const editor = useEditor({
    extensions,
    injectCSS: false,
    enableInputRules: INPUT_RULES,
    enablePasteRules: false,
    coreExtensionOptions: { clipboardTextSerializer: { blockSeparator: "\n" } },
    content: initial.html,
    // Otherwise several spaces would become one. What is cleaned has the spaces of a source text.
    parseOptions: { preserveWhitespace: start.isRaw ? false : "full" },
    onCreate: ({ editor: created }) => setEmpty(isBlank(created.state.doc)),
    onUpdate: ({ editor: changed }) => {
      setEmpty(isBlank(changed.state.doc));
      onChange();
    },
    editorProps: {
      attributes: {
        role: "textbox",
        "aria-multiline": "true",
        "aria-label": label,
        "data-pane-focus": "",
        class: "compose-body",
      },
      handlePaste: onPaste,
      handleDrop: (view, event, _slice, isMoved) => onDrop(view, event, isMoved),
      clipboardTextParser: (text, context, _plain, view) => plainTextSlice(view, text, context),
      handleDOMEvents: {
        keydown: (_view, event) => {
          wantsText.current = event.shiftKey && event.key.toLowerCase() === "v";
          return false;
        },
        keyup: () => {
          wantsText.current = false;
          return false;
        },
      },
      transformPastedHTML: (html) => {
        const cleaned = cleanPastedHtml(html, (id) => known.current.has(id));
        // ProseMirror does this before it calls `handlePaste`, which may still take the paste over.
        if (isExplained.current) {
          return cleaned.html;
        }
        setNotice(
          cleaned.droppedPictures > 0 ? { kind: "dropped", count: cleaned.droppedPictures } : null,
        );
        return cleaned.html;
      },
    },
  });
  return {
    editor,
    isEmpty,
    notice,
    dismissNotice: () => setNotice(null),
    addPictures: (files) => addFiles(editor.view, files),
    addQuote,
    settled: () => queue.current,
  };
}
