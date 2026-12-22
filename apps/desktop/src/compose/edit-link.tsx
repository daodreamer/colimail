// Asks for the address of a link in the text.
import type { Editor } from "@tiptap/react";
import { useState } from "react";

import { Dialog } from "@/components/dialog";
import { Button } from "@/components/ui/button";
import { useI18n } from "@/i18n";

import { typedLink } from "./links";

export function EditLink({ editor, onClose }: { editor: Editor; onClose: () => void }) {
  const { t } = useI18n();
  const [before] = useState(() => {
    const { href } = editor.getAttributes("link") as { href?: string };
    return href ?? "";
  });
  const [text, setText] = useState(before);
  const [isWrong, setWrong] = useState(false);

  const save = () => {
    const href = typedLink(text);
    if (href === null) {
      setWrong(true);
      return false;
    }
    if (before === "" && editor.state.selection.empty) {
      const link = { type: "text", text: text.trim(), marks: [{ type: "link", attrs: { href } }] };
      editor.chain().insertContent(link).run();
    } else {
      editor.chain().extendMarkRange("link").setLink({ href }).run();
    }
    return true;
  };
  return (
    <Dialog
      title={t("editLink.title")}
      onClose={() => {
        onClose();
        editor.commands.focus();
      }}
    >
      {(close) => (
        <form
          noValidate
          onSubmit={(event) => {
            event.preventDefault();
            if (save()) {
              close();
            }
          }}
        >
          <label className="flex flex-col gap-1">
            {t("editLink.address")}
            <input
              autoFocus
              type="text"
              inputMode="url"
              spellCheck={false}
              value={text}
              placeholder="https://"
              aria-invalid={isWrong}
              aria-describedby={isWrong ? "edit-link-problem" : undefined}
              className="h-8 rounded-md border bg-background px-2 outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onChange={(event) => {
                setText(event.target.value);
                setWrong(false);
              }}
            />
          </label>
          {isWrong && (
            <p id="edit-link-problem" role="alert" className="mt-1 text-sm text-destructive">
              {t("editLink.invalid")}
            </p>
          )}
          <div className="mt-4 flex justify-end gap-2">
            {before !== "" && (
              <Button
                variant="destructive"
                className="mr-auto"
                onClick={() => {
                  editor.chain().extendMarkRange("link").unsetLink().run();
                  close();
                }}
              >
                {t("editLink.remove")}
              </Button>
            )}
            <Button variant="outline" onClick={close}>
              {t("editLink.cancel")}
            </Button>
            <Button type="submit">{t("editLink.save")}</Button>
          </div>
        </form>
      )}
    </Dialog>
  );
}
