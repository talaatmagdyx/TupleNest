import { describe, expect, it } from "vitest";
import { change, comparePlanDocs, describeChange, readPlanDoc, sameSql, type PlanDoc } from "./plan-compare";

type N = Record<string, unknown> & { Plans?: N[] };

/** A node with ANALYZE numbers. */
const node = (type: string, ms: number, rows: number, over: Partial<N> = {}): N => ({
  "Node Type": type,
  "Total Cost": ms * 10,
  "Plan Rows": rows,
  "Actual Total Time": ms,
  "Actual Rows": rows,
  "Actual Loops": 1,
  ...over,
});
const doc = (plan: N, exec = 10, planning = 0.5): PlanDoc => ({ Plan: plan, "Execution Time": exec, "Planning Time": planning }) as PlanDoc;

const seq = (rel: string, ms: number, rows = 100) => node("Seq Scan", ms, rows, { "Relation Name": rel });
const idx = (rel: string, ix: string, ms: number, rows = 100) =>
  node("Index Scan", ms, rows, { "Relation Name": rel, "Index Name": ix });

describe("pairing", () => {
  it("matches every node of the same shape", () => {
    const a = doc(node("Hash Join", 20, 10, { Plans: [seq("orders", 8), node("Hash", 5, 10, { Plans: [seq("users", 4)] })] }));
    const b = doc(node("Hash Join", 10, 10, { Plans: [seq("orders", 4), node("Hash", 3, 10, { Plans: [seq("users", 2)] })] }));
    const c = comparePlanDocs(a, b);
    expect(c.rows.map((r) => r.status)).toEqual(["matched", "matched", "matched", "matched"]);
    expect(c.counts).toMatchObject({ matched: 4, replaced: 0, moved: 0, "before-only": 0, "after-only": 0 });
    expect(c.rows.every((r) => !r.ambiguous)).toBe(true);
  });

  it("marks a Seq Scan replaced by an Index Scan on the same table, on one row", () => {
    const a = doc(node("Sort", 30, 5, { Plans: [seq("orders", 25, 5)] }));
    const b = doc(node("Sort", 2, 5, { Plans: [idx("orders", "orders_customer_idx", 0.5, 5)] }));
    const c = comparePlanDocs(a, b);
    const r = c.rows[1];
    expect(r.status).toBe("replaced");
    expect(r.before?.type).toBe("Seq Scan");
    expect(r.after?.type).toBe("Index Scan");
    expect(r.after?.indexName).toBe("orders_customer_idx");
    expect(c.counts.replaced).toBe(1);
  });

  it("pairs a lone node that changed type at the same place, when no relation says otherwise", () => {
    const a = doc(node("Limit", 5, 1, { Plans: [node("Sort", 4, 1, { Plans: [seq("t", 2)] })] }));
    const b = doc(node("Limit", 5, 1, { Plans: [node("Incremental Sort", 4, 1, { Plans: [seq("t", 2)] })] }));
    const c = comparePlanDocs(a, b);
    expect(c.rows.map((r) => r.status)).toEqual(["matched", "replaced", "matched"]);
  });

  it("keeps an extra node on its own side, and still matches its children", () => {
    // A Materialize that appears above a scan: the scan is the same node.
    const a = doc(node("Nested Loop", 10, 10, { Plans: [seq("a", 2), seq("b", 3)] }));
    const b = doc(node("Nested Loop", 10, 10, { Plans: [seq("a", 2), node("Materialize", 3, 10, { Plans: [seq("b", 3)] })] }));
    const c = comparePlanDocs(a, b);
    const statuses = c.rows.map((r) => [r.status, (r.before ?? r.after)!.type]);
    expect(statuses).toContainEqual(["after-only", "Materialize"]);
    // The scan on b sits under the new node, so it is found as moved, not lost.
    const b2 = c.rows.filter((r) => (r.before ?? r.after)?.relation === "b");
    expect(b2.map((r) => r.status)).toEqual(["moved", "moved"]);
    expect(c.counts.moved).toBe(1);
  });

  it("an extra node with nothing to pair stays one-sided", () => {
    const a = doc(node("Aggregate", 10, 1, { Plans: [seq("a", 9)] }));
    const b = doc(node("Aggregate", 10, 1, { Plans: [seq("a", 9), seq("z", 1)] }));
    const c = comparePlanDocs(a, b);
    expect(c.rows.map((r) => r.status)).toEqual(["matched", "matched", "after-only"]);
    expect(c.rows[2].after?.relation).toBe("z");
  });

  it("finds the scans of a reordered join as moved, not as replaced by each other", () => {
    const a = doc(node("Hash Join", 20, 10, { Plans: [seq("orders", 8), node("Hash", 5, 10, { Plans: [seq("users", 4)] })] }));
    const b = doc(node("Hash Join", 12, 10, { Plans: [seq("users", 3), node("Hash", 5, 10, { Plans: [seq("orders", 6)] })] }));
    const c = comparePlanDocs(a, b);
    expect(c.rows.some((r) => r.status === "replaced")).toBe(false);
    expect(c.counts.moved).toBe(2);
    const orders = c.pairs.find((p) => p.before.relation === "orders")!;
    expect(orders.status).toBe("moved");
    expect(orders.after.relation).toBe("orders");
    expect(orders.delta.totalMs.diff).toBe(-2);
  });

  it("says when same-looking siblings were paired by position", () => {
    const a = doc(node("Append", 10, 20, { Plans: [seq("p", 4), seq("p", 5)] }));
    const b = doc(node("Append", 10, 20, { Plans: [seq("p", 3), seq("p", 6)] }));
    const c = comparePlanDocs(a, b);
    expect(c.rows.slice(1).every((r) => r.ambiguous)).toBe(true);
    expect(c.rows[0].ambiguous).toBe(false);
  });
});

