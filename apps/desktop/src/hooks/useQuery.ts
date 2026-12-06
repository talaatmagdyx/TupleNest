import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { activeTabOwner, approve, needsConfirmation } from "../lib/exec";
import type { QueryResult } from "../ipc/types";
import type { RunEnd } from "../lib/notify";
import {
  commandVerb,
  needsGuard,
  paramCount,
  STOPPED_AT_LIMIT,
  totalRowsText,
  writeReason,
} from "../lib/sql";
import { markResult, markRunAbandoned, markRunStart } from "../lib/perf";

/** The backend prefixes a lost session with this; nothing else does. */
export const LOST_PREFIX = "Connection lost:";

/**
 * Did this failure mean the session is gone?
 *
 * Tauri rejects with the plain `Err(String)`, so the prefix is at the start.
 * An `Error` would stringify to "Error: Connection lost: …" and slip past a
 * bare `startsWith` — cheap to tolerate, and the cost of missing it is that
 * the app keeps claiming to be connected to a server that has hung up.
 */
export function isConnectionLost(message: string): boolean {
  return message.replace(/^Error:\s*/, "").startsWith(LOST_PREFIX);
}

/** Codes that are the server or file refusing, being stopped, or going away:
 *  nothing in the statement for the assistant to fix. */
const NOT_FIXABLE = [
  /^08/, // connection exceptions
  /^25006$/, // read_only_sql_transaction: PostgreSQL's own read-only refusal
  /^28/, // invalid authorization
  /^53/, // insufficient resources
  /^57/, // operator intervention: canceled, shut down
  /^58/, // system errors
  /^SQLITE_(READONLY|INTERRUPT|BUSY|LOCKED|CANTOPEN|IOERR|FULL|NOMEM|AUTH|PERM|CORRUPT|NOTADB)/,
];

/**
 * Is this a real SQL error from the server or engine — one the assistant
 * could fix, such as a syntax error or an undefined column?
 *
 * The backend puts the engine's code on line one (` [SQLSTATE 42703]`,
 * ` [SQLITE_ERROR]`); the app's own refusals (read-only, the guard), a
 * cancel and a lost connection carry none, or a code that is not about the
 * statement.
 */
export function isFixableError(message: string | null): boolean {
  if (!message || isConnectionLost(message) || isCancelled(message))
    return false;
  const m = /\[(?:SQLSTATE ([0-9A-Z]{5})|(SQLITE_[A-Z_]+))\]/.exec(
    firstLine(message),
  );
  if (!m) return false;
  const code = m[1] ?? m[2];
  return !NOT_FIXABLE.some((re) => re.test(code));
}

/** The short title of a multi-line backend error — what fits in one line of UI. */
export function firstLine(message: string): string {
  const nl = message.indexOf("\n");
  return nl === -1 ? message : message.slice(0, nl);
}

export type RunStatus = { icon: string; text: string; color: string };

/**
 * What `run` decided. The hook executes; the caller owns the overlays, so it
 * is told what is needed rather than being asked to guess from state.
 */
export type RunOutcome =
  | { kind: "blocked"; reason: "empty" | "disconnected" | "busy" | "stale" }
  | { kind: "needs-guard" }
  | { kind: "needs-params"; count: number }
  /** `precheck` said no: nothing was sent. */
  | { kind: "declined" }
  | { kind: "ok"; result: QueryResult }
  | { kind: "error"; message: string; connectionLost: boolean };

