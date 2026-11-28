import { describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { planResultKind, planTextFromRows, readPlanResult, PLAN_TEXT_CAP } from "./plan-result";

const QP = [{ name: "QUERY PLAN" }];
const SQLITE = ["id", "parent", "notused", "detail"].map((name) => ({ name }));

describe("planResultKind", () => {
  it("recognises a typed EXPLAIN, past comments", () => {
    expect(planResultKind("EXPLAIN select 1", QP)).toBe("postgres");
    expect(planResultKind("explain (analyze, format json) select 1", QP)).toBe("postgres");
    expect(planResultKind("-- note\n/* why */ EXPLAIN ANALYZE select 1", QP)).toBe("postgres");
    expect(planResultKind("EXPLAIN QUERY PLAN select * from t", SQLITE)).toBe("sqlite");
  });

  it("refuses anything that is not EXPLAIN output", () => {
    expect(planResultKind('select x as "QUERY PLAN" from t', QP)).toBeNull();
    expect(planResultKind('select x as "query plan" from t', [{ name: "query plan" }])).toBeNull();
    // An EXPLAIN whose column is not spelled as PostgreSQL returns it.
    expect(planResultKind("explain select 1", [{ name: "query plan" }])).toBeNull();
    expect(planResultKind("explain select 1", [{ name: "QUERY PLAN" }, { name: "extra" }])).toBeNull();
    expect(planResultKind("select * from t", SQLITE)).toBeNull();
    // A comment that only mentions EXPLAIN.
    expect(planResultKind("-- explain\nselect 1", QP)).toBeNull();
    expect(planResultKind("", QP)).toBeNull();
  });
});

describe("planTextFromRows", () => {
  it("joins text lines and lays out a JSON cell", () => {
    expect(planTextFromRows("postgres", [["Seq Scan on t"], ["  Filter: (a = 1)"]])).toBe(
      "Seq Scan on t\n  Filter: (a = 1)",
    );
    expect(planTextFromRows("postgres", [[[{ Plan: { "Node Type": "Result" } }]]])).toContain('"Node Type": "Result"');
  });

  it("draws SQLite's tree by parent", () => {
    const text = planTextFromRows("sqlite", [
      [2, 0, 0, "SCAN a"],
      [5, 0, 0, "CORRELATED SCALAR SUBQUERY 1"],
      [8, 5, 0, "SEARCH b USING INDEX b_x (x=?)"],
    ]);
    expect(text).toBe("QUERY PLAN\n--SCAN a\n--CORRELATED SCALAR SUBQUERY 1\n  --SEARCH b USING INDEX b_x (x=?)");
  });
});

describe("readPlanResult", () => {
  it("uses inline rows without asking the backend", async () => {
    vi.mocked(invoke).mockClear();
    expect(await readPlanResult("postgres", { storedRows: 1, rows: [["Result"]] })).toBe("Result");
    expect(invoke).not.toHaveBeenCalled();
  });

  it("pages in the server's order and stops once past the cap", async () => {
    const line = "x".repeat(99);
    vi.mocked(invoke).mockReset();
    vi.mocked(invoke).mockImplementation((async (_cmd: string, a: { offset: number; limit: number }) =>
      Array.from({ length: Math.min(a.limit, 100_000 - a.offset) }, () => [line])) as never);
    const text = await readPlanResult("postgres", { storedRows: 100_000 });
    const calls = vi.mocked(invoke).mock.calls;
    expect(calls.every(([cmd, a]) => cmd === "pg_rows" && (a as { sort: unknown }).sort === null)).toBe(true);
    // 32,000 characters is a few hundred lines: one page, not a hundred.
    expect(calls.length).toBe(1);
    expect(text.length).toBeGreaterThan(PLAN_TEXT_CAP);
  });
});
