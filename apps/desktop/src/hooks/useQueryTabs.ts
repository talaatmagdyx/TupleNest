import { useCallback, useEffect, useRef, useState } from "react";
import type { QueryTab } from "../editor/TabsBar";

/**
 * The open query tabs and which one is active.
 *
 * Extracted from App so the invariants can be stated and tested: the active
 * index always points at a real tab, closing the last tab leaves a usable
 * editor rather than an empty screen, and `dirty` means "edited since it was
 * loaded" rather than "has text in it".
 */
export type QueryTabs = {
  tabs: QueryTab[];
  activeTab: number;
  activeSql: string;
  setActiveTab: (i: number) => void;
  /** Replace the active tab's SQL. `markClean` for text the app loaded itself
   *  (a history entry, a generated script) rather than text the user typed. */
  setActiveSql: (sql: string, opts?: { markClean?: boolean }) => void;
  newTab: (init?: { name?: string; sql?: string; dirty?: boolean }) => void;
  /** Open several tabs at the end, in order, and focus the first of them. */
  newTabs: (inits: { name: string; sql: string; dirty?: boolean }[]) => void;
  closeTab: (i: number) => void;
  closeTabById: (id: string) => void;
  /** Rename tab `i`. The name is taken as given; validate it first
   *  (lib/tabname). */
  renameTab: (i: number, name: string) => void;
  /** The tab with this id was written to a file: link it, name it after the
   *  file, and take `sql` as the saved text, so dirty clears. */
  markSaved: (id: string, file: { handle: string; name: string }, sql: string) => void;
  /** A file read from disk: focus the tab already linked to it, or open a new
   *  one. Returns true when it was already open. */
  openFile: (file: { handle: string; name: string; text: string }) => boolean;
  /** Replace every tab with ones reopened after a restart (lib/opentabs).
   *  New ids, no file handles; `wasFile` marks the ones that had a file. */
  restore: (tabs: { name: string; sql: string; dirty: boolean; wasFile: boolean }[], active: number) => void;
  setTabs: React.Dispatch<React.SetStateAction<QueryTab[]>>;
};

/** Dirty for a tab linked to a file: the text differs from what was last
 *  saved or opened. A tab with no file keeps the older meaning, "edited since
 *  it was loaded or run". */
export const fileDirty = (t: QueryTab, sql: string): boolean => t.savedSql !== undefined && sql !== t.savedSql;

let seq = 0;
/** Monotonic, process-local. Not persisted: a tab reopened after a restart
 *  (lib/opentabs) gets a new id, and never its old file handle. */
export const tabId = (): string => `tab-${++seq}`;

export const FIRST_TAB: QueryTab = {
  id: "tab-0",
  name: "untitled-1.sql",
  sql: "select now(), version()",
  dirty: false,
};

