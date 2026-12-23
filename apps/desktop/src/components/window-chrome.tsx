// What the title bar of the system did (DESIGN.md section 15.7). On Windows the buttons are ours and
// the system takes `app-region: drag` for a title bar. On Macs the buttons are those of the system
// and Rust moves the window. Linux keeps its title bar, so there is nothing here.
import { Copy, Minus, Square, X } from "lucide-react";
import { useEffect, useState, type ComponentProps, type MouseEvent } from "react";

import { actionWindow, queryWindow, type WindowAct } from "@/api";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { platform } from "@/platform";

/** What inside of a {@link DragArea} is there to be used. `styles.css` has the same list. */
const USABLE = "button, input, select, textarea, a, [role=button]";

/** Whoever has asked can only close the window in another way. */
const act = (what: WindowAct) => void actionWindow(what).catch(() => {});

// Every dialog has buttons of its own, which should look right at once.
let wasMaximized = false;

/**
 * The buttons at the top right of the window. They have to be behind the content in the document, so
 * that they do not get the focus first, and outside of everything that moves or is `inert`.
 */
export function WindowControls() {
  return platform() === "windows" ? <Buttons /> : null;
}

function Buttons() {
  const { t } = useI18n();
  const [isMaximized, setMaximized] = useState(wasMaximized);
  useEffect(() => {
    let isGone = false;
    const refresh = () => {
      queryWindow().then(
        (answer) => {
          wasMaximized = answer;
          if (!isGone) {
            setMaximized(answer);
          }
        },
        () => {},
      );
    };
    refresh();
    window.addEventListener("resize", refresh);
    return () => {
      isGone = true;
      window.removeEventListener("resize", refresh);
    };
  }, []);
  const buttons = [
    { act: "minimize", label: t("window.minimize"), icon: <Minus /> },
    {
      act: "toggle_maximize",
      label: t(isMaximized ? "window.restore" : "window.maximize"),
      icon: isMaximized ? <Copy className="-scale-x-100" /> : <Square />,
    },
    { act: "close", label: t("window.close"), icon: <X /> },
  ] as const;
  return (
    <div className="no-drag on-ground fixed top-0 right-0 z-30 flex">
      {buttons.map((button) => (
        <button
          key={button.act}
          type="button"
          // As in the title bar of the system, Tab does not get here.
          tabIndex={-1}
          aria-label={button.label}
          title={button.label}
          className={cn(
            "flex h-8 w-11.5 items-center justify-center -outline-offset-2 [&_svg]:size-3.5",
            button.act === "close"
              ? "hover:bg-close hover:text-close-foreground"
              : "hover:bg-accent",
          )}
          // The focus stays where it is.
          onMouseDown={(event) => event.preventDefault()}
          onClick={() => act(button.act)}
        >
          {button.icon}
        </button>
      ))}
    </div>
  );
}

/** A part of the window that moves it. What can be used inside of it still works. */
export function DragArea({ className, ...props }: ComponentProps<"div">) {
  const system = platform();
  const isFree = ({ button, target }: MouseEvent) =>
    button === 0 && !(target as Element).closest(USABLE);
  return (
    <div
      {...props}
      className={cn(system === "windows" && "drag", className)}
      {...(system === "macos" && {
        onMouseDown: (event: MouseEvent) => {
          if (isFree(event) && event.detail === 1) {
            event.preventDefault();
            act("drag");
          }
        },
        // When the button is let go, as the system does it.
        onMouseUp: (event: MouseEvent) => {
          if (isFree(event) && event.detail === 2) {
            act("toggle_maximize");
          }
        },
      })}
    />
  );
}

/**
 * The bar at the top of a page, where the title bar was. Windows does not give the page anything that
 * happens in a title bar, so it is none while files are dragged over a page that takes them.
 */
export function TopBar({ takesFiles = false }: { takesFiles?: boolean }) {
  const look = "on-ground h-10 shrink-0 bg-ground";
  if (platform() === "linux") {
    return null;
  }
  return takesFiles ? <div className={look} /> : <DragArea className={look} />;
}
