import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import type { CellEdit, EditTarget } from "../lib/dml";
import { useRowEdits } from "./useRowEdits";

const invokeMock = vi.mocked(invoke);

const TARGET: EditTarget = {
  schema: "public",
  table: "users",
  pk: [{ name: "id", index: 0 }],
  writable: [false, true],
};

const edit = (over: Partial<CellEdit> = {}): CellEdit => ({
  rowKey: "[1]",
  pkValues: [1],
  column: "name",
  value: "new",
  oldValue: "old",
  ...over,
});

const cmds = () => invokeMock.mock.calls.map((c) => c[0]);
/** Every SQL string sent through pg_query, in order. */
const sqls = () =>
  invokeMock.mock.calls
    .filter((c) => c[0] === "pg_query")
    .map((c) => (c[1] as { sql: string }).sql);
/** The server reporting how many rows each statement actually touched. */
const affects = (...counts: (number | null)[]) => {
  let i = 0;
  invokeMock.mockImplementation(async (c: string, a?: unknown) => {
    if (c !== "pg_query") return undefined as never;
    const sql = (a as { sql: string }).sql;
    // Savepoint bookkeeping is not a row-affecting statement.
    if (/^(SAVEPOINT|RELEASE|ROLLBACK TO)/i.test(sql)) return { rowsAffected: null } as never;
    return { rowsAffected: counts[i++] ?? 1 } as never;
  });
};

/** Reject only the Nth invoke, leaving the rest to succeed. */
const failOn = (cmd: string, msg: string) => {
  invokeMock.mockImplementation(async (c: string) => {
    if (c === cmd) return Promise.reject(msg) as never;
    return undefined as never;
  });
};

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(undefined);
});

const stage = (result: { current: ReturnType<typeof useRowEdits> }, ...es: CellEdit[]) =>
  act(() => es.forEach((e) => result.current.stage(e)));

const apply = async (result: { current: ReturnType<typeof useRowEdits> }, inTx = false, target: EditTarget | null = TARGET) => {
  let out;
  await act(async () => void (out = await result.current.apply({ target, inTx })));
  return out as unknown as Awaited<ReturnType<ReturnType<typeof useRowEdits>["apply"]>>;
};

describe("useRowEdits — staging", () => {
  it("starts with nothing staged", () => {
    const { result } = renderHook(() => useRowEdits(0));
    expect(result.current.edits).toEqual([]);
  });

  it("keeps one edit per cell — a second is a correction, not a second write", () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit({ value: "first" }), edit({ value: "second" }));
    expect(result.current.edits).toHaveLength(1);
    expect(result.current.edits[0].value).toBe("second");
  });

  it("corrects a cell in place rather than moving it down the review list", () => {
    // The review list is read top to bottom before the user approves a write.
    // Re-ordering it under them as they retype is how the wrong line gets read.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit({ column: "name" }), edit({ column: "email" }), edit({ column: "name", value: "fixed" }));
    expect(result.current.edits.map((e) => e.column)).toEqual(["name", "email"]);
    expect(result.current.edits[0].value).toBe("fixed");
  });

  it("keeps different cells of the same row apart", () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit({ column: "name" }), edit({ column: "email" }));
    expect(result.current.edits).toHaveLength(2);
  });

  it("keeps the same column of different rows apart", () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit({ rowKey: "[1]" }), edit({ rowKey: "[2]", pkValues: [2] }));
    expect(result.current.edits).toHaveLength(2);
  });

  it("discards everything, including a stale error", () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    act(() => result.current.setReviewOpen(true));
    act(() => result.current.discard());
    expect(result.current.edits).toEqual([]);
    expect(result.current.reviewOpen).toBe(false);
    expect(result.current.applyError).toBeNull();
  });
});

describe("useRowEdits — a new result invalidates the staged set", () => {
  it("drops edits when the epoch changes", () => {
    // Row keys address the rows of the result they were made against. Carrying
    // them onto a new result would write them to whatever now sits at that key.
    const { result, rerender } = renderHook(({ e }) => useRowEdits(e), { initialProps: { e: 0 } });
    stage(result, edit());
    rerender({ e: 1 });
    expect(result.current.edits).toEqual([]);
  });

  it("closes the review with them", () => {
    const { result, rerender } = renderHook(({ e }) => useRowEdits(e), { initialProps: { e: 0 } });
    stage(result, edit());
    act(() => result.current.setReviewOpen(true));
    rerender({ e: 1 });
    expect(result.current.reviewOpen).toBe(false);
  });

  it("keeps them when the epoch has not changed", () => {
    const { result, rerender } = renderHook(({ e }) => useRowEdits(e), { initialProps: { e: 7 } });
    stage(result, edit());
    rerender({ e: 7 });
    expect(result.current.edits).toHaveLength(1);
  });
});