export function useQueryTabs(initial: QueryTab[] = [FIRST_TAB]): QueryTabs {
  const [tabs, setTabs] = useState<QueryTab[]>(initial);
  const [activeTab, setActiveTabRaw] = useState(0);
  const untitledSeq = useRef(initial.length + 1);

  /** Never let the index point past the end — a stale index renders nothing
   *  and the app looks broken rather than merely wrong. */
  const setActiveTab = useCallback((i: number) => {
    setTabs((ts) => {
      setActiveTabRaw(Math.max(0, Math.min(i, ts.length - 1)));
      return ts;
    });
  }, []);

  const setActiveSql = useCallback(
    (sql: string, opts?: { markClean?: boolean }) => {
      setTabs((ts) => {
        if (ts.length === 0) return [{ ...FIRST_TAB, sql }];
        const out = [...ts];
        const cur = out[activeTab];
        // A file tab is dirty exactly when it differs from the file, however
        // the text got there; typing it back to the saved text clears it.
        const dirty = cur.savedSql !== undefined ? fileDirty(cur, sql) : !opts?.markClean;
        out[activeTab] = { ...cur, sql, dirty };
        return out;
      });
    },
    [activeTab],
  );

  const newTab = useCallback((init?: { name?: string; sql?: string; dirty?: boolean }) => {
    // One setTabs, not two. The previous version called setTabs twice and read
    // `ts.length` from the *stale* first closure to pick the active index,
    // which selected the wrong tab whenever React batched the updates.
    setTabs((ts) => {
      const next = [
        ...ts,
        {
          id: tabId(),
          name: init?.name ?? `untitled-${untitledSeq.current++}.sql`,
          sql: init?.sql ?? "",
          dirty: init?.dirty ?? false,
        },
      ];
      setActiveTabRaw(next.length - 1);
      return next;
    });
  }, []);

  const newTabs = useCallback((inits: { name: string; sql: string; dirty?: boolean }[]) => {
    if (inits.length === 0) return;
    // One setTabs for all of them, for the reason `newTab` gives.
    setTabs((ts) => {
      const added = inits.map((t) => ({ id: tabId(), name: t.name, sql: t.sql, dirty: t.dirty ?? false }));
      setActiveTabRaw(ts.length);
      return [...ts, ...added];
    });
  }, []);

  const closeTab = useCallback((i: number) => {
    setTabs((ts) => {
      const next = ts.filter((_, x) => x !== i);
      // Closing the last one is allowed to leave none. This used to re-seed a
      // blank tab so the screen was never empty, which quietly made the app's
      // own empty state unreachable — and that state is the better answer: it
      // says what happened and offers the way back, where a blank untitled tab
      // just looks like the close silently failed.
      setActiveTabRaw((a) => Math.max(0, Math.min(a >= i ? a - 1 : a, next.length - 1)));
      return next;
    });
  }, []);

  /** Close the tab with this id, wherever it is now. For a close that waited
   *  on a dialog, during which the tabs may have moved. */
  const closeTabById = useCallback((id: string) => {
    setTabs((ts) => {
      const i = ts.findIndex((t) => t.id === id);
      if (i === -1) return ts;
      const next = ts.filter((_, x) => x !== i);
      setActiveTabRaw((a) => Math.max(0, Math.min(a >= i ? a - 1 : a, next.length - 1)));
      return next;
    });
  }, []);

  const renameTab = useCallback((i: number, name: string) => {
    setTabs((ts) => (ts[i] ? ts.map((t, x) => (x === i ? { ...t, name } : t)) : ts));
  }, []);

  const markSaved = useCallback((id: string, file: { handle: string; name: string }, sql: string) => {
    setTabs((ts) =>
      ts.map((t) =>
        t.id === id
          ? { ...t, file: file.handle, name: file.name, savedSql: sql, dirty: t.sql !== sql, wasFile: undefined }
          : t,
      ),
    );
  }, []);

  // Read through a ref so `openFile` can answer "was it open?" synchronously
  // without depending on `tabs` (and changing identity on every keystroke).
  // Synced in an effect: writing a ref during render is what the compiler
  // lint refuses, for good reason.
  const tabsRef = useRef(tabs);
  useEffect(() => {
    tabsRef.current = tabs;
  }, [tabs]);

  const openFile = useCallback((file: { handle: string; name: string; text: string }) => {
    const at = tabsRef.current.findIndex((t) => t.file === file.handle);
    if (at !== -1) {
      setActiveTabRaw(at);
      return true;
    }
    setTabs((ts) => {
      const next = [
        ...ts,
        { id: tabId(), name: file.name, sql: file.text, dirty: false, file: file.handle, savedSql: file.text },
      ];
      setActiveTabRaw(next.length - 1);
      return next;
    });
    return false;
  }, []);

  const restore = useCallback(
    (inits: { name: string; sql: string; dirty: boolean; wasFile: boolean }[], active: number) => {
      if (inits.length === 0) return;
      setTabs(
        inits.map((t) => ({
          id: tabId(),
          name: t.name,
          sql: t.sql,
          dirty: t.dirty,
          ...(t.wasFile ? { wasFile: true } : {}),
        })),
      );
      setActiveTabRaw(Math.max(0, Math.min(active, inits.length - 1)));
      // The next untitled tab is numbered past every reopened one, so ⌘T
      // does not open a second `untitled-2.sql`.
      const top = Math.max(0, ...inits.map((t) => Number(/^untitled-(\d+)\.sql$/.exec(t.name)?.[1] ?? 0)));
      untitledSeq.current = Math.max(untitledSeq.current, top + 1);
    },
    [],
  );

  return {
    tabs,
    activeTab,
    activeSql: tabs[activeTab]?.sql ?? "",
    setActiveTab,
    setActiveSql,
    newTab,
    newTabs,
    closeTab,
    closeTabById,
    renameTab,
    markSaved,
    openFile,
    restore,
    setTabs,
  };
}
