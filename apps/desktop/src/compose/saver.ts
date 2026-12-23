// Saves what is written, shortly after each change, for as long as the window is open.

/** After the last change, and after the first one if there are always more. */
export const SAVE_DELAY_MS = 500;
export const SAVE_AT_LEAST_MS = 1000;
/** After a failure. */
export const SAVE_AGAIN_MS = 3000;

export type SaveStatus =
  /** Nothing was changed since the start. */
  | { kind: "unchanged" }
  /** There are changes that are only in this window. */
  | { kind: "saving" }
  | { kind: "saved" }
  | { kind: "failed"; error: unknown };

/**
 * One save runs at a time, and the next one has everything that came in the meantime. `read` is only
 * called when it is time, because it can take a while for long texts.
 */
export class Saver<T> {
  private readonly save: (content: T) => Promise<void>;
  private readonly onStatus: (status: SaveStatus) => void;
  private read: (() => T) | null = null;
  /** What is on the disk, as text to compare. */
  private known: string;
  private hasSaved = false;
  private hasFailed = false;
  private isStopped = false;
  /** Why the last save has failed. */
  failure: unknown = null;
  private firstChange: number | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private running: Promise<void> | null = null;

  constructor(
    start: T,
    save: (content: T) => Promise<void>,
    onStatus: (status: SaveStatus) => void,
  ) {
    this.known = JSON.stringify(start);
    this.save = save;
    this.onStatus = onStatus;
  }

  /** Call this after every change. */
  changed(read: () => T): void {
    if (this.isStopped) {
      return;
    }
    this.read = read;
    this.firstChange ??= Date.now();
    this.onStatus({ kind: "saving" });
    const left = this.firstChange + SAVE_AT_LEAST_MS - Date.now();
    this.plan(Math.min(SAVE_DELAY_MS, Math.max(left, 0)));
  }

  /** Saves at once what is not saved yet. Returns whether everything is saved then. */
  async flush(): Promise<boolean> {
    // What is running may be older than the last change.
    await this.running;
    // More changes can come while this waits.
    while (this.read !== null) {
      await this.run();
      if (this.hasFailed) {
        return false;
      }
    }
    return true;
  }

  /** Nothing is saved after this, not even what is waiting. Waits for what is running. */
  async stop(): Promise<void> {
    this.isStopped = true;
    this.read = null;
    clearTimeout(this.timer);
    await this.running;
  }

  private plan(delay: number): void {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      this.timer = undefined;
      void this.run();
    }, delay);
  }

  private run(): Promise<void> {
    if (this.running) {
      // It continues with later changes at its end.
      return this.running;
    }
    clearTimeout(this.timer);
    this.timer = undefined;
    this.running = this.work().finally(() => {
      this.running = null;
    });
    return this.running;
  }

  private async work(): Promise<void> {
    const { read } = this;
    if (read === null) {
      return;
    }
    this.read = null;
    this.firstChange = null;
    this.hasFailed = false;
    try {
      const content = read();
      const text = JSON.stringify(content);
      if (text !== this.known) {
        await this.save(content);
        this.known = text;
        this.hasSaved = true;
      }
    } catch (error) {
      this.hasFailed = true;
      this.failure = error;
      if (!this.isStopped) {
        // Unless there is something newer.
        this.read ??= read;
        this.onStatus({ kind: "failed", error });
        this.plan(SAVE_AGAIN_MS);
      }
      return;
    }
    if (this.isStopped) {
      return;
    }
    if (this.read === null) {
      this.onStatus({ kind: this.hasSaved ? "saved" : "unchanged" });
    } else if (this.timer === undefined) {
      // Its time came while this was running.
      this.plan(0);
    }
  }
}
