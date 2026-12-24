// A page that shows one card instead of mail: locked, cannot be opened, an error, no account yet
// (DESIGN.md section 15.16). It is also there when something is broken, so it moves nothing and knows
// nothing. What moves the card is in `card-motion.ts`.
import type { ReactNode, Ref } from "react";

import bird from "@/assets/bird.png";
import { TopBar } from "@/components/window-chrome";

export function StatePage({
  title,
  about,
  isAlert = false,
  card,
  below,
  children,
}: {
  title: string;
  /** Below the title. */
  about?: ReactNode;
  /** Whether the title and what is below it are read out at once. */
  isAlert?: boolean;
  card?: Ref<HTMLDivElement>;
  /** At the bottom of the window. */
  below?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="on-ground flex h-full flex-col bg-ground">
      <TopBar />
      {/* `F6` gets here if there are other panes. The padding at the bottom is also the room that a card
          on its way in needs, or a scroll bar would show up. */}
      <main
        data-pane=""
        tabIndex={-1}
        className="relative flex min-h-0 flex-1 overflow-y-auto px-6 pt-2 pb-8 -outline-offset-2"
      >
        <div className="m-auto flex w-100 max-w-full flex-col items-center gap-4">
          <img src={bird} alt="" width={64} height={54} draggable={false} className="h-13.5" />
          {/* Not `space-y`, which leaves room for what is hidden. Only texts are centred here, because dialogs that are opened inside would inherit it. */}
          <div
            ref={card}
            className="on-card flex w-full flex-col gap-4 rounded-sheet bg-background p-7 wrap-anywhere"
          >
            <div role={isAlert ? "alert" : undefined} className="space-y-1 text-center">
              <h1 className="text-lg font-semibold">{title}</h1>
              {about && <p className="text-balance text-muted-foreground">{about}</p>}
            </div>
            {children}
          </div>
        </div>
      </main>
      {below}
    </div>
  );
}