describe("delta maths", () => {
  it("difference is after minus before; ratio is after over before", () => {
    expect(change(10, 2.5)).toEqual({ before: 10, after: 2.5, diff: -7.5, ratio: 0.25 });
    expect(describeChange(change(34, 10), "time")).toBe("3.4× faster");
    expect(describeChange(change(10, 20), "time")).toBe("2× slower");
    expect(describeChange(change(100, 40), "count")).toBe("2.5× fewer");
    expect(describeChange(change(10, 20), "cost")).toBe("2× costlier");
  });

  it("handles zero on either side without dividing by it", () => {
    expect(change(0, 0)).toEqual({ before: 0, after: 0, diff: 0, ratio: 1 });
    expect(describeChange(change(0, 0), "time")).toBe("no change");
    expect(change(0, 5).ratio).toBeNull();
    expect(describeChange(change(0, 5), "count")).toBe("more, from 0");
    expect(describeChange(change(5, 0), "time")).toBe("down to 0");
  });

  it("a missing field is not a zero", () => {
    expect(change(null, 5)).toEqual({ before: null, after: 5, diff: null, ratio: null });
    expect(describeChange(change(5, null), "time")).toBe("—");
  });

  it("calls a sliver of a change about the same", () => {
    expect(describeChange(change(100, 102), "time")).toBe("about the same");
  });

  it("headline uses only what both plans carry", () => {
    const a = doc(node("Seq Scan", 30, 5, { "Relation Name": "t", "Shared Hit Blocks": 100, "Shared Read Blocks": 900 }), 34, 0.4);
    const b = doc(node("Seq Scan", 9, 5, { "Relation Name": "t", "Shared Hit Blocks": 50 }), 10, 0.4);
    const c = comparePlanDocs(a, b);
    expect(c.mode).toBe("actual");
    const keys = c.headline.map((h) => h.key);
    expect(keys).toEqual(["execution", "planning", "hit", "rows"]);
    const exec = c.headline[0];
    expect(exec.change.diff).toBe(-24);
    expect(exec.text).toBe("3.4× faster");
    expect(c.headline.find((h) => h.key === "planning")!.text).toBe("no change");
  });

  it("without ANALYZE compares estimated cost and rows, and says they are estimates", () => {
    const est = (cost: number, rows: number): PlanDoc =>
      ({ Plan: { "Node Type": "Seq Scan", "Relation Name": "t", "Total Cost": cost, "Plan Rows": rows } }) as PlanDoc;
    const c = comparePlanDocs(est(1000, 50), est(250, 50));
    expect(c.mode).toBe("estimate");
    expect(c.mixedAnalyze).toBe(false);
    expect(c.headline.map((h) => [h.key, h.estimate])).toEqual([
      ["cost", true],
      ["rows", true],
    ]);
    expect(c.headline[0].text).toBe("4× cheaper");
  });

  it("falls back to estimates when only one side ran ANALYZE", () => {
    const a = doc(seq("t", 10));
    const b = { Plan: { "Node Type": "Seq Scan", "Relation Name": "t", "Total Cost": 50, "Plan Rows": 100 } } as PlanDoc;
    const c = comparePlanDocs(a, b);
    expect(c.mode).toBe("estimate");
    expect(c.mixedAnalyze).toBe(true);
    expect(c.headline.some((h) => h.key === "execution")).toBe(false);
  });

  it("per-node deltas carry inclusive and exclusive time, rows, loops and buffers", () => {
    const a = doc(node("Nested Loop", 20, 10, { Plans: [seq("a", 2), idx("b", "b_pk", 0.01, 1)] }));
    a.Plan.Plans![1]["Actual Loops"] = 1000;
    a.Plan.Plans![1]["Shared Hit Blocks"] = 3000;
    const b = doc(node("Nested Loop", 5, 10, { Plans: [seq("a", 2), idx("b", "b_pk", 0.002, 1)] }));
    b.Plan.Plans![1]["Actual Loops"] = 1000;
    b.Plan.Plans![1]["Shared Hit Blocks"] = 1000;
    const c = comparePlanDocs(a, b);
    const inner = c.pairs.find((p) => p.before.relation === "b")!;
    expect(inner.delta.totalMs.before).toBe(0.01);
    // Self-time multiplies by loops: 0.01 ms × 1000 = 10 ms.
    expect(inner.delta.selfMs.before).toBeCloseTo(10);
    expect(inner.delta.selfMs.after).toBeCloseTo(2);
    expect(inner.delta.loops.diff).toBe(0);
    expect(inner.delta.hit.diff).toBe(-2000);
    expect(inner.delta.read.diff).toBeNull();
  });

  it("names the biggest improvement and regression by self-time", () => {
    const a = doc(node("Hash Join", 30, 10, { Plans: [seq("a", 20), node("Hash", 3, 10, { Plans: [seq("b", 2)] })] }));
    const b = doc(node("Hash Join", 22, 10, { Plans: [idx("a", "a_ix", 1), node("Hash", 15, 10, { Plans: [seq("b", 14)] })] }));
    const c = comparePlanDocs(a, b);
    expect(c.best?.before.relation).toBe("a");
    expect(c.best?.status).toBe("replaced");
    expect(c.worst?.before.relation).toBe("b");
  });

  it("names nothing when nothing moved past the noise floor", () => {
    const a = doc(seq("t", 1));
    const c = comparePlanDocs(a, doc(seq("t", 1.01)));
    expect(c.best).toBeNull();
    expect(c.worst).toBeNull();
  });
});

