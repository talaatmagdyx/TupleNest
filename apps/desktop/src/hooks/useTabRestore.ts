import { useCallback, useEffect, useRef, useState } from "react";
import type { QueryTab } from "../editor/TabsBar";
import { FIRST_TAB } from "./useQueryTabs";
import {
  SAVE_DEBOUNCE_MS,
  getRestoreTabs,
  isPristine,
  isSnapshot,
  loadOpenTabs,
  saveOpenTabs,
  setRestoreTabs,
  toSnapshot,
  type OpenTab,
} from "../lib/opentabs";

export type TabRestore = {
  /** The "Reopen tabs after a restart" switch. */
  enabled: boolean;
  /** Turn the switch. Off deletes the saved tabs. */
  setEnabled: (on: boolean) => Promise<void>;
  /** Write the snapshot now, cancelling any pending debounced write. For the
   *  window's close handler. */
  flush: () => Promise<void>;
};

const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;

/**
 * Reopen the tabs the last session left, and keep the snapshot current.
 *
 * On mount: read the switch, then the snapshot, and restore it unless it is
 * the pristine starting tab (which would only hide the Welcome screen) or the
 * user has already started on something. A snapshot that fails to load or
 * has the wrong shape is ignored with a warning; startup never waits on it
 * failing.
 *
 * After that: a write {@link SAVE_DEBOUNCE_MS} after the last change, and
 * `flush` for the close handler. Nothing is written before the load has
 * finished, or the starting tab would overwrite the tabs being restored.
 */
export function useTabRestore(p: {
  tabs: QueryTab[];
  activeTab: number;
  restore: (tabs: OpenTab[], active: number) => void;
  notify: (message: string) => void;
}): TabRestore {
  const { tabs, activeTab, restore, notify } = p;
  const [enabled, setEnabledState] = useState(true);
  const [ready, setReady] = useState(false);

  // Read by the timer and `flush`, which must see the newest tabs without
  // changing identity on every keystroke.
  const latest = useRef({ tabs, activeTab, ready, enabled });
  useEffect(() => {
    latest.current = { tabs, activeTab, ready, enabled };
  }, [tabs, activeTab, ready, enabled]);

  useEffect(() => {
    let live = true;
    void (async () => {
      const on = await getRestoreTabs().catch(() => true);
      if (!live) return;
      setEnabledState(on);
      if (on) {
        const s: unknown = await loadOpenTabs().catch((e: unknown) => {
          console.warn("Could not load the saved tabs; starting fresh.", e);
          return null;
        });
        if (!live) return;
        const cur = latest.current.tabs;
        const untouched = cur.length === 1 && cur[0].id === FIRST_TAB.id && !cur[0].dirty;
        if (s !== null && !isSnapshot(s)) {
          console.warn("Ignoring the saved tabs: not a tab snapshot.");
        } else if (isSnapshot(s) && untouched && !isPristine(s, FIRST_TAB)) {
          restore(
            s.tabs.map((t) => ({ name: t.name, sql: t.sql, dirty: !!t.dirty, wasFile: !!t.wasFile })),
            s.active,
          );
          if (s.dropped) {
            const left = `${plural(s.dropped, "older tab")} ${s.dropped === 1 ? "was" : "were"} not kept`;
            notify(`Reopened ${plural(s.tabs.length, "tab")}; ${left}`);
          }
        }
      }
      setReady(true);
    })();
    return () => {
      live = false;
    };
  }, [restore, notify]);

  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastDropped = useRef(0);
  /** What is on disk as far as this window knows: the snapshot last written,
   *  or the one shown once restoring finished. A write of the same thing is
   *  skipped, so a launch or a close with nothing changed writes nothing. */
  const lastSaved = useRef<string | null>(null);

  const flush = useCallback(async () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    const l = latest.current;
    if (!l.ready || !l.enabled) return;
    const snapshot = toSnapshot(l.tabs, l.activeTab);
    const key = JSON.stringify(snapshot);
    if (key === lastSaved.current) return;
    try {
      const r = await saveOpenTabs(snapshot);
      lastSaved.current = key;
      // Said once when the caps start biting, not on every keystroke after.
      if (r.dropped > 0 && r.dropped !== lastDropped.current) {
        notify(`Only the ${plural(r.kept, "newest tab")} will reopen after a restart`);
      }
      lastDropped.current = r.dropped;
    } catch (e) {
      console.warn("Could not save the open tabs.", e);
    }
  }, [notify]);

  useEffect(() => {
    if (!ready || !enabled) return;
    // The first render after restoring shows what was just read: there is
    // nothing to write yet.
    if (lastSaved.current === null) {
      lastSaved.current = JSON.stringify(toSnapshot(tabs, activeTab));
      return;
    }
    timer.current = setTimeout(() => void flush(), SAVE_DEBOUNCE_MS);
    return () => {
      if (timer.current) clearTimeout(timer.current);
      timer.current = null;
    };
  }, [tabs, activeTab, ready, enabled, flush]);

  const setEnabled = useCallback(
    async (on: boolean) => {
      const was = latest.current.enabled;
      setEnabledState(on);
      latest.current = { ...latest.current, enabled: on };
      try {
        await setRestoreTabs(on);
        lastDropped.current = 0;
        // On again: store the tabs as they are now rather than at the next edit.
        if (on) await flush();
      } catch (e) {
        setEnabledState(was);
        latest.current = { ...latest.current, enabled: was };
        notify(`Could not change the setting: ${String(e)}`.slice(0, 120));
      }
    },
    [flush, notify],
  );

  return { enabled, setEnabled, flush };
}
