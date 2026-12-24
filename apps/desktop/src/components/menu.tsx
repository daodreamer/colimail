// A small menu of actions, opened by a button or by a click with the other mouse button.
import { moveBetweenButtons, Popover, type Place } from "./popover";

export type MenuItem = {
  label: string;
  /** Says more than the label to those who do not see where the menu belongs. */
  name?: string;
  onChoose: () => void;
};

export type MenuPlace = Place;

/** It is open as long as it is rendered. The focus returns to where it was when it closes. */
export function Menu({
  label,
  items,
  place,
  onClose,
}: {
  label: string;
  items: readonly MenuItem[];
  place: MenuPlace;
  onClose: () => void;
}) {
  return (
    <Popover
      role="menu"
      label={label}
      place={place}
      className="min-w-36"
      onKeyDown={(event, element) => moveBetweenButtons(event, element)}
      onClose={onClose}
    >
      {items.map((item) => (
        <button
          key={item.label}
          type="button"
          role="menuitem"
          aria-label={item.name}
          tabIndex={-1}
          className="block w-full rounded-item px-3 py-1.5 text-left -outline-offset-2 hover:bg-accent focus:bg-accent"
          onClick={() => {
            onClose();
            item.onChoose();
          }}
        >
          {item.label}
        </button>
      ))}
    </Popover>
  );
}
