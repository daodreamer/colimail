// Moves elements with springs. An animation starts at the current position and speed, so another
// one can take over at any moment. It is only decoration: the document is already in its final
// state.
//
// It writes `transform`, `opacity`, `height` and `width` as inline styles, so nothing else may set those of
// the same element.

/** Offsets, height and width in pixels, the scale, and the opacity. */
export type Pose = { x?: number; y?: number; s?: number; o?: number; h?: number; w?: number };

export type Spring = {
  /** The response in seconds: roughly how long it takes to arrive. */
  r?: number;
  /** The damping. 1 does not bounce, and smaller values bounce more. */
  d?: number;
  /** In seconds. Until then, what already moves goes on as before. */
  wait?: number;
  /** The speed with which a finger or the mouse has let go, per second. */
  v?: Pose;
  /**
   * Called once when the element has arrived, but not if another `to` or `set` has taken over
   * or the element is gone. Nothing important may depend on it.
   */
  onRest?: () => void;
};

/** The only springs there are. Components do not make up numbers. */
export const springs = {
  /** What is chosen moves on, as in a segmented control. */
  slide: { r: 0.3, d: 1 },
  /** Another message comes in. */
  enter: { r: 0.36, d: 1 },
  /** A list closes a gap, and everything else. */
  settle: { r: 0.38, d: 1 },
  /** The card at the front of a conversation. */
  front: { r: 0.42, d: 0.86 },
  /** The other cards of a conversation, and folders that fold. */
  fan: { r: 0.42, d: 0.92 },
  /** A sheet comes up and the window steps back. */
  sheet: { r: 0.46, d: 0.92 },
  /** A sheet goes down, a row slides away. */
  leave: { r: 0.4, d: 1 },
  /** A sheet that was pulled down, but not far enough, goes back up. */
  back: { r: 0.4, d: 0.86 },
  /** An archived message flies away. */
  fly: { r: 0.52, d: 1 },
  /** That message fades on its way. */
  vanish: { r: 0.22, d: 1 },
  /** Menus and dialogs appear, buttons and stars bounce. */
  pop: { r: 0.28, d: 0.85 },
  /** A dialog fades. */
  dismiss: { r: 0.2, d: 1 },
  /** The card of the locked window says no. */
  shake: { r: 0.25, d: 0.35 },
} as const satisfies Record<string, Spring>;

type Key = keyof Pose;
const KEYS = ["x", "y", "s", "o", "h", "w"] as const satisfies readonly Key[];

/**
 * Closer to the target than this, and slower than twelve times this per second, counts as
 * arrived.
 */
const FINE: Readonly<Record<Key, number>> = { x: 0.3, y: 0.3, s: 0.0005, o: 0.004, h: 0.3, w: 0.3 };
const FINE_SPEED = 12;
/** Limits late frames, so that nothing jumps. */
const LONGEST_FRAME = 0.034;
/** Larger steps would make fast springs inaccurate. */
const LONGEST_STEP = 0.004;
const FADE_MS = 120;
/** The styles that the page would otherwise decide about. */
const SIZES = { h: "height", w: "width" } as const;
const isSize = (key: Key): key is keyof typeof SIZES => key in SIZES;

type Course = { target: number; r: number; d: number };
/** One property of an element. */
type Part = {
  at: number;
  speed: number;
  course: Course;
  isMoving: boolean;
  /** What takes over after `wait` seconds. */
  next: (Course & { wait: number; speed: number | undefined }) | null;
};
type State = { parts: Map<Key, Part>; onRest: (() => void) | undefined };

const states = new WeakMap<HTMLElement, State>();
/** The elements that move or are about to. */
const active = new Map<HTMLElement, State>();
/** The request for the next frame, or 0. There is one for all elements. */
let frame = 0;
let last = 0;

function stateOf(element: HTMLElement): State {
  let state = states.get(element);
  if (!state) {
    state = { parts: new Map(), onRest: undefined };
    states.set(element, state);
  }
  return state;
}

const isPending = (part: Part) => part.isMoving || part.next !== null;

function now(element: HTMLElement, key: Key): number {
  const part = states.get(element)?.parts.get(key);
  // Whoever has cleared a size afterwards lets the content decide about it.
  const isOwn = part && (!isSize(key) || isPending(part) || element.style[SIZES[key]] !== "");
  if (isOwn) {
    return part.at;
  }
  if (isSize(key)) {
    return key === "h" ? element.offsetHeight : element.offsetWidth;
  }
  return key === "s" || key === "o" ? 1 : 0;
}

