// People that the user may mean while typing an address.
import { queryOptions, useQuery, useQueryClient } from "@tanstack/react-query";
import { X } from "lucide-react";
import { useEffect, useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from "react";
import { createPortal } from "react-dom";

import { actionHideAddress, queryAddresses } from "@/api";
import type { Person } from "@/bindings/Person";
import { useI18n } from "@/i18n";
import { cn } from "@/lib/utils";

import { isValidAddress, parseRecipients } from "./addresses";

/** Room between the list and the edges of the window. */
const EDGE = 8;
const LOWEST = 120;
const WIDEST = 440;

export type Suggestions = {
  /** Handles a key of the field. Returns whether there is nothing left to do for it. */
  onKey: (event: KeyboardEvent) => boolean;
  /** What the field says about the list to screen readers. */
  field: {
    role: "combobox";
    "aria-autocomplete": "list";
    "aria-expanded": boolean;
    "aria-controls": string | undefined;
    "aria-activedescendant": string | undefined;
  };
  id: string;
  people: readonly Person[];
  marked: number;
  choose: (person: Person) => void;
  hide: (person: Person) => void;
};

/**
 * Whether the text is a whole address already. Then nothing is chosen until the user does, so that
 * Enter never replaces it.
 */
function isWhole(text: string): boolean {
  const [first, ...others] = parseRecipients(text);
  return others.length === 0 && first !== undefined && isValidAddress(first.address);
}

export function useSuggestions({
  text,
  accountId,
  excluded,
  isActive,
  onChoose,
  onNobody,
}: {
  /** What is typed. While an input method is composing, that is what was there before. */
  text: string;
  accountId: number;
  /** Who is a recipient already. */
  excluded: readonly string[];
  /** The user is typing here. */
  isActive: boolean;
  onChoose: (person: Person) => void;
  /** Enter was pressed before it was known that nobody is found. */
  onNobody: () => void;
}): Suggestions {
  const id = useId();
  const [mark, setMark] = useState<{ text: string; index: number } | null>(null);
  const [closed, setClosed] = useState<string | null>(null);
  const [hidden, setHidden] = useState<readonly string[]>([]);
  const isAsked = isActive && text.trim() !== "" && closed !== text;
  const query = queryOptions({
    queryKey: ["addresses", text, accountId, excluded, hidden],
    queryFn: () => queryAddresses(text, accountId, [...excluded, ...hidden]),
    gcTime: 0,
    retry: false,
  });
  const client = useQueryClient();
  const { data: found, isPlaceholderData } = useQuery({
    ...query,
    enabled: isAsked,
    // The list does not blink with every letter.
    placeholderData: (before: Person[] | undefined) => before,
  });
  const latest = useRef(text);
  latest.current = text;
  const people = isAsked ? (found ?? []).filter(({ email }) => !hidden.includes(email)) : [];
  const count = people.length;
  const first = isWhole(text) ? -1 : 0;
  const marked = Math.min(mark?.text === text ? mark.index : first, count - 1);

  const choose = (person: Person) => {
    setMark(null);
    onChoose(person);
  };
  const hide = (person: Person) => {
    setHidden((all) => [...all, person.email]);
    // It comes back in the next window if this fails, and the user can do it again.
    void actionHideAddress(person.email).catch(() => {});
  };
  /** The list is still that of what was typed before. */
  const chooseSoon = () => {
    const choose = ([person]: readonly Person[]) => {
      if (latest.current === text) {
        if (person) {
          onChoose(person);
        } else {
          onNobody();
        }
      }
    };
    client.fetchQuery(query).then(choose, () => choose([]));
  };
  const onKey = (event: KeyboardEvent) => {
    const isPlain = !event.shiftKey && !event.ctrlKey && !event.metaKey && !event.altKey;
    const accepts = isPlain && (event.key === "Enter" || event.key === "Tab");
    const isOld = found === undefined || isPlaceholderData;
    if (accepts && isAsked && isOld && first === 0) {
      event.preventDefault();
      chooseSoon();
      return true;
    }
    if (count === 0) {
      return false;
    }
    const person = people[marked];
    const step = { ArrowDown: 1, ArrowUp: -1 }[event.key];
    if (step !== undefined && isPlain) {
      // Before the first one is the text itself.
      const next = marked + step;
      setMark({ text, index: next >= count ? -1 : next < -1 ? count - 1 : next });
    } else if (accepts && person) {
      choose(person);
    } else if (event.key === "Escape") {
      setClosed(text);
    } else if (event.key === "Delete" && event.shiftKey && person) {
      hide(person);
    } else {
      return false;
    }
    event.preventDefault();
    event.stopPropagation();
    return true;
  };
  return {
    onKey,
    field: {
      role: "combobox",
      "aria-autocomplete": "list",
      "aria-expanded": count > 0,
      "aria-controls": count > 0 ? id : undefined,
      "aria-activedescendant": count > 0 && marked >= 0 ? `${id}-${marked}` : undefined,
    },
    id,
    people,
    marked,
    choose,
    hide,
  };
}

/** The list below a line. The focus stays in the field. */
export function SuggestionList({
  suggestions: { id, people, marked, choose, hide },
  below,
}: {
  suggestions: Suggestions;
  below: () => Element | null;
}) {
  const { t } = useI18n();
  const list = useRef<HTMLUListElement>(null);
  const [place, setPlace] = useState({ left: 0, top: 0, width: WIDEST, maxHeight: 0 });
  // The line can get higher while the list is open.
  useLayoutEffect(() => {
    const line = below()?.getBoundingClientRect();
    if (!line) {
      return;
    }
    const lower = window.innerHeight - line.bottom - EDGE - 4;
    const upper = line.top - EDGE - 4;
    const isBelow = lower >= LOWEST || lower >= upper;
    const maxHeight = isBelow ? lower : upper;
    const height = Math.min(list.current?.scrollHeight ?? 0, maxHeight);
    const next = {
      left: line.left,
      top: isBelow ? line.bottom + 4 : line.top - 4 - height,
      width: Math.min(WIDEST, window.innerWidth - line.left - EDGE),
      maxHeight,
    };
    setPlace((now) => (JSON.stringify(now) === JSON.stringify(next) ? now : next));
  });
  useEffect(() => {
    list.current?.children[marked]?.scrollIntoView?.({ block: "nearest" });
  }, [marked]);
  return createPortal(
    <ul
      ref={list}
      id={id}
      role="listbox"
      aria-label={t("recipients.suggestions")}
      className="on-card no-drag fixed z-50 overflow-y-auto rounded-menu border bg-background p-1 text-sm shadow-float"
      style={place}
      // The field keeps the focus.
      onMouseDown={(event) => event.preventDefault()}
    >
      {people.map((person, index) => (
        <li
          key={person.email.toLowerCase()}
          id={`${id}-${index}`}
          role="option"
          aria-selected={index === marked}
          className={cn(
            "group flex min-h-8 items-center gap-2 rounded-item pr-1 pl-3 hover:bg-accent",
            index === marked && "bg-selected hover:bg-selected",
          )}
          onClick={() => choose(person)}
        >
          {/* A long name must not hide the address, which is what counts. */}
          {person.name !== null && <span className="max-w-1/2 truncate">{person.name}</span>}
          <span
            className={cn("min-w-0 flex-1 truncate", person.name !== null && "text-muted-foreground")}
          >
            {person.email}
          </span>
          {/* The keyboard has Shift and Delete for this. */}
          <button
            type="button"
            tabIndex={-1}
            aria-hidden
            title={t("recipients.hide")}
            className="invisible rounded-full p-1.5 text-muted-foreground group-hover:visible hover:text-foreground"
            onClick={(event) => {
              event.stopPropagation();
              hide(person);
            }}
          >
            <X className="size-3.5" />
          </button>
        </li>
      ))}
    </ul>,
    document.body,
  );
}
