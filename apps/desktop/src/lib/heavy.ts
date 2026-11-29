/**
 * The heavy-query warning: before a SELECT or a write runs on a production
 * PostgreSQL connection, ask the planner (a plain EXPLAIN, never ANALYZE —
 * nothing runs) how many rows its largest sequential scan reads, and confirm
 * past a threshold.
 *
 * The measure is the largest **Seq Scan's estimated rows**, over every Seq
 * Scan node in the plan. Not a sum of every node's rows: joins and
 * aggregates repeat the rows they read, so a sum counts the same row several
 * times and grows with the plan's shape rather than with the reading. And
 * not Total Cost, which is in the planner's own units and means nothing on a
 * confirm dialog. A sequential scan is the thing that reads a table end to
 * end, and its row count names a table the user can act on (add a WHERE, an
 * index, a LIMIT).
 *
 * What it under-counts, said plainly: a Seq Scan's `Plan Rows` is what it
 * returns *after* its filter, so a scan of a huge table that keeps few rows
 * reads as small; and a scan on the inner side of a nested loop runs once
 * per outer row, which a plain EXPLAIN does not multiply. A parallel scan's
 * rows are per process, so they are multiplied by the workers planned plus
 * the leader. It is a seatbelt light, not a cost model: a false quiet costs
 * nothing that running the query would not, and a false alarm costs a click.
 */
import type { QueryResult } from "../ipc/types";
import { firstKeyword } from "./sql";

/** The default threshold: ten million rows. */
export const HEAVY_DEFAULT_ROWS = 10_000_000;

/** What the planner said: the rows its largest sequential scan reads, and of
 *  which relation. */
export type HeavyEstimate = { rows: number; relation: string };

/** The settings the warning reads. */
export type HeavySettings = { enabled: boolean; rows: number };

/** A SELECT or a write: the statements the warning is for. DDL is the
 *  guard's and the locks' business; utility statements read no table. */
export function heavyCandidate(sql: string): boolean {
  const verb = firstKeyword(sql);
  if (verb === "select" || verb === "values" || verb === "table" || verb === "with") return true;
  if (verb === "insert" || verb === "update" || verb === "delete" || verb === "merge") return true;
  return false;
}

/** Whether the warning applies here at all: production, PostgreSQL, on. */
export function shouldPrecheck(where: { env: string | null; engine: string; settings: HeavySettings }): boolean {
  return where.env === "prod" && where.engine === "postgres" && where.settings.enabled;
}

/** The EXPLAIN that is sent: plain, FORMAT JSON, never ANALYZE. A newline,
 *  not a space, before the statement: a leading `--` comment must not
 *  swallow it. */
export function explainFor(sql: string): string {
  return `EXPLAIN (FORMAT JSON)\n${sql.trimEnd().replace(/;$/, "")}`;
}

type PlanNode = Record<string, unknown>;

/** The largest sequential scan in a FORMAT JSON plan, or null for none. */
export function largestSeqScan(plan: unknown): HeavyEstimate | null {
  const doc = (Array.isArray(plan) ? plan[0] : plan) as PlanNode | undefined;
  const root = doc && typeof doc === "object" ? ((doc.Plan as PlanNode | undefined) ?? doc) : undefined;
  let best: HeavyEstimate | null = null;
  const walk = (node: PlanNode | undefined, processes: number) => {
    if (!node || typeof node !== "object") return;
    const type = node["Node Type"];
    if (type === "Seq Scan") {
      const per = Number(node["Plan Rows"] ?? 0);
      const rows = node["Parallel Aware"] === true ? per * processes : per;
      const name = typeof node["Relation Name"] === "string" ? node["Relation Name"] : "?";
      const relation = typeof node.Schema === "string" ? `${node.Schema}.${name}` : name;
      if (Number.isFinite(rows) && (!best || rows > best.rows)) best = { rows, relation };
    }
    // Under a Gather, a parallel-aware node's rows are each process's share.
    const workers = Number(node["Workers Planned"] ?? 0);
    const next = (type === "Gather" || type === "Gather Merge") && workers > 0 ? workers + 1 : processes;
    for (const child of (node.Plans as PlanNode[] | undefined) ?? []) walk(child, next);
  };
  walk(root, 1);
  return best;
}

/**
 * Ask the planner. Any failure — the EXPLAIN refused, a reply that is not a
 * plan — is null, and the statement runs as it would have: the pre-check
 * never blocks a run.
 */
export async function estimate(
  run: (sql: string, params: unknown[] | undefined) => Promise<QueryResult>,
  sql: string,
  params: unknown[] | undefined,
): Promise<HeavyEstimate | null> {
  try {
    const r = await run(explainFor(sql), params);
    const cell = r.rows?.[0]?.[0];
    const parsed: unknown = typeof cell === "string" ? JSON.parse(cell) : cell;
    return largestSeqScan(parsed);
  } catch {
    return null;
  }
}

/** Over the threshold: strictly above it. */
export function isHeavy(est: HeavyEstimate | null, settings: HeavySettings): est is HeavyEstimate {
  return !!est && est.rows > settings.rows;
}