/** The properties that a pose has, with the state of each. */
function partsOf(element: HTMLElement, state: State, pose: Pose): [Part, number, Key][] {
  return KEYS.flatMap((key) => {
    const target = pose[key];
    if (target === undefined) {
      return [];
    }
    const at = now(element, key);
    let part = state.parts.get(key);
    if (!part) {
      part = { at, speed: 0, course: { target: at, r: 1, d: 1 }, isMoving: false, next: null };
      state.parts.set(key, part);
    }
    part.at = at;
    return [[part, target, key] as [Part, number, Key]];
  });
}

function stop(part: Part, at: number): void {
  part.at = at;
  part.speed = 0;
  part.isMoving = false;
  part.next = null;
}

function paint(element: HTMLElement, { parts }: State): void {
  const { style } = element;
  const x = parts.get("x");
  const y = parts.get("y");
  const s = parts.get("s");
  const o = parts.get("o");
  const isBusy = (...some: (Part | undefined)[]) => some.some((part) => part && isPending(part));
  const movesPlace = isBusy(x, y, s);
  const fades = isBusy(o);
  if (x || y || s) {
    const [dx, dy, scale] = [x?.at ?? 0, y?.at ?? 0, s?.at ?? 1];
    // A transform makes a layer, which `position: fixed` inside refers to. So none stays behind.
    const isPlain = !movesPlace && dx === 0 && dy === 0 && scale === 1;
    style.transform = isPlain ? "" : `translate3d(${dx}px, ${dy}px, 0) scale(${scale})`;
  }
  if (o) {
    style.opacity = !fades && o.at === 1 ? "" : String(Math.min(1, Math.max(0, o.at)));
  }
  for (const key of ["h", "w"] as const) {
    const size = parts.get(key);
    // Unless its owner has cleared it since it arrived.
    if (size && (isBusy(size) || style[SIZES[key]] !== "")) {
      style[SIZES[key]] = `${Math.max(0, size.at)}px`;
    }
  }
  style.willChange = [movesPlace && "transform", fades && "opacity"].filter(Boolean).join(", ");
}

/** Lets a property follow its spring for some seconds. */
function follow(part: Part, seconds: number, key: Key): void {
  if (!part.isMoving) {
    return;
  }
  const { target, r, d } = part.course;
  const w = (2 * Math.PI) / r;
  const steps = Math.max(1, Math.ceil(seconds / LONGEST_STEP));
  const step = seconds / steps;
  for (let count = 0; count < steps; count++) {
    part.speed += (-w * w * (part.at - target) - 2 * d * w * part.speed) * step;
    part.at += part.speed * step;
  }
  const isThere = Math.abs(part.at - target) < FINE[key];
  if (isThere && Math.abs(part.speed) < FINE[key] * FINE_SPEED) {
    part.at = target;
    part.speed = 0;
    part.isMoving = false;
  }
}

function begin(part: Part, course: Course, speed: number | undefined): void {
  part.course = course;
  part.speed = speed ?? part.speed;
  part.isMoving = true;
  part.next = null;
}

function advance(part: Part, seconds: number, key: Key): void {
  const { next } = part;
  if (!next) {
    follow(part, seconds, key);
  } else if (next.wait > seconds) {
    next.wait -= seconds;
    follow(part, seconds, key);
  } else {
    follow(part, next.wait, key);
    begin(part, next, next.speed);
    follow(part, seconds - next.wait, key);
  }
}

/** Takes the element out of the loop. What it returns has to be called afterwards. */
function finish(element: HTMLElement, state: State): (() => void) | undefined {
  active.delete(element);
  const { onRest } = state;
  state.onRest = undefined;
  return onRest;
}

/** One that fails must not keep the others from arriving. */
function callAll(callbacks: readonly (() => void)[]): void {
  for (const callback of callbacks) {
    try {
      callback();
    } catch (error) {
      reportError(error);
    }
  }
}

/** Asks for a frame if something moves, and for none otherwise. */
function request(): void {
  if (active.size === 0) {
    cancelAnimationFrame(frame);
    frame = 0;
  } else if (frame === 0) {
    frame = requestAnimationFrame(tick);
  }
}

