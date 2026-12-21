// The main window: folders, messages and the reading pane side by side.
import { useCallback, useEffect, useRef, useState } from "react";

import { actionSyncNow } from "./api";
import type { FolderView } from "./bindings/FolderView";
import { AddAccount } from "./components/add-account";
import { LinkDialog } from "./components/link-dialog";
import { SettingsBar } from "./components/settings-bar";
import { ShortcutHelp } from "./components/shortcut-help";
import { clampWidth, Splitter } from "./components/splitter";
import { useI18n } from "./i18n";
import { MessageList, type ListHandle, type ListState } from "./panes/MessageList";
import { ReadingPane } from "./panes/ReadingPane";
import { Sidebar } from "./panes/Sidebar";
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

export function Shell() {
  const { t } = useI18n();
  const settings = useSettings();
  const viewport = useViewportWidth();
  // What fits now, without changing the setting: the window may grow again.
  const sidebarMax = Math.min(SIDEBAR.max, viewport - LIST.min - MIN_READER);
  const sidebarWidth = clampWidth(settings.sidebarWidth, SIDEBAR.min, sidebarMax);
  const listMax = Math.min(LIST.max, viewport - sidebarWidth - MIN_READER);
  const listWidth = clampWidth(settings.listWidth, LIST.min, listMax);

  const [folder, setFolder] = useState<FolderView | null>(null);
  const [list, setList] = useState<ListState>({ active: undefined, count: 0 });
  const listHandle = useRef<ListHandle>(null);
  const [helpOpen, setHelpOpen] = useState(false);
  const [isAdding, setAdding] = useState(false);

  const selectFolder = useCallback((next: FolderView) => {
    setFolder(next);
  }, []);
  const folderId = folder?.id ?? null;
  // A new folder starts with nothing chosen.
  useEffect(() => setList({ active: undefined, count: 0 }), [folderId]);

  useShortcuts({
    help: () => setHelpOpen(true),
    nextPane: () => movePaneFocus(1),
    previousPane: () => movePaneFocus(-1),
    nextMessage: () => listHandle.current?.step(1),
    previousMessage: () => listHandle.current?.step(-1),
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
        <Sidebar
          folderId={folderId}
          onSelectFolder={selectFolder}
          onAddAccount={() => setAdding(true)}
        />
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
        {folderId === null ? (
          <p className="p-4 text-muted-foreground">{t("list.noFolder")}</p>
        ) : (
          <MessageList key={folderId} folderId={folderId} handle={listHandle} onChange={setList} />
        )}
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
        <ReadingPane row={list.active} count={list.count} />
      </main>
      <LinkDialog />
      {isAdding && <AddAccount onClose={() => setAdding(false)} />}
      <ShortcutHelp open={helpOpen} onClose={() => setHelpOpen(false)} />
    </div>
  );
}