export type RunOptions = {
  /** Environment of the live session — only "prod" arms the WHERE guard. */
  env: string | null;
  /** The user has seen the guard and said yes. */
  force?: boolean;
  /** Bound $1..$n values. `undefined` means "not asked yet". */
  params?: unknown[];
  /** Who is running it (`tab:<id>`); the active tab when not given. */
  owner?: string;
  /** Run it as a dry run (`pg_dry_run`): executed, then rolled back. The
   *  guard and the parameters are asked for exactly as for Run. */
  dryRun?: boolean;
  /** Asked after the guard and the parameters, before anything is sent;
   *  false means "don't run it" and the run ends `declined`. The heavy-query
   *  warning lives here. Its failures are its own to swallow. */
  precheck?: (sql: string, params: unknown[] | undefined) => Promise<boolean>;
  /** One statement of a script: a result without rows (DDL, a write) does
   *  not replace a grid of rows an earlier statement left, so the script's
   *  last result with rows is what stays on screen. */
  keepRows?: boolean;
  /** One statement of a script: its end is not reported to `onRunEnd`.
   *  The script reports once, at its own end, as `kind: "script"`, so a
   *  long script notifies once rather than per statement. */
  quietEnd?: boolean;
  /** "Run without timeout": the session's statement timeout is lifted for
   *  this one statement, by the core. Not for a dry run. */
  noTimeout?: boolean;
};

/** The backend titles a dry run whose rollback failed this way
 *  (`DRY_RUN_NOT_ROLLED_BACK` in driver-api). */
export const DRY_RUN_NOT_ROLLED_BACK = "Dry run NOT rolled back";

export function isNotRolledBack(message: string): boolean {
  return message.replace(/^Error:\s*/, "").startsWith(DRY_RUN_NOT_ROLLED_BACK);
}

/** The label a dry run's result carries, everywhere it is shown. */
export function dryRunLabel(r: QueryResult): string {
  const n = r.rowsAffected ?? 0;
  return `Dry run, rolled back: ${n.toLocaleString()} row${n === 1 ? "" : "s"} would change`;
}

/**
 * What a statement that returned no rows did, in words: "CREATE INDEX
 * completed", or null for a write of rows (and when the statement is not
 * known), which is told as a count instead.
 */
export function completedText(
  r: QueryResult,
  sql: string | undefined,
): string | null {
  if (r.columns.length > 0 || r.dryRun || sql === undefined) return null;
  const verb = commandVerb(sql);
  return verb ? `${verb} completed` : null;
}

/** The line under the toolbar after a run. `sql` is the statement that ran:
 *  without it, a statement without rows is told as a count. */
export function statusText(r: QueryResult, sql?: string): string {
  if (r.dryRun) return `${dryRunLabel(r)} (${r.elapsedMs}ms)`;
  const done = completedText(r, sql);
  if (done) return `${done} in ${r.elapsedMs} ms`;
  if (r.columns.length === 0) {
    return `${r.rowsAffected ?? 0} row(s) affected in ${r.elapsedMs}ms`;
  }
  // Say when the grid is holding less than the query returned, or the row
  // count and the scrollable rows silently disagree.
  const kept = r.truncated
    ? ` (first ${r.storedRows.toLocaleString()} kept for scrolling)`
    : "";
  const stopped = r.totalKnown === false ? ` ${STOPPED_AT_LIMIT}` : "";
  return `${totalRowsText(r)} row(s) in ${r.elapsedMs}ms${stopped}${kept}`;
}

/** One statement's outcome in a few words, for a script's Messages list:
 *  "42 rows", "3 rows affected". */
export function resultSummary(r: QueryResult, sql?: string): string {
  const done = completedText(r, sql);
  if (done) return done;
  if (r.columns.length === 0) {
    const n = r.rowsAffected ?? 0;
    return `${n.toLocaleString()} row${n === 1 ? "" : "s"} affected`;
  }
  return `${totalRowsText(r)} row${r.totalRows === 1 && r.totalKnown !== false ? "" : "s"}`;
}

/** The backend titles a cancelled statement this way (SQLSTATE 57014); a
 *  statement timeout shares the code but has a title of its own. */
export function isCancelled(message: string): boolean {
  return /^(Error:\s*)?Query cancelled\b/.test(message);
}

/**
 * What a screen reader should hear when a run settles: a count, an error's
 * title, or that it was cancelled. Short on purpose — the full report is on
 * screen for anyone who goes to read it.
 */
