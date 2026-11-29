/** The open tabs, kept so they reopen after a restart.
 *
 *  The snapshot lives in the local workspace store (`open_tabs.rs`), not in
 *  WebView storage, and the store holds it to its caps (50 tabs, 5 MB). It
 *  keeps names, text (unsaved text too, as typed), dirty state, whether a tab
 *  had been linked to a file, and the active tab. Never a file handle or a
 *  path, never results, connections or transactions.
 */

import { invoke } from "@tauri-apps/api/core";
import type { QueryTab } from "../editor/TabsBar";

export type OpenTab = { name: string; sql: string; dirty: boolean; wasFile: boolean };
export type OpenTabs = { tabs: OpenTab[]; active: number; dropped?: number };
export type OpenTabsSaved = { saved: boolean; kept: number; dropped: number };

/** How long after the last change the snapshot is written. */
export const SAVE_DEBOUNCE_MS = 1000;

export const loadOpenTabs = () => invoke<OpenTabs | null>("open_tabs_load");
export const saveOpenTabs = (snapshot: OpenTabs) => invoke<OpenTabsSaved>("open_tabs_save", { snapshot });
export const getRestoreTabs = () => invoke<boolean>("restore_tabs_get");
/** Off also deletes the saved tabs. */
export const setRestoreTabs = (on: boolean) => invoke<void>("restore_tabs_set", { on });

export function toSnapshot(tabs: QueryTab[], active: number): OpenTabs {
  return {
    tabs: tabs.map((t) => ({ name: t.name, sql: t.sql, dirty: t.dirty, wasFile: t.file !== undefined || !!t.wasFile })),
    active: Math.max(0, Math.min(active, tabs.length - 1)),
  };
}

/** A snapshot is trusted no further than its shape: a field of the wrong
 *  type drops the whole thing rather than half-restoring it. */
export function isSnapshot(s: unknown): s is OpenTabs {
  if (!s || typeof s !== "object") return false;
  const o = s as Record<string, unknown>;
  return (
    Array.isArray(o.tabs) &&
    o.tabs.length > 0 &&
    typeof o.active === "number" &&
    o.tabs.every(
      (t) =>
        t &&
        typeof t === "object" &&
        typeof (t as OpenTab).name === "string" &&
        typeof (t as OpenTab).sql === "string",
    )
  );
}

/** The app's own starting state: one untitled tab with the starter text,
 *  untouched. Restoring it would only hide the Welcome screen. */
export function isPristine(s: OpenTabs, first: QueryTab): boolean {
  return s.tabs.length === 1 && s.tabs[0].name === first.name && s.tabs[0].sql === first.sql && !s.tabs[0].dirty;
}
