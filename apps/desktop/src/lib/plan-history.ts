import { useSyncExternalStore } from "react";

/**
 * The last few plans this session produced, so one can be compared with
 * another ("Compare with…" in the Explain view).
 *
 * Memory only: nothing here is written to disk or sent anywhere, and it is
 * gone when the app quits. A plan can carry literal values from its filters,
 * which is reason enough not to keep it longer than the session that made it.
 *
 * Kept light on purpose — no parser in here. This module sits in the startup
 * bundle (the EXPLAIN hook records into it); the payload is stored as the
 * text it arrived as and only read into a tree when a comparison asks for it.
 */

export const PLAN_HISTORY_CAP = 10;

export type PlanSource = "run" | "pasted";

export type PlanEntry = {
  id: number;
  /** When it was run or analysed (ms since the epoch). */
  at: number;
  /** The query explained. Null for a pasted plan: a paste carries no SQL. */
  sql: string | null;
  /** The tab it came from, or "Pasted plan". */
  title: string;
  source: PlanSource;
  /** The plan as received: FORMAT JSON or psql text. */
  format: "json" | "text";
  raw: string;
  /** The EXPLAIN options it ran with ("EXPLAIN ANALYZE, BUFFERS"), when run. */
  label?: string;
};

let entries: PlanEntry[] = [];
let nextId = 1;
const listeners = new Set<() => void>();

const emit = () => {
  for (const l of listeners) l();
};

/** Keep a plan. Oldest drops off past the cap. The same paste twice in a row
 *  is kept once: pressing Analyze again is not a second plan. */
export function recordPlan(e: Omit<PlanEntry, "id" | "at"> & { at?: number }): PlanEntry {
  const last = entries[entries.length - 1];
  if (last && last.source === e.source && last.raw === e.raw && last.sql === e.sql) return last;
  const entry: PlanEntry = { ...e, id: nextId++, at: e.at ?? Date.now() };
  entries = [...entries, entry].slice(-PLAN_HISTORY_CAP);
  emit();
  return entry;
}

/** Oldest first. */
export function planHistory(): PlanEntry[] {
  return entries;
}

/** For tests: forget everything. */
export function clearPlanHistory(): void {
  entries = [];
  emit();
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

/** The history as React state, re-rendering when a plan is recorded. */
export function usePlanHistory(): PlanEntry[] {
  return useSyncExternalStore(subscribe, planHistory, planHistory);
}