describe("useRowEdits — applying on its own", () => {
  it("writes inside a transaction it opens and commits", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    const out = await apply(result);
    expect(out).toEqual({ kind: "applied", count: 1 });
    // The confirmation for the write is fetched just before it is sent.
    expect(cmds()).toEqual(["pg_in_transaction", "pg_begin", "pg_approve", "pg_query", "pg_commit"]);
  });

  it("sends the values as parameters, not as SQL text", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit({ value: "Robert'); DROP TABLE users;--" }));
    await apply(result);
    const call = invokeMock.mock.calls.find((c) => c[0] === "pg_query")?.[1] as { sql: string; params: unknown[] };
    expect(call.params).toContain("Robert'); DROP TABLE users;--");
    expect(call.sql).not.toContain("DROP TABLE");
  });

  it("clears the staged set only after the commit lands", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    await apply(result);
    expect(result.current.edits).toEqual([]);
    expect(result.current.reviewOpen).toBe(false);
  });

  it("rolls the whole set back when one statement fails", async () => {
    // All-or-nothing: a partial write leaves the grid and the table disagreeing
    // with nothing to say where it stopped.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit({ rowKey: "[1]" }), edit({ rowKey: "[2]", pkValues: [2] }));
    failOn("pg_query", "null value in column violates not-null constraint");
    const out = await apply(result);
    expect(out).toMatchObject({ kind: "error", message: expect.stringContaining("not-null") });
    expect(cmds()).toContain("pg_rollback");
    expect(cmds()).not.toContain("pg_commit");
  });

  it("keeps the edits staged after a failure so they can be fixed", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    failOn("pg_query", "boom");
    await apply(result);
    expect(result.current.edits).toHaveLength(1);
    expect(result.current.applyError).toContain("boom");
  });

  it("reports the original error even when the rollback also fails", async () => {
    // The session being gone is often *why* the write failed. "rollback failed"
    // would replace the only message that explains anything.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    invokeMock.mockImplementation(async (c: string) => {
      if (c === "pg_query") return Promise.reject("connection closed") as never;
      if (c === "pg_rollback") return Promise.reject("no connection") as never;
      return undefined as never;
    });
    const out = await apply(result);
    expect(out).toMatchObject({ kind: "error", message: expect.stringContaining("connection closed") });
    expect(result.current.applyError).toContain("connection closed");
  });

  it("does not open a transaction it cannot use", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    failOn("pg_begin", "already in a transaction");
    const out = await apply(result);
    expect(out.kind).toBe("error");
    expect(cmds()).not.toContain("pg_query");
  });
});

describe("useRowEdits — checking what the server actually did", () => {
  /*
   * Every statement is keyed by a full primary key, so it must touch exactly
   * one row. This used to be unchecked: `invoke` was awaited and its result
   * thrown away, so an UPDATE matching zero rows — because another session had
   * deleted it — committed and reported "Applied 1 statement". The user
   * believed their edit landed; the row simply vanished on the next read.
   */
  it("refuses to call a zero-row UPDATE a success", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(0);
    const out = await apply(result);
    expect(out.kind).toBe("error");
    // The message covers both causes, because a zero-row result cannot tell
    // them apart: the row was deleted, re-keyed, or the cell was changed.
    expect(out).toMatchObject({ message: expect.stringContaining("changed since you loaded it") });
  });

  it("says the table may not be the one the query read, when the name was unqualified", async () => {
    // TN-002: zero rows is also what the server-side table test returns when
    // `users` means another schema's table on this session.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(0);
    const out = await apply(result, false, { ...TARGET, resolvedFrom: "users" });
    expect(out).toMatchObject({
      kind: "error",
      message: expect.stringMatching(/users does not mean public\.users on this session.*name the schema/s),
    });
    expect(cmds()).toContain("pg_rollback");
  });

  it("does not mention the search path when the query named the schema", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(0);
    const out = await apply(result);
    expect(out).toMatchObject({ message: expect.not.stringContaining("search_path") });
  });

  it("rolls back rather than committing a write that hit nothing", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(0);
    await apply(result);
    expect(cmds()).toContain("pg_rollback");
    expect(cmds()).not.toContain("pg_commit");
  });

  it("keeps the edits staged so the work is not lost", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(0);
    await apply(result);
    expect(result.current.edits).toHaveLength(1);
  });

  it("stops if a primary-key-keyed statement somehow matches more than one row", async () => {
    // Should be impossible. If it happens the key is not unique, and carrying
    // on would write to rows the user never saw.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(2);
    const out = await apply(result);
    expect(out).toMatchObject({ kind: "error", message: expect.stringContaining("matched 2") });
    expect(cmds()).toContain("pg_rollback");
  });

  it("commits when every statement touched exactly its row", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit(), edit({ rowKey: "[2]", pkValues: [2] }));
    affects(1, 1);
    const out = await apply(result);
    expect(out).toEqual({ kind: "applied", count: 2 });
    expect(cmds()).toContain("pg_commit");
  });

  it("does not fail when the backend reports no count at all", async () => {
    // rowsAffected is `number | null`; null means the server said nothing, not
    // that it changed nothing. Treating null as zero would break every write.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(null);
    expect((await apply(result)).kind).toBe("applied");
  });
});

