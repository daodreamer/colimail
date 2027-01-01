// A small menu of actions, opened by a button or by a click with the other mouse button.
import { Fragment, useId } from "react";

import { moveBetweenButtons, Popover, type Place } from "./popover";

export type MenuItem = {
  label: string;
  /** Comes after the label, at the other end of the line. */
  detail?: string;
  /** Says more than the label to those who do not see where the menu belongs. */
  name?: string;
  /** Visible, but disabled. */
  isDisabled?: boolean;
  /** There is a line above it. */
  startsGroup?: boolean;
  onChoose: () => void;
};

export type MenuPlace = Place;

/** Open as long as it is rendered. Returns the focus when it closes. */
export function Menu({
  label,
  items,
  place,
  about,
  opener,
  note,
  onClose,
}: {
  label: string;
  items: readonly MenuItem[];
  place: MenuPlace;
  /** What it is about, if that is not where it is rendered. */
  about?: Element;
  /** The button that it belongs to, which closes it again. */
  opener?: Element | null;
  /** What the user should know before choosing. */
  note?: string;
  onClose: () => void;
}) {
  const noteId = useId();
  return (
    <Popover
      role="menu"
      label={label}
      place={place}
      about={about}
      opener={opener}
      describedBy={note === undefined ? undefined : noteId}
      focus="button:not(:disabled)"
      className="min-w-36"
      onKeyDown={(event, element) => moveBetweenButtons(event, element)}
      onClose={onClose}
    >
      {items.map((item, index) => (
        <Fragment key={index}>
          {item.startsGroup && <div role="separator" className="mx-3 my-1 border-t" />}
          <button
            type="button"
            role="menuitem"
            aria-label={item.name}
            tabIndex={-1}
            disabled={item.isDisabled}
            className="flex w-full items-baseline justify-between gap-6 rounded-item px-3 py-1.5 text-left -outline-offset-2 enabled:hover:bg-accent focus:bg-accent disabled:text-muted-foreground disabled:opacity-60"
            onClick={() => {
              onClose();
              item.onChoose();
            }}
          >
            {item.label}
            {item.detail !== undefined && (
              <>
                {" "}
                <span className="text-xs text-muted-foreground tabular-nums">{item.detail}</span>
              </>
            )}
          </button>
        </Fragment>
      ))}
      {note !== undefined && (
        <p id={noteId} className="mx-3 mt-1 border-t py-2 text-xs text-muted-foreground">
          {note}
        </p>
      )}
    </Popover>
  );
}
