// The main window: folders, messages and the reading pane side by side.
import { useInfiniteQuery } from "@tanstack/react-query";
import { useCallback, useEffect, useMemo, useState } from "react";

import { actionSyncNow, queryMessages } from "./api";
import type { Cursor } from "./bindings/Cursor";
import type { FolderView } from "./bindings/FolderView";
import type { MessageRow } from "./bindings/MessageRow";
import { SettingsBar } from "./components/settings-bar";
import { ShortcutHelp } from "./components/shortcut-help";
import { clampWidth, Splitter } from "./components/splitter";
import { useI18n } from "./i18n";
import { MessageList } from "./panes/MessageList";
import { ReadingPane } from "./panes/ReadingPane";
import { Sidebar } from "./panes/Sidebar";
import { keys } from "./queries";
import { updateSettings, useSettings } from "./settings";
import { movePaneFocus, useShortcuts } from "./shortcuts";

// The reading pane keeps at least this much room when the other two grow.
const MIN_READER = 320;
const SIDEBAR = { min: 160, max: 480 };
const LIST = { min: 240, max: 800 };

function useViewportWidth(): number {
  const [width, setWidth] = useState(() => window.innerWidth);
  useEffect(() => {
    const update = () => setWidth(window.innerWidth);
    window.addEventListener("resize", update);
    return () => window.removeEventListener("resize", update);
  }, []);
  return width;
}

type Selection = { folder: FolderView | null; messageId: number | null };

export function Shell() {
  const { t } = useI18n();
  const settings = useSettings();
  const viewport = useViewportWidth();
  // What fits now, without changing the setting: the window may grow again.
  const sidebarMax = Math.min(SIDEBAR.max, viewport - LIST.min - MIN_READER);
  const sidebarWidth = clampWidth(settings.sidebarWidth, SIDEBAR.min, sidebarMax);
  const listMax = Math.min(LIST.max, viewport - sidebarWidth - MIN_READER);
  const listWidth = clampWidth(settings.listWidth, LIST.min, listMax);

  const [{ folder, messageId }, setSelection] = useState<Selection>({
    folder: null,
    messageId: null,
  });
  const [helpOpen, setHelpOpen] = useState(false);

  const selectFolder = useCallback((next: FolderView) => {
    setSelection((current) => ({
      folder: next,
      messageId: current.folder?.id === next.id ? current.messageId : null,
    }));
  }, []);
  const selectMessage = (id: number) => setSelection((current) => ({ ...current, messageId: id }));

  const folderId = folder?.id ?? null;
  const messages = useInfiniteQuery({
    queryKey: keys.messages(folderId ?? -1),
    queryFn: ({ pageParam }) => queryMessages(folderId as number, pageParam),
    initialPageParam: null as Cursor | null,
    getNextPageParam: (page) => page.next,
    enabled: folderId !== null,
  });
  const rows = useMemo(() => messages.data?.pages.flatMap((page) => page.rows) ?? [], [messages.data]);
  const selectedRow = rows.find((row) => row.id === messageId);

  const step = (offset: 1 | -1) => {
    if (rows.length === 0) {
      return;
    }
    const index = rows.findIndex((row) => row.id === messageId);
    const next = index === -1 ? 0 : Math.min(Math.max(index + offset, 0), rows.length - 1);
    selectMessage((rows[next] as MessageRow).id);
  };

  useShortcuts({
    help: () => setHelpOpen(true),
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
    nextMessage: () => step(1),
    previousMessage: () => step(-1),
    syncNow: () => {
      if (folder) {
        void actionSyncNow(folder.accountId).catch(() => {});
      }
    },
  });

  return (
    <div className="flex h-full">
      <aside
        data-pane=""
        tabIndex={-1}
        aria-label={t("accounts.label")}
        className="flex shrink-0 flex-col bg-sidebar outline-none"
        style={{ width: sidebarWidth }}
      >
        <Sidebar folderId={folderId} onSelectFolder={selectFolder} />
        <SettingsBar onShowShortcuts={() => setHelpOpen(true)} />
      </aside>
      <Splitter
        label={t("splitter.sidebar")}
        width={sidebarWidth}
        min={SIDEBAR.min}
        max={sidebarMax}
        onChange={(width) => updateSettings({ sidebarWidth: width })}
      />
      <section
        data-pane=""
        tabIndex={-1}
        aria-label={t("list.label")}
        className="flex shrink-0 flex-col outline-none"
        style={{ width: listWidth }}
      >
        <MessageList
          folderChosen={folder !== null}
          messages={messages}
          rows={rows}
          selectedId={messageId}
          onSelect={(row) => selectMessage(row.id)}
          onStep={step}
        />
      </section>
      <Splitter
        label={t("splitter.list")}
        width={listWidth}
        min={LIST.min}
        max={listMax}
        onChange={(width) => updateSettings({ listWidth: width })}
      />
      <main
        data-pane=""
        tabIndex={-1}
        aria-label={t("reader.label")}
        className="flex min-w-0 flex-1 flex-col outline-none"
      >
        <ReadingPane row={selectedRow} />
      </main>
      <ShortcutHelp open={helpOpen} onClose={() => setHelpOpen(false)} />
    </div>
  );
}
