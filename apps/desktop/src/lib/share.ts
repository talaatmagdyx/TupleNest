/**
 * Sharing a workspace: the shapes the `profiles_*` and `workspace_folder_*`
 * commands answer with (apps/desktop/src-tauri/src/share). Every file and
 * folder is chosen in a native panel the backend runs: nothing here ever
 * names a path.
 */
import type { ConnectionRecord } from "../ipc/types";
import { engineOf } from "./engine";

export type ImportStatus = "new" | "exists" | "invalid";

/** One profile of a previewed profiles file. */
export type ProfilePreviewRow = {
  index: number;
  name: string;
  engine: string;
  environment: string | null;
  target: string;
  ssh: boolean;
  status: ImportStatus;
  error: string | null;
};

export type ProfilesPreview = { token: string; file: string; rows: ProfilePreviewRow[] };

export type FolderSetting = { enabled: boolean; path: string | null };

export type FolderStatus = { setting: FolderSetting; written: number; errors: string[] };

export type FolderPreviewRow = {
  index: number;
  kind: "query" | "notebook";
  file: string;
  name: string;
  detail: string;
  status: ImportStatus;
  error: string | null;
};

export type FolderPreview = { token: string; folder: string; rows: FolderPreviewRow[] };

export type FolderImported = { queries: number; notebooks: number; errors: string[] };

/** What each previewed row will do: import it (keeping both on a name
 *  clash) or skip it. */
export type RowChoice = "import" | "skip";

/** The default for a row: new and clashing rows are imported (a clash keeps
 *  both, with " (imported)" after the new one's name); invalid rows never. */
export function defaultChoice(status: ImportStatus): RowChoice {
  return status === "invalid" ? "skip" : "import";
}

/** The indexes to send to an `*_import_apply`. */
export function chosenIndexes(rows: { index: number; status: ImportStatus }[], choices: Record<number, RowChoice>): number[] {
  return rows
    .filter((r) => r.status !== "invalid" && (choices[r.index] ?? defaultChoice(r.status)) === "import")
    .map((r) => r.index);
}

/** Is this an imported server profile whose password was never entered?
 *  Its first connect opens the editor to ask for one. */
export function needsPassword(c: ConnectionRecord): boolean {
  if (engineOf(c.engine) !== "postgres" || c.secretRef) return false;
  if (!c.optionsJson) return false;
  try {
    const o = JSON.parse(c.optionsJson) as unknown;
    return typeof o === "object" && o !== null && (o as Record<string, unknown>).askPassword === true;
  } catch {
    return false;
  }
}
