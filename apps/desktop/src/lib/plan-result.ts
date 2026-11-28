import { invoke } from "@tauri-apps/api/core";
import { firstKeyword } from "./sql";

/**
 * A result in the grid that is itself a query plan: what a typed `EXPLAIN`
 * returns. Only such a result may be offered to the assistant (Ask about this
 * plan); any other result's cells never are.
 *
 * Detected narrowly, on both the statement and the shape:
 * - the statement that produced it starts with `EXPLAIN`, comments skipped;
 * - PostgreSQL: exactly one column, named `QUERY PLAN` in the case the server
 *   returns it (text format is one row per line; JSON, YAML and XML are one
 *   cell);
 * - SQLite: `EXPLAIN QUERY PLAN`'s columns, exactly `id, parent, notused,
 *   detail`.
 *
 * A column a SELECT happens to call `query plan` (or `QUERY PLAN`) does not
 * count: the statement is not an EXPLAIN.
 */
export type PlanResultKind = "postgres" | "sqlite";

export function planResultKind(sql: string, columns: { name: string }[]): PlanResultKind | null {
  if (firstKeyword(sql) !== "explain") return null;
  const names = columns.map((c) => c.name);
  if (names.length === 1 && names[0] === "QUERY PLAN") return "postgres";
  if (names.join(",") === "id,parent,notused,detail") return "sqlite";
  return null;
}

/** Characters kept from a plan, the same cap the Rust side applies
 *  (`PLAN_CAP` in assistant/context.rs). Fetching stops once it is passed. */
export const PLAN_TEXT_CAP = 32_000;

/** Rows `pg_rows` hands back per call at most (`page` in pg.rs). */
const PAGE = 1_000;

const cell = (v: unknown): string =>
  v === null || v === undefined ? "" : typeof v === "string" ? v : JSON.stringify(v, null, 2);

/** The plan's text, from its rows in the server's order. */
export function planTextFromRows(kind: PlanResultKind, rows: unknown[][]): string {
  if (kind === "postgres") return rows.map((r) => cell(r[0])).join("\n");
  // SQLite: a tree by `parent`, drawn with indentation as the sqlite3 shell
  // does. A row whose parent is unknown sits at the top.
  const depth = new Map<number, number>();
  const lines = ["QUERY PLAN"];
  for (const r of rows) {
    const id = Number(r[0]);
    const parent = Number(r[1]);
    const d = depth.has(parent) ? depth.get(parent)! + 1 : 0;
    depth.set(id, d);
    lines.push(`${"  ".repeat(d)}--${cell(r[3])}`);
  }
  return lines.join("\n");
}

/**
 * Read the whole plan out of the stored result: the grid only holds the
 * blocks it shows, so the rows are paged from the backend in the server's
 * order (no sort), until all are read or the cap is passed. A detached
 * result carries its rows inline.
 */
export async function readPlanResult(
  kind: PlanResultKind,
  result: { storedRows: number; rows?: unknown[][] },
): Promise<string> {
  if (result.rows) return planTextFromRows(kind, result.rows);
  const rows: unknown[][] = [];
  let chars = 0;
  for (let offset = 0; offset < result.storedRows; offset += PAGE) {
    const page = await invoke<unknown[][]>("pg_rows", { offset, limit: PAGE, sort: null });
    rows.push(...page);
    for (const r of page) chars += cell(r[kind === "postgres" ? 0 : 3]).length + 1;
    if (page.length < PAGE || chars > PLAN_TEXT_CAP) break;
  }
  return planTextFromRows(kind, rows);
}
