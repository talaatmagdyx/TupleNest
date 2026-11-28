import type { QueryResult } from "../ipc/types";
import type { ResultShape } from "./api";

/**
 * The shape of a finished run, for Ask about this result: column names and
 * types, the row count, whether reading stopped at the row limit, timing and
 * rows affected. Built field by field from `QueryResult`, so nothing a cell
 * holds — not `rows`, not a sample — can be copied in. Null when there is
 * nothing finished to ask about.
 */
export function resultShape(r: QueryResult | null, lastError: string | null): ResultShape | null {
  if (lastError) {
    return { columns: [], rowCount: 0, stoppedAtLimit: false, elapsedMs: null, rowsAffected: null, failed: true };
  }
  if (!r) return null;
  return {
    columns: r.columns.map((c) => ({ name: c.name, dbType: c.dbType })),
    rowCount: r.totalRows,
    stoppedAtLimit: r.totalKnown === false,
    elapsedMs: typeof r.elapsedMs === "number" ? r.elapsedMs : null,
    rowsAffected: r.rowsAffected ?? null,
    failed: false,
  };
}