describe("useRowEdits — joining the user's transaction", () => {
  it("does not open one of its own", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    const out = await apply(result, true);
    expect(out).toEqual({ kind: "staged", count: 1 });
    expect(cmds()).not.toContain("pg_begin");
  });

  it("joins a transaction the user typed BEGIN for, even though inTx is false", async () => {
    // inTx only follows the Begin button. Here the server says a transaction
    // is open; committing it would commit the user's own unrelated work.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    invokeMock.mockImplementation(async (c: string) => {
      if (c === "pg_in_transaction") return true as never;
      return { rowsAffected: 1 } as never;
    });
    const out = await apply(result, false);
    expect(out).toEqual({ kind: "staged", count: 1 });
    expect(cmds()).not.toContain("pg_begin");
    expect(cmds()).not.toContain("pg_commit");
    expect(sqls()[0]).toBe("SAVEPOINT tuplenest_edit");
  });

  it("brackets its writes in a savepoint so a failure cannot half-apply", async () => {
    // We cannot BEGIN inside their transaction and must not COMMIT it, so a
    // savepoint is the only way to undo our statements and nothing else.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    affects(1);
    await apply(result, true);
    expect(sqls()[0]).toBe("SAVEPOINT tuplenest_edit");
    const sent = sqls();
    expect(sent[sent.length - 1]).toBe("RELEASE SAVEPOINT tuplenest_edit");
  });

  it("rolls back to the savepoint — not the user's transaction — on failure", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit(), edit({ rowKey: "[2]", pkValues: [2] }));
    // First write lands, second finds the row gone.
    let n = 0;
    invokeMock.mockImplementation(async (c: string, a?: unknown) => {
      if (c !== "pg_query") return undefined as never;
      const sql = (a as { sql: string }).sql;
      if (/^(SAVEPOINT|RELEASE|ROLLBACK TO)/i.test(sql)) return { rowsAffected: null } as never;
      return { rowsAffected: n++ === 0 ? 1 : 0 } as never;
    });
    const out = await apply(result, true);
    expect(out.kind).toBe("error");
    expect(sqls()).toContain("ROLLBACK TO SAVEPOINT tuplenest_edit");
    // Their transaction is theirs; we never decide it.
    expect(cmds()).not.toContain("pg_rollback");
    expect(cmds()).not.toContain("pg_commit");
  });

  it("never commits a transaction it did not open", async () => {
    // A COMMIT here would also commit whatever else the user had pending —
    // work we did not write and cannot see.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    await apply(result, true);
    expect(cmds()).not.toContain("pg_commit");
  });

  it("never rolls back the user's transaction on failure", async () => {
    // Their transaction may hold work of theirs. Discarding it to clean up
    // after our failed statement destroys data we were never asked to touch.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    failOn("pg_query", "check constraint violated");
    const out = await apply(result, true);
    expect(out.kind).toBe("error");
    expect(cmds()).not.toContain("pg_rollback");
  });
});

describe("useRowEdits — refusing", () => {
  it("writes nothing when nothing is staged", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    expect(await apply(result)).toEqual({ kind: "noop" });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("writes nothing when the result maps to no single table", async () => {
    // A join or an expression column has no safe row identity to write back to.
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    expect(await apply(result, false, null)).toEqual({ kind: "noop" });
    expect(invokeMock).not.toHaveBeenCalled();
  });
});

describe("useRowEdits — applying flag", () => {
  it("clears however the write ends", async () => {
    const { result } = renderHook(() => useRowEdits(0));
    stage(result, edit());
    await apply(result);
    expect(result.current.applying).toBe(false);

    failOn("pg_query", "boom");
    await apply(result);
    expect(result.current.applying).toBe(false);
  });
});
