import { describe, expect, it } from "vitest";
import { resultShape } from "./shape";
import type { QueryResult } from "../ipc/types";

describe("resultShape", () => {
  it("copies names, types and counts, and never the rows a result carries", () => {
    const r = {
      columns: [{ name: "email", dbType: "text" }],
      totalRows: 1,
      storedRows: 1,
      truncated: false,
      rowsAffected: null,
      elapsedMs: 7,
      rows: [["alice@example.com"]],
    } as QueryResult;
    const s = resultShape(r, null);
    expect(s).toEqual({
      columns: [{ name: "email", dbType: "text" }],
      rowCount: 1,
      stoppedAtLimit: false,
      elapsedMs: 7,
      rowsAffected: null,
      failed: false,
    });
    expect(JSON.stringify(s)).not.toContain("alice");
  });

  it("describes a write, a failure, and nothing at all", () => {
    const write = { columns: [], totalRows: 0, storedRows: 0, truncated: false, rowsAffected: 5, elapsedMs: 2 } as QueryResult;
    expect(resultShape(write, null)).toMatchObject({ columns: [], rowsAffected: 5 });
    expect(resultShape(null, "boom")).toMatchObject({ failed: true, columns: [] });
    expect(resultShape(null, null)).toBeNull();
  });
});
