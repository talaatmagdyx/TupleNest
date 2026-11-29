import { describe, expect, it } from "vitest";
import {
  NOTIFY_DEFAULTS,
  countText,
  durationText,
  normalizeSettings,
  noticeFor,
  shouldNotify,
  type RunEnd,
} from "./notify";

const rows = (n: number, known = true) => ({
  columns: [{ name: "id", dbType: "int4" }],
  totalRows: n,
  totalKnown: known,
  rowsAffected: null,
});

describe("long-run notifications: when", () => {
  const run = (ms: number): RunEnd => ({ kind: "query", ms, outcome: "ok" });

  it("needs the threshold or longer", () => {
    expect(shouldNotify(run(9_999), NOTIFY_DEFAULTS, false)).toBe(false);
    expect(shouldNotify(run(10_000), NOTIFY_DEFAULTS, false)).toBe(true);
    expect(shouldNotify(run(4_000), { enabled: true, thresholdS: 3 }, false)).toBe(true);
  });

  it("never while the window is focused, or when it is off", () => {
    expect(shouldNotify(run(60_000), NOTIFY_DEFAULTS, true)).toBe(false);
    expect(shouldNotify(run(60_000), { enabled: false, thresholdS: 10 }, false)).toBe(false);
  });

  it("is on by default, at 10 seconds, and reads stored settings defensively", () => {
    expect(NOTIFY_DEFAULTS).toEqual({ enabled: true, thresholdS: 10 });
    expect(normalizeSettings(null)).toEqual(NOTIFY_DEFAULTS);
    expect(normalizeSettings({ enabled: false })).toEqual({ enabled: false, thresholdS: 10 });
    expect(normalizeSettings({ enabled: true, thresholdS: 30 })).toEqual({ enabled: true, thresholdS: 30 });
    expect(normalizeSettings({ thresholdS: 0 }).thresholdS).toBe(10);
    expect(normalizeSettings({ thresholdS: 99_999 }).thresholdS).toBe(10);
    expect(normalizeSettings({ thresholdS: "5" }).thresholdS).toBe(10);
    expect(normalizeSettings({ enabled: "yes" }).enabled).toBe(true);
  });
});

describe("long-run notifications: what", () => {
  it("says how long and how many rows", () => {
    expect(noticeFor({ kind: "query", ms: 42_300, outcome: "ok", result: rows(1_204) })).toEqual({
      title: "TupleNest",
      body: "Query finished in 42 s: 1,204 rows",
    });
    expect(noticeFor({ kind: "query", ms: 12_000, outcome: "ok", result: rows(1) }).body).toBe(
      "Query finished in 12 s: 1 row",
    );
    expect(noticeFor({ kind: "query", ms: 12_000, outcome: "ok", result: rows(20_000, false) }).body).toBe(
      "Query finished in 12 s: 20,000+ rows",
    );
    expect(
      noticeFor({ kind: "query", ms: 12_000, outcome: "ok", result: { columns: [], totalRows: 0, rowsAffected: 3 } }).body,
    ).toBe("Query finished in 12 s: 3 rows affected");
  });

  it("says failed or cancelled, and nothing of the error", () => {
    expect(noticeFor({ kind: "query", ms: 61_000, outcome: "failed" }).body).toBe("Query failed after 1 min 1 s");
    expect(noticeFor({ kind: "query", ms: 15_000, outcome: "cancelled" }).body).toBe("Query cancelled after 15 s");
    expect(noticeFor({ kind: "script", ms: 15_000, outcome: "ok" }).body).toBe("Script finished in 15 s");
  });

  it("carries only timing and counts, whatever the result held", () => {
    // Extra fields a caller might pass along: none reaches the text.
    const e = {
      kind: "query",
      ms: 20_000,
      outcome: "ok",
      result: { ...rows(2), sql: "SELECT secret FROM vault", rows: [["hunter2"]] },
    } as unknown as RunEnd;
    const n = noticeFor(e);
    expect(JSON.stringify(n)).not.toMatch(/secret|vault|hunter2|SELECT/);
    expect(n.body).toBe("Query finished in 20 s: 2 rows");
  });

  it("writes durations people read at a glance", () => {
    expect(durationText(400)).toBe("0 s");
    expect(durationText(42_499)).toBe("42 s");
    expect(durationText(120_000)).toBe("2 min");
    expect(durationText(125_000)).toBe("2 min 5 s");
    expect(durationText(3_600_000)).toBe("1 h");
    expect(durationText(3_780_000)).toBe("1 h 3 min");
    expect(countText({ columns: [], totalRows: 0, rowsAffected: 1 })).toBe("1 row affected");
  });
});