function tick(time: number): void {
  frame = 0;
  // The time of the frame can be before the call that has started the loop.
  const seconds = Math.min(LONGEST_FRAME, Math.max(0, (time - last) / 1000));
  last = Math.max(last, time);
  const rested: (() => void)[] = [];
  for (const [element, state] of [...active]) {
    if (!element.isConnected) {
      finish(element, state);
      for (const part of state.parts.values()) {
        stop(part, part.at);
      }
      continue;
    }
    for (const [key, part] of state.parts) {
      advance(part, seconds, key);
    }
    paint(element, state);
    if (![...state.parts.values()].some(isPending)) {
      const onRest = finish(element, state);
      if (onRest) {
        rested.push(onRest);
      }
    }
  }
  request();
  // After everything else, because they may start something again.
  callAll(rested);
}

/** Puts everything where it is going to. */
function arrive(element: HTMLElement, state: State): (() => void) | undefined {
  for (const [key, part] of state.parts) {
    if (isPending(part)) {
      stop(part, (part.next ?? part.course).target);
      if (isSize(key)) {
        element.style[SIZES[key]] = `${part.at}px`;
      }
    }
  }
  paint(element, state);
  return finish(element, state);
}

const wantsLess = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

/** Whether nothing should move. A hidden page has no frames, so it would stop on the way. */
export function isStill(): boolean {
  return document.hidden || typeof matchMedia !== "function" || wantsLess();
}

document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    const rested = [...active].map(([element, state]) => arrive(element, state));
    request();
    callAll(rested.filter((onRest) => onRest !== undefined));
  }
});

export const motion = {
  /** Puts an element there at once. What the pose does not mention goes on. */
  set(element: HTMLElement, pose: Pose): void {
    const state = stateOf(element);
    for (const [part, target, key] of partsOf(element, state, pose)) {
      stop(part, target);
      if (isSize(key)) {
        element.style[SIZES[key]] = `${target}px`;
      }
    }
    paint(element, state);
    if (![...state.parts.values()].some(isPending)) {
      finish(element, state);
      request();
    }
  },

  /**
   * Moves an element that the page has just put somewhere else, and its target, by this much,
   * so that it stays where it was seen. It keeps its speed. Usually `to` follows.
   */
  shift(element: HTMLElement, by: Pick<Pose, "x" | "y">): void {
    const state = stateOf(element);
    for (const [part, distance] of partsOf(element, state, by)) {
      part.at += distance;
      part.course = { ...part.course, target: part.course.target + distance };
      if (part.next) {
        part.next = { ...part.next, target: part.next.target + distance };
      }
    }
    paint(element, state);
  },

  /**
   * Lets a new element take over the position, speed and target of the one that it replaces,
   * which must be about to leave the page. Usually `shift` and `to` follow.
   */
  adopt(element: HTMLElement, from: HTMLElement): void {
    const state = stateOf(element);
    state.parts.clear();
    for (const [key, part] of states.get(from)?.parts ?? []) {
      state.parts.set(key, { ...part, next: part.next && { ...part.next } });
    }
    state.onRest = undefined;
    paint(element, state);
    if ([...state.parts.values()].some(isPending)) {
      active.set(element, state);
      request();
    }
  },

  /** Lets an element go there from where it is. What the pose does not mention goes on. */
  to(element: HTMLElement, pose: Pose, spring: Spring = {}): void {
    const { r = springs.settle.r, d = springs.settle.d, wait = 0, v = {}, onRest } = spring;
    const state = stateOf(element);
    const seen = now(element, "o");
    for (const [part, target, key] of partsOf(element, state, pose)) {
      if (wait > 0) {
        part.next = { target, r, d, wait, speed: v[key] };
      } else {
        begin(part, { target, r, d }, v[key]);
      }
    }
    state.onRest = onRest;
    if (isStill()) {
      const done = arrive(element, state);
      const shown = now(element, "o");
      if (shown > seen && !document.hidden && typeof matchMedia === "function") {
        element.animate?.([{ opacity: seen }, { opacity: shown }], FADE_MS);
      }
      request();
      done?.();
      return;
    }
    if (active.size === 0) {
      last = performance.now();
    }
    active.set(element, state);
    paint(element, state);
    request();
  },

  /** Where an element is seen, also while it moves. */
  now,

  /** Whether an element moves up or down, or is about to. */
  isMoving(element: HTMLElement): boolean {
    const part = states.get(element)?.parts.get("y");
    return part !== undefined && isPending(part);
  },
};

/** Calls `step` with every frame and the seconds since the last one, until it returns `false`. */
export function whileFrames(step: (seconds: number) => boolean): void {
  let before = performance.now();
  const next = (time: number) => {
    const seconds = Math.min(LONGEST_FRAME, Math.max(0, (time - before) / 1000));
    before = Math.max(before, time);
    if (step(seconds)) {
      requestAnimationFrame(next);
    }
  };
  requestAnimationFrame(next);
}