export function announceText(
  outcome: { result: QueryResult; sql?: string } | { error: string },
): string {
  if ("error" in outcome) {
    return isCancelled(outcome.error)
      ? "Cancelled"
      : `Error: ${firstLine(outcome.error)}`;
  }
  const r = outcome.result;
  if (r.dryRun) return dryRunLabel(r);
  const done = completedText(r, outcome.sql);
  if (done) return done;
  if (r.columns.length === 0) {
    const n = r.rowsAffected ?? 0;
    return `${n.toLocaleString()} row${n === 1 ? "" : "s"} affected`;
  }
  return `${totalRowsText(r)} row${r.totalRows === 1 && r.totalKnown !== false ? "" : "s"}`;
}

/** `n` changes on every run, so two runs that say the same thing ("42 rows")
 *  are still two announcements. */
export type Announcement = { n: number; text: string };

export type Query = {
  running: boolean;
  result: QueryResult | null;
  lastError: string | null;
  /** The SQL that produced `result` — editability is judged on this, not on
   *  whatever has since been typed into the editor. */
  ranSql: string;
  /** The values bound to `ranSql`'s placeholders, so it can be re-run as-is. */
  ranParams: unknown[] | undefined;
  /** Bumped per result, so the grid knows to drop its state. */
  epoch: number;
  status: RunStatus | null;
  /** The outcome of the latest run, for the polite live region. */
  announcement: Announcement | null;
  run: (sql: string, opts: RunOptions) => Promise<RunOutcome>;
  cancel: () => Promise<void>;
  reset: () => void;
};

/**
 * @param onRunEnd Told how every run ended and how long it took (wall
 * clock): the long-run notification listens here. Not told about a run that
 * was stopped from mattering (`stale`) or never started.
 */
