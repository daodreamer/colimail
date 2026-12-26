// A small menu of actions, opened by a button or by a click with the other mouse button.
import { Fragment } from "react";

import { moveBetweenButtons, Popover, type Place } from "./popover";

export type MenuItem = {
  label: string;
  /** Says more than the label to those who do not see where the menu belongs. */
  name?: string;
  /** It is there, but cannot be used now. */
  isDisabled?: boolean;
  /** There is a line above it. */
  startsGroup?: boolean;
  onChoose: () => void;
};

export type MenuPlace = Place;

/** It is open as long as it is rendered. The focus returns to where it was when it closes. */
export function Menu({
  label,
  items,
  place,
  about,
  onClose,
}: {
  label: string;
  items: readonly MenuItem[];
  place: MenuPlace;
  /** What it is about, if that is not where it is rendered. */
  about?: Element;
  onClose: () => void;
}) {
  return (
    <Popover
      role="menu"
      label={label}
      place={place}
      about={about}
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
            className="block w-full rounded-item px-3 py-1.5 text-left -outline-offset-2 enabled:hover:bg-accent focus:bg-accent disabled:text-muted-foreground disabled:opacity-60"
            onClick={() => {
              onClose();
              item.onChoose();
            }}
          >
            {item.label}
          </button>
        </Fragment>
      ))}
    </Popover>
  );
}
