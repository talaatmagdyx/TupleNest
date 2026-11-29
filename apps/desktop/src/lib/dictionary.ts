/** The data dictionary export: the backend's commands and what they answer.
 *
 *  Everything happens in Rust (src-tauri/src/dictionary.rs): the listing, the
 *  catalog reads, the document and the save panel. The WebView picks the
 *  options, drives one `dictionary_step` at a time so it can show progress
 *  and stop, and never names a path (security review TAURI-01). No query is
 *  sent: there is no `pg_query` anywhere in this, and no rows are read. */

import { invoke } from "@tauri-apps/api/core";

export type DictionaryFormat = "md" | "html";

export type DictionaryOptions = {
  format: DictionaryFormat;
  /** One schema, or null for the whole database. */
  schema: string | null;
  includeViews: boolean;
};

/** `Begun` in dictionary.rs. */
export type DictionaryBegun = { path: string; total: number; overCap: number };

/** `Stepped` in dictionary.rs. */
export type DictionaryStep = {
  done: number;
  total: number;
  finished: boolean;
  cutBySize: number;
  cancelled: boolean;
};

/** The objects one document holds at most (`OBJECT_CAP`). */
export const DICTIONARY_OBJECT_CAP = 5_000;

export function beginDictionary(o: DictionaryOptions): Promise<DictionaryBegun | null> {
  return invoke<DictionaryBegun | null>("dictionary_begin", {
    format: o.format,
    schema: o.schema,
    includeViews: o.includeViews,
  });
}

export function stepDictionary(): Promise<DictionaryStep> {
  return invoke<DictionaryStep>("dictionary_step");
}

export function abortDictionary(): Promise<void> {
  return invoke<void>("dictionary_abort");
}

const n = (v: number) => v.toLocaleString("en-US");

/** The toast once the file is written: what is in it, and what was cut. */
export function doneMessage(file: string, begun: DictionaryBegun, last: DictionaryStep): string {
  const written = last.done;
  let msg = `Data dictionary saved to ${file}: ${n(written)} ${written === 1 ? "object" : "objects"}.`;
  if (begun.overCap > 0)
    msg += ` ${n(begun.overCap)} more were left out at the ${n(DICTIONARY_OBJECT_CAP)}-object limit.`;
  if (last.cutBySize > 0) msg += ` ${n(last.cutBySize)} were not written: the file reached its size limit.`;
  return msg;
}
