// The menu of texts and messages, which every window has once (DESIGN.md section 7, D-126). On Windows,
// Rust says that the browser would show one, this shows ours instead, and the browser does what is
// chosen, where the focus is. So the focus has to be back before Rust is told. The other systems show
// their own menu, but only where there is something for it.
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";

import {
  actionAnswerMenu,
  queryMenu,
  type MenuChoice,
  type MenuCommand,
  type MenuView,
} from "@/api";
import { Menu, type MenuItem } from "@/components/menu";
import { useI18n, type MessageKey } from "@/i18n";
import { menuTarget, type MenuTarget } from "@/menu-target";
import { reportPageError } from "@/page-errors";

export const MENU_EVENT = "menu";

type Request = {
  id: number;
  view: MenuView;
  /** A message is in a frame, of which this page sees nothing else. */
  kind: MenuTarget["kind"] | "message";
  /** The field, the text or the frame. */
  element: HTMLElement;
};

/** What to do once the menu is gone. */
type End = { request: Request; choice: MenuChoice | null; work?: () => void };

const EDITING = [
  ["cut", "menu.cut"],
  ["copy", "menu.copy"],
  ["paste", "menu.paste"],
  ["select_all", "menu.selectAll"],
] as const satisfies [MenuCommand, MessageKey][];
const PICTURES = [
  ["copy_image", "menu.copyImage"],
  ["save_image", "menu.saveImage"],
] as const satisfies [MenuCommand, MessageKey][];

/** The dialog that is above everything else. */
const topDialog = () => [...document.querySelectorAll("dialog[open]")].at(-1);

/** The frame that has the focus, or else what is in this place. */
function frameAt({ x, y }: MenuView): HTMLElement | null {
  const { activeElement } = document;
  const element =
    activeElement instanceof HTMLIFrameElement ? activeElement : document.elementFromPoint(x, y);
  return element instanceof HTMLIFrameElement ? element : null;
}

export function ContextMenu() {
  const { t } = useI18n();
  const [request, setRequest] = useState<Request | null>(null);
  const end = useRef<End | null>(null);
  const target = useRef<MenuTarget | null>(null);

  useEffect(() => {
    // On the way down, because what is above can keep the event to itself.
    const onDown = (event: MouseEvent) => {
      target.current = menuTarget(event);
    };
    // On the way up, after whatever has a menu of its own.
    const onUp = (event: MouseEvent) => {
      if (!target.current) {
        event.preventDefault();
      }
    };
    window.addEventListener("contextmenu", onDown, true);
    window.addEventListener("contextmenu", onUp);
    return () => {
      window.removeEventListener("contextmenu", onDown, true);
      window.removeEventListener("contextmenu", onUp);
    };
  }, []);

  useEffect(() => {
    let isOver = false;
    let latest: number | null = null;
    const answer = (id: number) => actionAnswerMenu(id, null).catch(() => {});
    const open = async (id: number) => {
      latest = id;
      const view = await queryMenu(id);
      if (!view) {
        return;
      }
      const found = view.isMessage ? frameAt(view) : target.current?.element;
      const kind = view.isMessage ? "message" : (target.current?.kind ?? "selection");
      // Such as an empty field, with nothing to paste.
      const isEmpty =
        kind !== "text" &&
        !view.link &&
        view.suggestions.length === 0 &&
        !view.commands.some(([, isEnabled]) => isEnabled);
      if (isOver || latest !== id || isEmpty || !found?.isConnected) {
        await answer(id);
        return;
      }
      setRequest({ id, view, kind, element: found });
    };
    const unlisten = listen<number>(MENU_EVENT, ({ payload }) => {
      // Without an answer there is no menu, and Rust ends the request.
      open(payload).catch(() => {});
    });
    // `App` already reports that events do not arrive.
    unlisten.catch(() => {});
    return () => {
      isOver = true;
      if (latest !== null) {
        void answer(latest);
      }
      unlisten.then(
        (stop) => stop(),
        () => {},
      );
    };
  }, []);

  const close = (id: number) => {
    setRequest((now) => (now?.id === id ? null : now));
  };

  // By now the menu has given the focus back.
  useEffect(() => {
    if (!request && end.current) {
      finish(end.current);
      end.current = null;
    }
  }, [request]);

  // What the menu is about can go away while it is open, or something can come up in front of it.
  useEffect(() => {
    if (!request) {
      return undefined;
    }
    const dialog = topDialog();
    const observer = new MutationObserver(() => {
      if (!request.element.isConnected || topDialog() !== dialog) {
        end.current ??= { request, choice: null };
        close(request.id);
      }
    });
    observer.observe(document.documentElement, {
      childList: true,
      subtree: true,
      attributeFilter: ["open"],
    });
    return () => observer.disconnect();
  }, [request]);

  if (!request) {
    return null;
  }
  const items = itemsFor(request, t, (choice, work) => {
    end.current = { request, choice, work };
  });
  return (
    <Menu
      key={request.id}
      label={t("menu.label")}
      items={items}
      place={request.view}
      about={request.element}
      onClose={() => {
        end.current = { request, choice: null };
        close(request.id);
      }}
    />
  );
}

function finish({ request, choice, work }: End): void {
  const { id, kind, element } = request;
  const { activeElement } = document;
  const isBack = element.isConnected && element.contains(activeElement);
  if (kind === "field" && element.isConnected && !(isBack && document.hasFocus())) {
    // It was not told so when the menu got the focus, which it usually gets back.
    element.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  }
  work?.();
  const isPicture = PICTURES.some(
    ([command]) => choice && "command" in choice && choice.command === command,
  );
  // Anything else would be done to what has the focus now.
  const needsFocus = (kind === "field" || kind === "message") && !isPicture;
  actionAnswerMenu(id, needsFocus && !isBack ? null : choice).catch(() => {});
}

function itemsFor(
  { view, kind, element }: Request,
  t: (key: MessageKey) => string,
  choose: (choice: MenuChoice | null, work?: () => void) => void,
): MenuItem[] {
  const offered = new Map(view.commands);
  const isField = kind === "field";
  const command = ([name, label]: readonly [MenuCommand, MessageKey]): MenuItem[] => {
    const isEnabled = offered.get(name);
    // In a field, everything stays in its place.
    return isEnabled === undefined || (!isEnabled && !isField)
      ? []
      : [{ label: t(label), isDisabled: !isEnabled, onChoose: () => choose({ command: name }) }];
  };
  const { link } = view;
  const groups: MenuItem[][] = [
    view.suggestions.map((word, index) => ({
      label: word,
      onChoose: () => choose({ suggestion: index }),
    })),
    link
      ? [
          {
            label: t(link.isMail ? "menu.copyAddress" : "menu.copyLink"),
            // The browser only knows an address that means nothing outside (D-23). This must happen at
            // once, while the page still has the focus.
            onChoose: () => {
              navigator.clipboard
                .writeText(link.text)
                .catch((error: unknown) => reportPageError(error, false));
            },
          },
        ]
      : [],
    [
      ...EDITING.flatMap(command),
      ...(kind === "text"
        ? [
            {
              label: t("menu.selectAll"),
              // The browser would take the whole window.
              onChoose: () => choose(null, () => getSelection()?.selectAllChildren(element)),
            },
          ]
        : []),
    ],
    PICTURES.flatMap(command),
  ];
  return groups
    .filter((group) => group.length > 0)
    .flatMap((group, index) =>
      group.map((item, at) => ({ ...item, startsGroup: index > 0 && at === 0 })),
    );
}
