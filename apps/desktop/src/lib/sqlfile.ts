/** Query tabs saved to and opened from `.sql` files.
 *
 *  The same rule as `save.ts` (security review TAURI-01): the WebView never
 *  supplies a path. The panels run in Rust, which keeps the chosen path and
 *  hands back an opaque `handle`. A tab holds the handle and the file's name;
 *  Save with a handle writes only to the file behind it. Handles last for the
 *  session — after a restart none is known, and Save asks for a place again.
 */

import { invoke } from "@tauri-apps/api/core";
import { errText } from "./text";

export type SavedFile = { handle: string; name: string };
export type OpenedFile = SavedFile & { text: string };

/** The start of the error for a handle the backend does not know
 *  (`sql_files::UNKNOWN_HANDLE`). */
export const UNKNOWN_HANDLE = "This file is not known to TupleNest any more";

/** The events a file dropped on the window arrives on (`sql_files.rs`). */
export const DROPPED_EVENT = "sql-file:dropped";
export const DROP_ERROR_EVENT = "sql-file:drop-error";

/** Write to the tab's file. Rejects for a handle the backend does not know. */
export function saveSqlFile(handle: string, contents: string): Promise<SavedFile> {
  return invoke<SavedFile>("sql_file_save", { handle, contents });
}

/** The save panel, then the write. Null when the user cancelled. */
export function saveSqlFileAs(defaultName: string, contents: string): Promise<SavedFile | null> {
  return invoke<SavedFile | null>("sql_file_save_as", { defaultName, contents });
}

/** The open panel, then the read. Null when the user cancelled. */
export function openSqlFile(): Promise<OpenedFile | null> {
  return invoke<OpenedFile | null>("sql_file_open");
}

/**
 * Save: to the tab's file when it has one, else through the panel.
 *
 * A handle the backend no longer knows (the tab outlived a restart, or the
 * handle is simply wrong) falls back to the panel rather than failing: the
 * user asked to save, and a place to save to is one question away.
 */
export async function saveTab(
  tab: { name: string; sql: string; file?: string },
  opts: { saveAs?: boolean } = {},
): Promise<SavedFile | null> {
  if (tab.file && !opts.saveAs) {
    try {
      return await saveSqlFile(tab.file, tab.sql);
    } catch (e) {
      if (!errText(e).startsWith(UNKNOWN_HANDLE)) throw e;
    }
  }
  return saveSqlFileAs(tab.name, tab.sql);
}
