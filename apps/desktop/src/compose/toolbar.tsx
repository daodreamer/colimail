// The buttons for formatting. Tab reaches them as one, and the arrow keys move between them.
import { useEditorState, type Editor } from "@tiptap/react";
import {
  Bold,
  ImagePlus,
  Italic,
  Link,
  List,
  ListOrdered,
  Redo2,
  RemoveFormatting,
  Strikethrough,
  TextQuote,
  Underline,
  Undo2,
  type LucideIcon,
} from "lucide-react";
import { useRef, useState, type KeyboardEvent } from "react";

import { Button } from "@/components/ui/button";
import { useI18n, type MessageKey } from "@/i18n";
import { cn } from "@/lib/utils";
import { ariaKey, commandKey, redoKey, shiftCommandKey } from "@/shortcuts";

import { PICTURE_TYPES } from "./images";
import { afterComposition } from "./use-body";

type Item = {
  label: MessageKey;
  keys?: () => string;
  icon: LucideIcon;
  /** What to look for to show it as pressed. Those without it only do something. */
  mark?: string;
  run: (editor: Editor) => void;
};

const GROUPS: readonly (readonly Item[])[] = [
  [
    {
      label: "format.bold",
      keys: () => commandKey("B"),
      icon: Bold,
      mark: "bold",
      run: (editor) => editor.chain().focus().toggleBold().run(),
    },
    {
      label: "format.italic",
      keys: () => commandKey("I"),
      icon: Italic,
      mark: "italic",
      run: (editor) => editor.chain().focus().toggleItalic().run(),
    },
    {
      label: "format.underline",
      keys: () => commandKey("U"),
      icon: Underline,
      mark: "underline",
      run: (editor) => editor.chain().focus().toggleUnderline().run(),
    },
    {
      label: "format.strike",
      keys: () => shiftCommandKey("S"),
      icon: Strikethrough,
      mark: "strike",
      run: (editor) => editor.chain().focus().toggleStrike().run(),
    },
  ],
  [
    {
      label: "format.bullets",
      keys: () => shiftCommandKey("8"),
      icon: List,
      mark: "bulletList",
      run: (editor) => editor.chain().focus().toggleBulletList().run(),
    },
    {
      label: "format.numbers",
      keys: () => shiftCommandKey("7"),
      icon: ListOrdered,
      mark: "orderedList",
      run: (editor) => editor.chain().focus().toggleOrderedList().run(),
    },
    {
      label: "format.quote",
      keys: () => shiftCommandKey("B"),
      icon: TextQuote,
      mark: "blockquote",
      run: (editor) => editor.chain().focus().toggleBlockquote().run(),
    },
  ],
];

const HISTORY: readonly Item[] = [
  {
    label: "format.clear",
    icon: RemoveFormatting,
    run: (editor) => editor.chain().focus().unsetAllMarks().clearNodes().run(),
  },
  {
    label: "format.undo",
    keys: () => commandKey("Z"),
    icon: Undo2,
    run: (editor) => editor.chain().focus().undo().run(),
  },
  {
    label: "format.redo",
    keys: redoKey,
    icon: Redo2,
    run: (editor) => editor.chain().focus().redo().run(),
  },
];

const MARKS = [...GROUPS.flat().map((item) => item.mark as string), "link"];

export function Toolbar({
  editor,
  onLink,
  onPictures,
}: {
  editor: Editor;
  onLink: () => void;
  onPictures: (files: readonly File[]) => void;
}) {
  const { t } = useI18n();
  const active = useEditorState({
    editor,
    selector: ({ editor: current }) => MARKS.filter((mark) => current.isActive(mark)).join(" "),
  }).split(" ");
  const bar = useRef<HTMLDivElement>(null);
  const picker = useRef<HTMLInputElement>(null);
  /** The only button that Tab reaches. */
  const [current, setCurrent] = useState(0);

  const items: readonly (readonly Item[])[] = [
    ...GROUPS,
    [
      { label: "format.link", keys: () => commandKey("K"), icon: Link, mark: "link", run: onLink },
      { label: "format.picture", icon: ImagePlus, run: () => picker.current?.click() },
    ],
    HISTORY,
  ];
  const onKeyDown = (event: KeyboardEvent) => {
    const buttons = [...(bar.current?.querySelectorAll("button") ?? [])];
    const next = {
      ArrowRight: (current + 1) % buttons.length,
      ArrowLeft: (current - 1 + buttons.length) % buttons.length,
      Home: 0,
      End: buttons.length - 1,
    }[event.key];
    if (next !== undefined) {
      event.preventDefault();
      setCurrent(next);
      buttons[next]?.focus();
    }
  };
  let index = -1;
  return (
    <div
      ref={bar}
      role="toolbar"
      aria-label={t("format.label")}
      className={cn(
        "mx-5.5 shrink-0 border-b py-1",
        // As with the lines above, this shows that the keyboard is in the text below.
        "group-has-[.ProseMirror:focus]/body:border-ring group-has-[.ProseMirror:focus]/body:shadow-[inset_0_-1px_0_var(--ring)]",
      )}
      onKeyDown={onKeyDown}
    >
      {/* The icons, not their buttons, start where the lines do. */}
      <div className="-mx-2 flex flex-wrap items-center gap-0.5">
        {items.map((group, position) => (
          <div
            key={group[0]?.label}
            className={cn("flex gap-0.5", position > 0 && "ml-1 border-l pl-1.5")}
          >
            {group.map((item) => {
              index += 1;
              const own = index;
              const isActive = item.mark !== undefined && active.includes(item.mark);
              const label = t(item.label);
              return (
                <Button
                  key={item.label}
                  variant="ghost"
                  size="icon-sm"
                  tabIndex={own === current ? 0 : -1}
                  aria-label={label}
                  aria-pressed={item.mark === undefined ? undefined : isActive}
                  aria-keyshortcuts={item.keys && ariaKey(item.keys())}
                  title={item.keys ? `${label} (${item.keys()})` : label}
                  className={cn(isActive && "bg-selected")}
                  onFocus={() => setCurrent(own)}
                  // Taking the focus also ends a composition, which keeps its text.
                  onClick={() => afterComposition(editor.view, () => item.run(editor))}
                >
                  <item.icon />
                </Button>
              );
            })}
          </div>
        ))}
      </div>
      <input
        ref={picker}
        type="file"
        accept={PICTURE_TYPES.join(",")}
        multiple
        hidden
        onChange={(event) => {
          onPictures([...(event.target.files ?? [])]);
          // So that choosing the same file again counts as a change.
          event.target.value = "";
          editor.commands.focus();
        }}
      />
    </div>
  );
}