export function useQuery(
  onRunEnd?: (e: RunEnd) => void | Promise<void>,
): Query {
  const ended = useRef(onRunEnd);
  useEffect(() => {
    ended.current = onRunEnd;
  });
  const [running, setRunning] = useState(false);
  const [result, setResult] = useState<QueryResult | null>(null);
  const [lastError, setLastError] = useState<string | null>(null);
  const [ranSql, setRanSql] = useState("");
  const [ranParams, setRanParams] = useState<unknown[] | undefined>(undefined);
  const [epoch, setEpoch] = useState(0);
  const [status, setStatus] = useState<RunStatus | null>(null);
  const [announcement, setAnnouncement] = useState<Announcement | null>(null);

  /** One query at a time: the backend has one session and one result store. */
  const busy = useRef(false);
  /** Bumped by every run and by reset(); a response for an older token is
   *  dropped rather than painted over whatever is current now. */
  const token = useRef(0);
  /** Whether the result on screen has rows, for `keepRows`. */
  const hasRows = useRef(false);

  const reset = useCallback(() => {
    // Disconnect or a connection switch: whatever is still in flight belongs
    // to the old session and must not land under the new one's name.
    token.current += 1;
    busy.current = false;
    setRunning(false);
    // A new epoch as well: edits staged against the old result are keyed by
    // its rows, and must not outlive it to be applied to another database.
    setEpoch((e) => e + 1);
    hasRows.current = false;
    setResult(null);
    setLastError(null);
    setStatus(null);
    setAnnouncement(null);
    setRanSql("");
    setRanParams(undefined);
  }, []);

  const run = useCallback(
    async (sql: string, opts: RunOptions): Promise<RunOutcome> => {
      if (!sql.trim()) return { kind: "blocked", reason: "empty" };

      // Order matters. The guard asks "do you mean to touch every row?", which
      // has to be answered before we go looking for placeholders to bind.
      // A dry run on production asks too: it really executes (locks, triggers,
      // sequences, calls out of the database) before it is rolled back.
      if (
        !opts.force &&
        (needsGuard(sql, opts.env) ||
          (!opts.dryRun && writeReason(sql, opts.env)) ||
          (opts.dryRun && opts.env === "prod"))
      ) {
        return { kind: "needs-guard" };
      }

      const pc = paramCount(sql);
      if (pc > 0 && opts.params === undefined)
        return { kind: "needs-params", count: pc };

      // Cmd+Enter used to start a second pg_query alongside the first: the
      // later response won, and the first one's finish cleared the spinner
      // while the second was still running.
      if (busy.current) return { kind: "blocked", reason: "busy" };
      busy.current = true;
      const mine = ++token.current;

      let t0 = Date.now();
      try {
        // Still busy while it is asked: a second Run meanwhile is refused, as
        // it would be during the run itself.
        if (opts.precheck && !(await opts.precheck(sql, opts.params))) {
          return mine === token.current
            ? { kind: "declined" }
            : { kind: "blocked", reason: "stale" };
        }
        if (mine !== token.current) return { kind: "blocked", reason: "stale" };
        setRunning(true);
        setStatus(null);
        // Timed from here: a heavy-query question is not the run's time.
        t0 = Date.now();
        markRunStart();
        // Confirmed by the user (the guard said yes): the core wants that
        // confirmation with the statement, bound to exactly this one.
        const approval = opts.force
          ? await approve(sql, opts.params, opts.dryRun === true)
          : null;
        const r = await invoke<QueryResult>(
          opts.dryRun ? "pg_dry_run" : "pg_query",
          {
            sql,
            params: opts.params ?? null,
            ...(opts.noTimeout && !opts.dryRun ? { noTimeout: true } : {}),
            approval,
            owner: opts.owner ?? activeTabOwner(),
          },
        );
        if (mine !== token.current) return { kind: "blocked", reason: "stale" };
        markResult(r.columns.length > 0 && r.storedRows > 0);
        // A script's DDL after its SELECT leaves the SELECT's rows in the grid:
        // the backend keeps that store too (a result without rows never
        // replaces it), so the two still agree.
        const keep =
          opts.keepRows === true && r.columns.length === 0 && hasRows.current;
        if (!keep) {
          hasRows.current = r.columns.length > 0;
          setResult(r);
          setRanSql(sql);
          setRanParams(opts.params);
          setEpoch((n) => n + 1);
        }
        setLastError(null);
        setStatus({
          icon: "✓",
          text: statusText(r, sql),
          color: "var(--tn-success)",
        });
        setAnnouncement({ n: mine, text: announceText({ result: r, sql }) });
        if (!opts.quietEnd)
          void ended.current?.({
            kind: "query",
            ms: Date.now() - t0,
            outcome: "ok",
            result: r,
          });
        return { kind: "ok", result: r };
      } catch (e) {
        if (mine !== token.current) return { kind: "blocked", reason: "stale" };
        markRunAbandoned();
        const message = String(e);
        // The core says this statement asks first on this connection and the
        // window had not asked: ask now, exactly as if the window had decided.
        if (needsConfirmation(message) && !opts.force) {
          setRunning(false);
          return { kind: "needs-guard" };
        }
        // A failed run must not leave the previous result on screen next to an
        // error — that reads as "this is what your query returned".
        hasRows.current = false;
        setResult(null);
        setLastError(message);
        // The backend's layout contract: line one is the short title, the rest
        // is the server's full report (DETAIL, HINT, constraint names). The
        // one-line status bar gets the title; the error box gets everything.
        setStatus({
          icon: "✕",
          text: firstLine(message),
          color: "var(--tn-danger)",
        });
        setAnnouncement({ n: mine, text: announceText({ error: message }) });
        if (!opts.quietEnd) {
          void ended.current?.({
            kind: "query",
            ms: Date.now() - t0,
            outcome: isCancelled(message) ? "cancelled" : "failed",
          });
        }
        return {
          kind: "error",
          message,
          connectionLost: isConnectionLost(message),
        };
      } finally {
        if (mine === token.current) {
          busy.current = false;
          setRunning(false);
        }
      }
    },
    [],
  );

  const cancel = useCallback(async () => {
    await invoke("pg_cancel").catch(() => {});
  }, []);

  return {
    running,
    result,
    lastError,
    ranSql,
    ranParams,
    epoch,
    status,
    announcement,
    run,
    cancel,
    reset,
  };
}
