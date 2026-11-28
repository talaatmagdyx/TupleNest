import { beforeEach, describe, expect, it } from "vitest";
import { PLAN_HISTORY_CAP, clearPlanHistory, planHistory, recordPlan } from "./plan-history";

const run = (raw: string, sql = "select 1") =>
  recordPlan({ sql, title: "q.sql", source: "run", format: "json", raw });

beforeEach(() => clearPlanHistory());

describe("plan history", () => {
  it("keeps plans oldest first, with time, SQL and source", () => {
    run("[1]", "select a");
    recordPlan({ sql: null, title: "Pasted plan", source: "pasted", format: "text", raw: "Seq Scan ..." });
    const h = planHistory();
    expect(h.map((e) => e.source)).toEqual(["run", "pasted"]);
    expect(h[0].sql).toBe("select a");
    expect(h[1].sql).toBeNull();
    expect(typeof h[0].at).toBe("number");
    expect(h[1].id).toBeGreaterThan(h[0].id);
  });

  it(`keeps at most ${PLAN_HISTORY_CAP}, dropping the oldest`, () => {
    for (let i = 0; i < PLAN_HISTORY_CAP + 3; i++) run(`[${i}]`);
    const h = planHistory();
    expect(h).toHaveLength(PLAN_HISTORY_CAP);
    expect(h[0].raw).toBe("[3]");
    expect(h[h.length - 1].raw).toBe(`[${PLAN_HISTORY_CAP + 2}]`);
  });

  it("does not keep the same plan twice in a row", () => {
    const a = run("[1]");
    const b = run("[1]");
    expect(b.id).toBe(a.id);
    expect(planHistory()).toHaveLength(1);
    run("[2]");
    run("[1]");
    expect(planHistory()).toHaveLength(3);
  });
});
