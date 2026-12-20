// Which messages of a list are chosen. Messages are known by their ID, so the choice survives
// messages arriving or leaving during a sync; positions are only remembered to move from.

export type Selection = {
  ids: ReadonlySet<number>;
  /** The message shown in the reading pane, which the keyboard moves from. */
  active: { id: number; index: number } | null;
  /** Where a range chosen with Shift starts. */
  anchor: number | null;
};

export const empty: Selection = { ids: new Set(), active: null, anchor: null };

/** Chooses one message alone, as a plain click or arrow key does. */
export function only(id: number, index: number): Selection {
  return { ids: new Set([id]), active: { id, index }, anchor: index };
}

/** Adds a message to the choice or takes it out, as Ctrl+click does. */
export function toggle(selection: Selection, id: number, index: number): Selection {
  const ids = new Set(selection.ids);
  if (ids.has(id)) {
    ids.delete(id);
    // The reading pane keeps showing a message that is still chosen.
    const active =
      selection.active?.id === id ? null : selection.active;
    return { ids, active, anchor: index };
  }
  ids.add(id);
  return { ids, active: { id, index }, anchor: index };
}

/** The positions from the anchor to `index`, both included, in list order. */
export function rangeFrom(selection: Selection, index: number): { from: number; to: number } {
  const anchor = selection.anchor ?? selection.active?.index ?? index;
  return { from: Math.min(anchor, index), to: Math.max(anchor, index) };
}

/** Chooses the messages of a range, keeping the anchor, as Shift+click does. */
export function range(
  selection: Selection,
  ids: readonly number[],
  active: { id: number; index: number },
): Selection {
  return { ids: new Set(ids), active, anchor: selection.anchor ?? active.index };
}

/** Updates where the active message is, after the list changed around it. */
export function relocate(selection: Selection, indexOf: (id: number) => number | undefined) {
  if (!selection.active) {
    return selection;
  }
  const index = indexOf(selection.active.id);
  if (index === undefined || index === selection.active.index) {
    return selection;
  }
  const shift = index - selection.active.index;
  return {
    ...selection,
    active: { id: selection.active.id, index },
    anchor: selection.anchor === null ? null : selection.anchor + shift,
  };
}
