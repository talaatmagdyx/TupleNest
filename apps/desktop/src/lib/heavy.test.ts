import { describe, expect, it, vi } from "vitest";
import {
  HEAVY_DEFAULT_ROWS,
  estimate,
  explainFor,
  heavyCandidate,
  isHeavy,
  largestSeqScan,
  shouldPrecheck,
} from "./heavy";
import type { QueryResult } from "../ipc/types";

const scan = (rows: number, rel = "events", extra: Record<string, unknown> = {}) => ({
  "Node Type": "Seq Scan",
  "Relation Name": rel,
  "Plan Rows": rows,
  ...extra,
});

const plan = (root: Record<string, unknown>) => [{ Plan: root }];

const reply = (p: unknown): QueryResult =>
  ({ columns: [{ name: "QUERY PLAN", dbType: "json" }], totalRows: 1, storedRows: 1, truncated: false, rowsAffected: null, rows: [[JSON.stringify(p)]] }) as unknown as QueryResult;

const ON = { enabled: true, rows: HEAVY_DEFAULT_ROWS };

describe("heavyCandidate", () => {
  it.each(["select * from t", "  -- c\nSELECT 1", "with x as (select 1) select * from x", "values (1)", "table t", "insert into t select * from u", "update t set a = 1", "delete from t", "merge into t using u on true when matched then delete", "(select 1)"])(
    "is a SELECT or a write: %s",
    (sql) => expect(heavyCandidate(sql)).toBe(true),
  );

  it.each(["create index on t (a)", "alter table t add column b int", "drop table t", "vacuum t", "explain select 1", "set x = 1", "begin", "commit"])(
    "is not DDL or a utility statement: %s",
    (sql) => expect(heavyCandidate(sql)).toBe(false),
  );
});

describe("shouldPrecheck", () => {
  it("is for prod PostgreSQL with the warning on", () => {
    expect(shouldPrecheck({ env: "prod", engine: "postgres", settings: ON })).toBe(true);
  });
  it("is not for dev, staging, an untagged connection or SQLite", () => {
    for (const env of ["dev", "staging", "test", null]) expect(shouldPrecheck({ env, engine: "postgres", settings: ON })).toBe(false);
    expect(shouldPrecheck({ env: "prod", engine: "sqlite", settings: ON })).toBe(false);
  });
  it("is off when switched off", () => {
    expect(shouldPrecheck({ env: "prod", engine: "postgres", settings: { ...ON, enabled: false } })).toBe(false);
  });
});

describe("explainFor", () => {
  it("is a plain EXPLAIN in FORMAT JSON, never ANALYZE", () => {
    const sql = explainFor("delete from t where id = 1;");
    expect(sql).toBe("EXPLAIN (FORMAT JSON)\ndelete from t where id = 1");
    expect(sql).not.toMatch(/analy[sz]e/i);
  });
  it("puts the statement on its own line, so a leading comment cannot swallow it", () => {
    expect(explainFor("-- why\nselect 1")).toBe("EXPLAIN (FORMAT JSON)\n-- why\nselect 1");
  });
});

describe("largestSeqScan", () => {
  it("takes the largest Seq Scan anywhere in the plan", () => {
    const p = plan({
      "Node Type": "Hash Join",
      "Plan Rows": 900_000_000,
      Plans: [scan(12_000_000, "events"), { "Node Type": "Hash", Plans: [scan(400, "users")] }],
    });
    expect(largestSeqScan(p)).toEqual({ rows: 12_000_000, relation: "events" });
  });

  it("names the schema when the plan has it", () => {
    expect(largestSeqScan(plan(scan(5, "events", { Schema: "app" })))).toEqual({ rows: 5, relation: "app.events" });
  });

  it("counts every process of a parallel scan", () => {
    const p = plan({ "Node Type": "Gather", "Workers Planned": 2, Plans: [scan(4_000_000, "events", { "Parallel Aware": true })] });
    expect(largestSeqScan(p)).toEqual({ rows: 12_000_000, relation: "events" });
  });

  it("is null for a plan with no sequential scan", () => {
    expect(largestSeqScan(plan({ "Node Type": "Index Scan", "Relation Name": "t", "Plan Rows": 1e9 }))).toBeNull();
    expect(largestSeqScan(null)).toBeNull();
    expect(largestSeqScan("nonsense")).toBeNull();
  });
});

describe("isHeavy — the threshold", () => {
  const est = (rows: number) => ({ rows, relation: "t" });
  it("stays quiet below it and at it", () => {
    expect(isHeavy(est(HEAVY_DEFAULT_ROWS - 1), ON)).toBe(false);
    expect(isHeavy(est(HEAVY_DEFAULT_ROWS), ON)).toBe(false);
  });
  it("warns above it", () => {
    expect(isHeavy(est(HEAVY_DEFAULT_ROWS + 1), ON)).toBe(true);
  });
  it("follows a threshold of the user's own", () => {
    expect(isHeavy(est(1_001), { enabled: true, rows: 1_000 })).toBe(true);
  });
  it("has nothing to say without an estimate", () => {
    expect(isHeavy(null, ON)).toBe(false);
  });
});

describe("estimate", () => {
  it("sends the plain EXPLAIN with the statement's own values, and reads the plan", async () => {
    const run = vi.fn(async (_sql: string, _params: unknown[] | undefined) => reply(plan(scan(42))));
    expect(await estimate(run, "select * from t where a = $1", ["7"])).toEqual({ rows: 42, relation: "events" });
    expect(run).toHaveBeenCalledWith("EXPLAIN (FORMAT JSON)\nselect * from t where a = $1", ["7"]);
  });

  it("is null, never an error, when the EXPLAIN fails", async () => {
    const run = vi.fn(async () => {
      throw new Error("there is no parameter $1 [SQLSTATE 42P02]");
    });
    expect(await estimate(run, "select $1", undefined)).toBeNull();
  });

  it("is null for a reply that is not a plan", async () => {
    const run = vi.fn(async () => ({ ...reply(null), rows: [["not json"]] }) as QueryResult);
    expect(await estimate(run, "select 1", undefined)).toBeNull();
  });
});
