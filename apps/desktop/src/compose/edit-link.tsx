// Asks for the address of a link in the text.
import type { Editor } from "@tiptap/react";
import { useId, useState } from "react";

import { Field } from "@/components/account-form";
import { Actions, Dialog, ErrorText } from "@/components/dialog";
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
  const id = useId();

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
          id={id}
          noValidate
          className="space-y-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (save()) {
              close();
            }
          }}
        >
          <Field
            label={t("editLink.address")}
            autoFocus
            type="text"
            inputMode="url"
            spellCheck={false}
            value={text}
            placeholder="https://"
            aria-invalid={isWrong}
            aria-describedby={isWrong ? `${id}-problem` : undefined}
            onChange={(event) => {
              setText(event.target.value);
              setWrong(false);
            }}
          />
          {isWrong && <ErrorText id={`${id}-problem`}>{t("editLink.invalid")}</ErrorText>}
          <Actions>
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
            <Button type="submit" form={id}>
              {t("editLink.save")}
            </Button>
          </Actions>
        </form>
      )}
    </Dialog>
  );
}
