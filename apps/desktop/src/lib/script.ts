/**
 * What Run and Run script send, decided from the editor's text and its
 * selection. Pure, so every case is a unit test.
 *
 * The rule the backend holds (TN-032) is one prepared statement per call:
 * text with two statements in it fails as a whole. So the editor is split
 * here, client-side, by the one splitter (`splitStatements`), and each call
 * carries one statement.
 */
import { splitStatements, type SqlDialect, type StatementSpan } from "./complete";

/** What ⌘↵ runs. */
export type RunTarget =
  /** The editor holds one statement (or none worth splitting): its whole
   *  text goes, exactly as before there was a splitter. `span` is the
   *  statement, for the highlight, when there is one. */
  | { kind: "all"; sql: string; span: { start: number; end: number } | null }
  /** One statement out of several, or the one statement selected. */
  | { kind: "one"; sql: string; span: { start: number; end: number } }
  /** The selection holds several statements: that is Run script's job. */
  | { kind: "many"; count: number }
  /** Nothing but whitespace and comments to run. */
  | { kind: "empty" };

/** The statements worth sending, with offsets into `text` from `base`. */
function executable(text: string, dialect: SqlDialect, base = 0): StatementSpan[] {
  return splitStatements(text, dialect)
    .filter((s) => !s.empty)
    .map((s) => ({ ...s, start: s.start + base, end: s.end + base, from: s.from + base, to: s.to + base }));
}

/**
 * The statement the cursor is in.
 *
 * A cursor in a stretch of only whitespace and comments (after the last `;`,
 * or between two statements) means the statement before it, else the one
 * after. A cursor just past a `;` on the same line — where it is the moment a
 * statement has been typed — also means the one it just ended.
 */
export function statementAtCursor(text: string, cursor: number, dialect: SqlDialect): StatementSpan | null {
  const segs = splitStatements(text, dialect);
  const idx = segs.findIndex((s) => s.from <= cursor && cursor <= s.to);
  const at = idx === -1 ? segs.length - 1 : idx;
  const before = () => {
    for (let i = at - 1; i >= 0; i--) if (!segs[i].empty) return segs[i];
    return null;
  };
  const after = () => {
    for (let i = at + 1; i < segs.length; i++) if (!segs[i].empty) return segs[i];
    return null;
  };
  const seg = segs[at];
  if (!seg) return null;
  if (seg.empty) return before() ?? after();
  if (cursor < seg.start && !text.slice(seg.from, cursor).includes("\n")) return before() ?? seg;
  return seg;
}

/** What ⌘↵ runs, given the editor's text and selection. */
export function runTarget(text: string, selStart: number, selEnd: number, dialect: SqlDialect): RunTarget {
  const a = Math.min(selStart, selEnd);
  const b = Math.max(selStart, selEnd);
  if (a !== b) {
    const picked = executable(text.slice(a, b), dialect, a);
    if (picked.length === 0) return { kind: "empty" };
    if (picked.length > 1) return { kind: "many", count: picked.length };
    const s = picked[0];
    return { kind: "one", sql: s.text, span: { start: s.start, end: s.end } };
  }
  const all = executable(text, dialect);
  if (all.length === 0) return text.trim() ? { kind: "all", sql: text, span: null } : { kind: "empty" };
  if (all.length === 1) return { kind: "all", sql: text, span: { start: all[0].start, end: all[0].end } };
  const s = statementAtCursor(text, b, dialect) ?? all[all.length - 1];
  return { kind: "one", sql: s.text, span: { start: s.start, end: s.end } };
}

/** What Run script runs: every statement in the selection if there is one,
 *  else in the editor, in order. */
export function scriptStatements(text: string, selStart: number, selEnd: number, dialect: SqlDialect): StatementSpan[] {
  const a = Math.min(selStart, selEnd);
  const b = Math.max(selStart, selEnd);
  return a === b ? executable(text, dialect) : executable(text.slice(a, b), dialect, a);
}

/** How one statement of a script ended. */
export type ScriptStep = {
  sql: string;
  span: { start: number; end: number };
  status: "pending" | "running" | "ok" | "error" | "declined" | "cancelled" | "skipped";
  /** "42 rows", "3 rows affected", "CREATE INDEX completed". */
  summary?: string;
  ms?: number;
  error?: string;
};

/** A script's progress and outcome, for the status line and Messages. */
export type ScriptReport = {
  steps: ScriptStep[];
  /** Index of the statement running now, or -1 once it has ended. */
  at: number;
  done: boolean;
};

/** "3 of 7" while it runs; what happened once it has ended. */
export function scriptStatus(r: ScriptReport): { icon: string; text: string; ok: boolean } {
  const n = r.steps.length;
  if (!r.done) return { icon: "▶", text: `Running statement ${r.at + 1} of ${n}…`, ok: true };
  const ran = r.steps.filter((s) => s.status === "ok").length;
  const ms = r.steps.reduce((t, s) => t + (s.ms ?? 0), 0);
  const failed = r.steps.findIndex((s) => s.status === "error");
  if (failed !== -1) {
    const msg = (r.steps[failed].error ?? "").split("\n")[0];
    return { icon: "✕", text: `Script stopped at statement ${failed + 1} of ${n}: ${msg}`, ok: false };
  }
  const declined = r.steps.findIndex((s) => s.status === "declined");
  if (declined !== -1) {
    return { icon: "■", text: `Script stopped before statement ${declined + 1} of ${n}: not run. ${ran} ran.`, ok: false };
  }
  const cancelled = r.steps.findIndex((s) => s.status === "cancelled");
  if (cancelled !== -1) {
    return { icon: "■", text: `Script cancelled at statement ${cancelled + 1} of ${n}. ${ran} ran.`, ok: false };
  }
  return { icon: "✓", text: `Script: ${ran} of ${n} statement${n === 1 ? "" : "s"} ran in ${ms} ms`, ok: true };
}

/** The status line for a script, in the colours a Run's uses. */
export function scriptLine(r: ScriptReport): { icon: string; text: string; color: string } {
  const s = scriptStatus(r);
  const color = !r.done ? "var(--tn-ts)" : s.ok ? "var(--tn-success)" : "var(--tn-danger)";
  return { icon: s.icon, text: s.text, color };
}