describe("text and JSON", () => {
  const TEXT_BEFORE = [
    "Sort  (cost=92391.90..93141.90 rows=300000 width=85) (actual time=143.935..157.570 rows=300000.00 loops=1)",
    "  Sort Key: created_at",
    "  Buffers: shared hit=383 read=4295",
    "  ->  Seq Scan on events  (cost=0.00..7672.00 rows=300000 width=85) (actual time=0.055..24.336 rows=300000.00 loops=1)",
    "        Filter: (kind = 'click'::text)",
    "        Buffers: shared hit=377 read=4295",
    "Planning Time: 1.319 ms",
    "Execution Time: 168.402 ms",
  ].join("\n");
  const JSON_BEFORE = JSON.stringify([
    {
      Plan: {
        "Node Type": "Sort",
        "Parallel Aware": false,
        "Startup Cost": 92391.9,
        "Total Cost": 93141.9,
        "Plan Rows": 300000,
        "Plan Width": 85,
        "Actual Startup Time": 143.935,
        "Actual Total Time": 157.57,
        "Actual Rows": 300000,
        "Actual Loops": 1,
        "Sort Key": ["created_at"],
        "Shared Hit Blocks": 383,
        "Shared Read Blocks": 4295,
        Plans: [
          {
            "Node Type": "Seq Scan",
            "Parallel Aware": false,
            "Relation Name": "events",
            "Startup Cost": 0,
            "Total Cost": 7672,
            "Plan Rows": 300000,
            "Plan Width": 85,
            "Actual Startup Time": 0.055,
            "Actual Total Time": 24.336,
            "Actual Rows": 300000,
            "Actual Loops": 1,
            Filter: "(kind = 'click'::text)",
            "Shared Hit Blocks": 377,
            "Shared Read Blocks": 4295,
          },
        ],
      },
      "Planning Time": 1.319,
      "Execution Time": 168.402,
    },
  ]);
  const TEXT_AFTER = [
    "Index Scan using events_created_at_idx on events  (cost=0.42..9000.00 rows=300000 width=85) (actual time=0.020..40.100 rows=300000.00 loops=1)",
    "  Filter: (kind = 'click'::text)",
    "  Buffers: shared hit=5000",
    "Planning Time: 0.300 ms",
    "Execution Time: 49.500 ms",
  ].join("\n");

  it("reads both formats", () => {
    expect(readPlanDoc(TEXT_BEFORE)?.format).toBe("text");
    expect(readPlanDoc(JSON_BEFORE)?.format).toBe("json");
    expect(readPlanDoc("not a plan")).toBeNull();
    expect(readPlanDoc('{"no":"plan"}')).toBeNull();
  });

  it("the same plan in text and in JSON compares as identical", () => {
    const c = comparePlanDocs(readPlanDoc(TEXT_BEFORE)!.doc, readPlanDoc(JSON_BEFORE)!.doc);
    expect(c.rows.map((r) => r.status)).toEqual(["matched", "matched"]);
    for (const h of c.headline) expect(h.change.diff).toBe(0);
    for (const p of c.pairs) {
      expect(p.delta.totalMs.diff).toBe(0);
      expect(p.delta.selfMs.diff).toBeCloseTo(0);
      expect(p.delta.hit.diff).toBe(0);
      expect(p.delta.read.diff).toBe(0);
    }
  });

  it("gives the same comparison whichever format the before plan came in", () => {
    const after = readPlanDoc(TEXT_AFTER)!.doc;
    const fromText = comparePlanDocs(readPlanDoc(TEXT_BEFORE)!.doc, after);
    const fromJson = comparePlanDocs(readPlanDoc(JSON_BEFORE)!.doc, after);
    expect(fromJson.headline).toEqual(fromText.headline);
    expect(fromJson.rows.map((r) => r.status)).toEqual(fromText.rows.map((r) => r.status));
    expect(fromText.headline.find((h) => h.key === "execution")!.text).toBe("3.4× faster");
    // The Sort is gone (the index returns rows in order), and the Seq Scan it
    // sat on became the Index Scan now at the top: replaced, from elsewhere.
    expect(fromText.rows.map((r) => r.status)).toEqual(["before-only", "replaced", "replaced"]);
    expect(fromText.counts).toMatchObject({ replaced: 1, "before-only": 1 });
    // The index scan's own time is longer than the seq scan's was; the win is
    // the Sort that went away, which has no counterpart to pair it with.
    expect(fromText.worst?.before.type).toBe("Seq Scan");
    expect(fromText.worst?.after.type).toBe("Index Scan");
  });
});

describe("sameSql", () => {
  it("ignores case, whitespace, comments and a trailing semicolon", () => {
    expect(sameSql("select * from t where a = 1;", "SELECT *\n  FROM t -- note\n WHERE a = 1")).toBe(true);
    expect(sameSql("select 1", "select 2")).toBe(false);
  });
  it("cannot tell when a side has no SQL", () => {
    expect(sameSql(null, "select 1")).toBeNull();
  });
});
