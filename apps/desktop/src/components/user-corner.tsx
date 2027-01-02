// The button at the bottom of the folder pane, which grows into a card: the Colimail account of the
// user, the settings and the shortcuts. The button stays where it is and is the last line of the card.
// The mouse only has to rest on it. A click or a key keeps the card open.
import { ChevronLeft, ChevronRight, Keyboard, LogIn, LogOut, Settings, Trash2, UserRound, type LucideIcon } from "lucide-react";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
} from "react";

import { actionSignOut } from "@/api";
import { moveBetweenButtons } from "@/components/popover";
import { Button } from "@/components/ui/button";
import { useUserSession, type UserQuestion } from "@/components/user-account";
import { closeCard, moveCard, openCard, turnCard } from "@/components/user-corner-motion";
import { errorMessage, useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { ariaKey, settingsKey, SHORTCUTS } from "@/shortcuts";

/** These also work while the card is open. */
const OPENERS = SHORTCUTS.filter(({ id }) => id === "settings" || id === "help");

/** Long enough for a mouse that only passes. */
const REST_MS = 180;
/** So that the mouse can leave the card for a moment. */
const PATIENCE_MS = 320;

type Page = "main" | "account";

export function UserCorner({
  isIcon = false,
  onShowSettings,
  onShowShortcuts,
  onAskUser,
}: {
  /** Without the text, as long as it is closed. */
  isIcon?: boolean;
  onShowSettings: () => void;
  onShowShortcuts: () => void;
  onAskUser: (question: UserQuestion) => void;
}) {
  const { t, locale } = useI18n();
  const session = useUserSession();
  const [isOpen, setOpen] = useState(false);
  /** Also while it goes away. */
  const [isShown, setShown] = useState(false);
  const [chosenPage, setPage] = useState<Page>("main");
  const [failure, setFailure] = useState<unknown>(null);
  const root = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const card = useRef<HTMLDivElement>(null);

  const now = {
    email: session.data?.state === "signed_in" ? session.data.email : null,
    problem: failure ?? session.error,
    isSignedOut: session.data?.state === "signed_out",
  };
  // What goes away does not change any more.
  const last = useRef(now);
  if (isOpen || !isShown) {
    last.current = now;
  }
  const { email, problem, isSignedOut } = last.current;
  // The other page is gone if the account was deleted in the meantime.
  const page = email === null ? "main" : chosenPage;
  /** Whether there is only a picture as long as it is closed. */
  const isRound = isIcon || email === null;

  /** Whether it stays without the mouse. Only then it has the focus. */
  const isKept = useRef(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEffect(() => () => clearTimeout(timer.current), []);

  const open = (keep: boolean) => {
    clearTimeout(timer.current);
    isKept.current = keep;
    setPage("main");
    setShown(true);
    setOpen(true);
  };
  const close = () => {
    clearTimeout(timer.current);
    // Whatever opens next gives the focus back to this.
    const { activeElement, body } = document;
    if (activeElement === body || root.current?.contains(activeElement)) {
      button.current?.focus({ preventScroll: true });
    }
    setOpen(false);
  };
  const leaveTo = (next: () => void) => () => {
    close();
    next();
  };
  const signOut = () => {
    close();
    actionSignOut()
      .catch((reason: unknown) => {
        setFailure(reason);
        open(true);
      })
      .finally(() => void session.refetch());
  };

  const focusLine = () =>
    card.current
      ?.querySelector<HTMLElement>("[data-page]:not([inert]) button")
      ?.focus({ preventScroll: true });
  const before = useRef<{ isOpen: boolean; page: Page }>({ isOpen: false, page: "main" });
  useLayoutEffect(() => {
    const { isOpen: wasOpen, page: pageBefore } = before.current;
    before.current = { isOpen, page };
    if (!card.current || !root.current) {
      return;
    }
    const parts = { root: root.current, card: card.current, isIcon, isRound };
    if (!isOpen) {
      if (wasOpen) {
        closeCard(parts, () => setShown(false));
      }
      return;
    }
    if (!wasOpen) {
      openCard(parts);
    } else if (page !== pageBefore) {
      turnCard(parts);
    } else {
      moveCard(parts);
    }
    if (wasOpen ? page !== pageBefore : isKept.current) {
      // Back on the first page, this is where the user came from.
      focusLine();
    }
  }, [isOpen, page, isIcon, isRound, email, problem, isSignedOut, locale]);

  const closeNow = useRef(close);
  closeNow.current = close;
  useEffect(() => {
    if (!isOpen) {
      return;
    }
    const onPress = ({ target }: Event) => {
      if (!root.current?.contains(target as Node)) {
        setOpen(false);
      }
    };
    const onLeave = () => closeNow.current();
    // The focus is somewhere else if only the mouse has opened it.
    const onEscape = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape" && !root.current?.contains(document.activeElement)) {
        event.preventDefault();
        event.stopPropagation();
        clearTimeout(timer.current);
        setOpen(false);
      }
    };
    window.addEventListener("pointerdown", onPress, true);
    window.addEventListener("resize", onLeave);
    window.addEventListener("blur", onLeave);
    window.addEventListener("keydown", onEscape, true);
    return () => {
      window.removeEventListener("pointerdown", onPress, true);
      window.removeEventListener("resize", onLeave);
      window.removeEventListener("blur", onLeave);
      window.removeEventListener("keydown", onEscape, true);
    };
  }, [isOpen]);

  const onKeyDown = (event: KeyboardEvent) => {
    if (!isOpen || event.nativeEvent.isComposing) {
      return;
    }
    if (OPENERS.some(({ matches }) => matches(event.nativeEvent))) {
      close();
      return;
    }
    // The other shortcuts of the window are not for this.
    event.stopPropagation();
    if (event.key === "Escape" || event.key === "Tab") {
      event.preventDefault();
      if (event.key === "Escape" && page === "account") {
        setPage("main");
      } else {
        close();
      }
    } else if (root.current) {
      moveBetweenButtons(event, root.current);
    }
  };

  const onPointerEnter = (event: PointerEvent) => {
    clearTimeout(timer.current);
    // Not for a finger, nor while something is dragged, nor in a window behind others.
    if (!isOpen && event.pointerType === "mouse" && event.buttons === 0 && document.hasFocus()) {
      timer.current = setTimeout(() => {
        setFailure(null);
        open(false);
      }, REST_MS);
    }
  };
  const onPointerLeave = () => {
    clearTimeout(timer.current);
    if (isOpen && !isKept.current) {
      timer.current = setTimeout(() => {
        // Something in it is in use. The button can still have the focus from before.
        if (!card.current?.contains(document.activeElement)) {
          setOpen(false);
        }
      }, PATIENCE_MS);
    }
  };

  const width = isIcon ? "w-51" : "w-full min-w-51";
  return (
    <div
      ref={root}
      data-user-corner={isOpen ? "open" : ""}
      // Above the list, which the card can cover, but not above a drawer that covers this.
      className={cn(
        // Next to a round button, there is nothing to rest on.
        "pointer-events-none relative h-10 shrink-0 *:pointer-events-auto",
        isIcon ? "w-10" : "w-full",
        isShown && "z-50",
      )}
      onPointerEnter={onPointerEnter}
      onPointerLeave={onPointerLeave}
      onKeyDown={onKeyDown}
    >
      {isShown && (
        <div
          ref={card}
          role="dialog"
          aria-label={email === null ? t("user.corner") : t("user.title")}
          inert={!isOpen}
          className={cn(
            "on-card no-drag absolute bottom-0 left-0 overflow-hidden rounded-card bg-background shadow-float inset-ring inset-ring-border",
            !isRound && width,
          )}
        >
          <CardPage isOn={page === "main"} id="main" width={width}>
            {problem !== null && (
              <p role="alert" data-row="" className="px-3 py-1.5 text-xs text-destructive">
                {errorMessage(t, problem)}
              </p>
            )}
            {email !== null && (
              <Line
                icon={UserRound}
                leadsOn
                onClick={() => setPage("account")}
              >
                {t("user.details")}
              </Line>
            )}
            {isSignedOut && (
              <Line
                icon={LogIn}
                onClick={leaveTo(() => onAskUser({ kind: "sign-in" }))}
              >
                {t("user.signInTitle")}
              </Line>
            )}
            <Line icon={Settings} shortcut={settingsKey()} onClick={leaveTo(onShowSettings)}>
              {t("settings.label")}
            </Line>
            <Line
              icon={Keyboard}
              shortcut="?"
              onClick={leaveTo(onShowShortcuts)}
            >
              {t("shortcuts.title")}
            </Line>
            {email !== null && (
              <Line icon={LogOut} onClick={signOut}>
                {t("user.signOut")}
              </Line>
            )}
          </CardPage>
          {email !== null && (
            <CardPage isOn={page === "account"} id="account" width={width}>
              <Line
                icon={ChevronLeft}
                label={t("add.back")}
                className="font-semibold"
                onClick={() => setPage("main")}
              >
                {t("user.details")}
              </Line>
              <div data-row="" className="pt-0.5 pr-2 pb-2.5 pl-11 wrap-anywhere">
                <p className="text-xs text-muted-foreground">{t("add.address")}</p>
                <p className="text-[13px]">{email}</p>
              </div>
              <Line
                icon={Trash2}
                isDangerous
                onClick={leaveTo(() => onAskUser({ kind: "delete", email }))}
              >
                {t("user.delete")}
              </Line>
            </CardPage>
          )}
        </div>
      )}
      <Button
        ref={button}
        data-main=""
        variant="ghost"
        // No `title`, which would come up over the card.
        aria-label={email ?? t("user.corner")}
        aria-haspopup="dialog"
        aria-expanded={isOpen}
        className={cn(
          "absolute bottom-0 left-0 h-10 justify-start gap-2.5 overflow-hidden px-1.5 -outline-offset-2",
          // The colours change together with what is seen of the card.
          isShown && !isOpen
            ? "[transition:background-color_150ms,color_140ms_90ms]"
            : "[transition:background-color_150ms,color_80ms_40ms,scale_280ms_cubic-bezier(.2,.9,.3,1)]",
          isOpen && "on-card active:scale-100",
          isRound ? "w-10" : isShown ? width : "w-full",
        )}
        onClick={() => {
          if (!isOpen) {
            setFailure(null);
            open(true);
          } else if (!isKept.current) {
            isKept.current = true;
            focusLine();
          } else {
            close();
          }
        }}
      >
        {email === null ? (
          <span className="flex size-7 shrink-0 items-center justify-center rounded-full border border-input">
            <UserRound aria-hidden />
          </span>
        ) : (
          <span
            aria-hidden
            className={cn(
              "flex size-7 shrink-0 items-center justify-center rounded-full text-[13px] font-semibold [transition:background-color_220ms,color_220ms]",
              isOpen
                ? "bg-primary text-primary-foreground"
                : "bg-ground-primary text-ground-primary-foreground",
            )}
          >
            {[...email][0]?.toUpperCase()}
          </span>
        )}
        {(!isRound || isShown) && (
          <span data-words="" className="relative flex h-9 min-w-0 flex-1 items-center text-left">
            <span
              data-name=""
              className={cn("min-w-0 truncate", email === null && "text-muted-foreground")}
            >
              {email === null ? t("user.none") : email.slice(0, email.lastIndexOf("@"))}
            </span>
            {isShown && email !== null && (
              <span
                data-email=""
                className="absolute inset-x-0 bottom-0.5 truncate text-xs text-muted-foreground"
              >
                {email}
              </span>
            )}
          </span>
        )}
      </Button>
    </div>
  );
}

