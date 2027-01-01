// The folder pane in a narrow window: icons, and a button for the whole pane.
import { CalendarClock, Folders, Inbox, SquarePen, Tag, TriangleAlert, type LucideIcon } from "lucide-react";
import type { ComponentProps, Ref } from "react";

import { isTroubled, statusText } from "@/account-status";
import bird from "@/assets/bird.png";
import type { AccountView } from "@/bindings/AccountView";
import { Button } from "@/components/ui/button";
import type { UserQuestion } from "@/components/user-account";
import { UserCorner } from "@/components/user-corner";
import { DragArea } from "@/components/window-chrome";
import type { Place } from "@/folders";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";
import { useInboxes, usePromotions } from "@/place";
import { scheduledOf, useOutbox } from "@/outbox";
import { platform } from "@/platform";
import { composeKey } from "@/shortcuts";

/** On Macs, there has to be room for the buttons of the window. */
export const railWidth = () => (platform() === "macos" ? 78 : 60);

const isSame = (a: Place, b: Place | null) =>
  a.kind === "folder" ? b?.kind === "folder" && a.folder.id === b.folder.id : a.kind === b?.kind;

export function Rail({
  accounts,
  place,
  home,
  isExpanded,
  foldersButton,
  onSelect,
  onShowFolders,
  onCompose,
  onShowSettings,
  onShowShortcuts,
  onAskUser,
}: {
  /** `undefined` until they are read. */
  accounts: readonly AccountView[] | undefined;
  place: Place | null;
  /** All inboxes, or the only one. */
  home: Place | null;
  /** Whether the whole pane is shown. */
  isExpanded: boolean;
  foldersButton: Ref<HTMLButtonElement>;
  onSelect: (place: Place) => void;
  onShowFolders: () => void;
  onCompose: () => void;
  onShowSettings: () => void;
  onShowShortcuts: () => void;
  onAskUser: (question: UserQuestion) => void;
}) {
  const { t } = useI18n();
  const promotions = usePromotions();
  const isInPromotions = place?.kind === "promotions";
  const isInScheduled = place?.kind === "scheduled";
  const scheduled = scheduledOf(useOutbox()).length;
  const isHome = home !== null && isSame(home, place);
  const inTrouble = (accounts ?? []).filter(isTroubled);
  const details = inTrouble
    .map((account) =>
      t("accounts.statusOf", { email: account.email, status: statusText(t, account) }),
    )
    // A line for each, because the reasons are sentences.
    .join("\n");
  const folders = details ? t("accounts.trouble", { details }) : t("accounts.label");
  return (
    <div className="flex h-full flex-col items-center gap-2">
      <DragArea className="flex h-14 w-full shrink-0 items-center justify-center select-none">
        {platform() !== "macos" && (
          <img src={bird} alt="Colimail" width={25} height={21} draggable={false} className="h-5.25" />
        )}
      </DragArea>
      {accounts && accounts.length > 0 && (
        <RailButton
          icon={SquarePen}
          variant="ground"
          label={t("compose.new")}
          title={`${t("compose.new")} (${composeKey()})`}
          aria-keyshortcuts="C"
          onClick={onCompose}
        />
      )}
      {accounts && home && (
        <HomeButton
          accounts={accounts}
          home={home}
          isOpen={isHome}
          onClick={() => onSelect(home)}
        />
      )}
      {accounts && (isInPromotions || promotions.messages > 0) && (
        <RailButton
          icon={Tag}
          label={
            promotions.unread > 0
              ? t("accounts.withUnread", { name: t("promotions.name"), count: promotions.unread })
              : t("promotions.name")
          }
          aria-current={isInPromotions ? "page" : undefined}
          onClick={() => onSelect({ kind: "promotions" })}
        />
      )}
      {accounts && accounts.length > 0 && (isInScheduled || scheduled > 0) && (
        <RailButton
          icon={CalendarClock}
          label={t("scheduled.name")}
          aria-current={isInScheduled ? "page" : undefined}
          onClick={() => onSelect({ kind: "scheduled" })}
        />
      )}
      <RailButton
        ref={foldersButton}
        icon={inTrouble.length > 0 ? TriangleAlert : Folders}
        iconClass={inTrouble.length > 0 ? "text-destructive" : undefined}
        label={folders}
        aria-haspopup="dialog"
        aria-expanded={isExpanded}
        // What is open is in there.
        aria-current={place && !isHome && !isInPromotions && !isInScheduled ? "true" : undefined}
        onClick={onShowFolders}
      />
      <div className="mt-auto">
        <UserCorner
          isIcon
          onShowSettings={onShowSettings}
          onShowShortcuts={onShowShortcuts}
          onAskUser={onAskUser}
        />
      </div>
    </div>
  );
}

function HomeButton({
  accounts,
  home,
  isOpen,
  onClick,
}: {
  accounts: readonly AccountView[];
  home: Place;
  isOpen: boolean;
  onClick: () => void;
}) {
  const { t } = useI18n();
  const inboxes = useInboxes(accounts);
  const unread =
    home.kind === "folder"
      ? home.folder.unread
      : inboxes.reduce((sum, inbox) => sum + inbox.unread, 0);
  const name =
    home.kind !== "folder"
      ? t("accounts.allInboxes")
      : home.folder.role
        ? t(`role.${home.folder.role}`)
        : home.folder.name;
  return (
    <RailButton
      icon={Inbox}
      label={unread > 0 ? t("accounts.withUnread", { name, count: unread }) : name}
      aria-current={isOpen ? "page" : undefined}
      onClick={onClick}
    >
      {unread > 0 && (
        <span
          aria-hidden
          data-unread=""
          className="absolute top-1.5 right-1.5 size-2 rounded-full bg-ground-primary"
        />
      )}
    </RailButton>
  );
}

function RailButton({
  icon: Icon,
  iconClass,
  label,
  className,
  children,
  "aria-current": current,
  ...props
}: {
  icon: LucideIcon;
  iconClass?: string;
  label: string;
} & ComponentProps<typeof Button>) {
  return (
    <Button
      variant="ghost"
      size="icon"
      title={label}
      {...props}
      aria-label={label}
      aria-current={current}
      data-pane-focus={current ? "" : undefined}
      className={cn("relative size-10", current && "bg-selected hover:bg-selected", className)}
    >
      <Icon aria-hidden className={iconClass} />
      {children}
    </Button>
  );
}
