import type { QueryResult } from "../ipc/types";
import { totalRowsText } from "./sql";

/**
 * The system notification for a long run that ends while the window is in
 * the background.
 *
 * Pure: what to say and whether to say it. Sending is `useRunNotifier`'s.
 *
 * Privacy: a notification is shown by the operating system, outside the app,
 * on a lock screen, in a notification centre's history, and to anyone looking
 * at the screen. So it carries the run's timing, its outcome and a row count,
 * and nothing else: never the SQL, never a value, never an error message
 * (which can quote both), never the connection's name.
 */

/** How a run ended. Another kind of run (a script) reports with its own `kind`. */
export type RunEnd = {
  kind: "query" | "script";
  /** Wall-clock time from start to end, as the user waited for it. */
  ms: number;
  outcome: "ok" | "failed" | "cancelled";
  /** For a finished run: what it returned, for the row count. */
  result?: Pick<QueryResult, "columns" | "totalRows" | "totalKnown" | "rowsAffected">;
};

export type NotifySettings = {
  /** "Notify when a long query finishes". */
  enabled: boolean;
  /** Runs at least this long, in seconds, notify. */
  thresholdS: number;
};

export const NOTIFY_DEFAULTS: NotifySettings = { enabled: true, thresholdS: 10 };
/** Where the settings live (`settings_set`). */
export const NOTIFY_KEY = "notify.longRun";
/** Set once the system refused permission, so the app never asks again. */
export const NOTIFY_BLOCKED_KEY = "notify.blocked";
export const MIN_THRESHOLD_S = 1;
export const MAX_THRESHOLD_S = 3600;

/** Stored settings, made whole: anything missing or out of range is the default. */
export function normalizeSettings(v: unknown): NotifySettings {
  const o = (v && typeof v === "object" ? v : {}) as Partial<Record<keyof NotifySettings, unknown>>;
  const t = typeof o.thresholdS === "number" && Number.isFinite(o.thresholdS) ? Math.round(o.thresholdS) : NaN;
  return {
    enabled: typeof o.enabled === "boolean" ? o.enabled : NOTIFY_DEFAULTS.enabled,
    thresholdS: t >= MIN_THRESHOLD_S && t <= MAX_THRESHOLD_S ? t : NOTIFY_DEFAULTS.thresholdS,
  };
}

/** Notify for this run? Only when it is on, the run took the threshold or
 *  longer, and the window is not the one the user is looking at. */
export function shouldNotify(e: RunEnd, s: NotifySettings, focused: boolean): boolean {
  return s.enabled && !focused && e.ms >= s.thresholdS * 1000;
}

/** "42 s", "2 min 5 s", "1 h 3 min". */
export function durationText(ms: number): string {
  const s = Math.max(0, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  if (s < 3600) {
    const m = Math.floor(s / 60);
    const r = s % 60;
    return r ? `${m} min ${r} s` : `${m} min`;
  }
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  return m ? `${h} h ${m} min` : `${h} h`;
}

/** "1,204 rows", "20,000+ rows", "3 rows affected". */
export function countText(r: NonNullable<RunEnd["result"]>): string {
  if (r.columns.length === 0) {
    const n = r.rowsAffected ?? 0;
    return `${n.toLocaleString()} row${n === 1 ? "" : "s"} affected`;
  }
  const one = r.totalRows === 1 && r.totalKnown !== false;
  return `${totalRowsText(r)} row${one ? "" : "s"}`;
}

/** The notification: timing, outcome and a count. Nothing from the query. */
export function noticeFor(e: RunEnd): { title: string; body: string } {
  const what = e.kind === "script" ? "Script" : "Query";
  const t = durationText(e.ms);
  const body =
    e.outcome === "ok"
      ? `${what} finished in ${t}${e.result ? `: ${countText(e.result)}` : ""}`
      : e.outcome === "cancelled"
        ? `${what} cancelled after ${t}`
        : `${what} failed after ${t}`;
  return { title: "TupleNest", body };
}