/** Both are there, so that one can go while the other comes. */
function CardPage({
  isOn,
  id,
  width,
  children,
}: {
  isOn: boolean;
  id: Page;
  width: string;
  children: ReactNode;
}) {
  return (
    <div
      data-page={id}
      inert={!isOn}
      aria-hidden={!isOn}
      className={cn("absolute bottom-10 left-0 p-0 pt-1.5 pb-1", width)}
    >
      {children}
    </div>
  );
}

function Line({
  icon: Icon,
  label,
  shortcut,
  leadsOn = false,
  isDangerous = false,
  className,
  onClick,
  children,
}: {
  icon: LucideIcon;
  label?: string;
  shortcut?: string;
  /** To another page of the card. */
  leadsOn?: boolean;
  isDangerous?: boolean;
  className?: string;
  onClick: () => void;
  children: string;
}) {
  return (
    <Button
      data-row=""
      variant="ghost"
      aria-label={label}
      aria-keyshortcuts={shortcut && ariaKey(shortcut)}
      className={cn(
        "w-full justify-start gap-2.5 pr-3 pl-1.5 -outline-offset-2",
        isDangerous && "text-destructive hover:text-destructive",
        className,
      )}
      onClick={onClick}
    >
      <span className="flex size-7 shrink-0 items-center justify-center">
        <Icon aria-hidden className={isDangerous ? "text-destructive" : undefined} />
      </span>
      <span className="truncate">{children}</span>
      {shortcut !== undefined && (
        <span aria-hidden className="ml-auto text-xs text-muted-foreground">
          {shortcut}
        </span>
      )}
      {leadsOn && <ChevronRight aria-hidden className="ml-auto" />}
    </Button>
  );
}
