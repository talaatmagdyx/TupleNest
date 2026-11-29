import { describe, expect, it } from "vitest";
import { splitStatements, statementAt } from "./complete";
import { runTarget, scriptStatements, scriptStatus, statementAtCursor, type ScriptReport } from "./script";

/** The statements to send, as text. */
const texts = (sql: string, dialect: "postgres" | "sqlite" = "postgres") =>
  splitStatements(sql, dialect)
    .filter((s) => !s.empty)
    .map((s) => s.text);

describe("splitStatements", () => {
  it("splits at top-level semicolons and trims each statement", () => {
    expect(texts("select 1;\n  select 2 ;\nselect 3")).toEqual(["select 1", "select 2", "select 3"]);
  });

  it("keeps a statement's offsets in the source", () => {
    const sql = "select 1;\n  select 2;";
    const [, s2] = splitStatements(sql);
    expect(sql.slice(s2.start, s2.end)).toBe("select 2");
  });

  it("does not split inside a string, an E'' string or a quoted identifier", () => {
    expect(texts("select ';'; select 2")).toEqual(["select ';'", "select 2"]);
    expect(texts("select 'it''s; fine'; select 2")).toEqual(["select 'it''s; fine'", "select 2"]);
    expect(texts("select E'a\\';b'; select 2")).toEqual(["select E'a\\';b'", "select 2"]);
    expect(texts('select 1 as "a;b"; select 2')).toEqual(['select 1 as "a;b"', "select 2"]);
  });

  it("does not split inside dollar-quoting, plain or tagged", () => {
    const fn = "create function f() returns int language plpgsql as $$ begin return 1; end $$";
    expect(texts(`${fn}; select f()`)).toEqual([fn, "select f()"]);
    const tagged = "do $body$ begin perform 1; perform 2; end $body$";
    expect(texts(`${tagged}; select 1`)).toEqual([tagged, "select 1"]);
  });

  it("does not split inside comments, nested block comments included", () => {
    expect(texts("select 1 -- a; b\n; select 2")).toEqual(["select 1 -- a; b", "select 2"]);
    expect(texts("select /* a /* b; */ c; */ 1; select 2")).toEqual(["select /* a /* b; */ c; */ 1", "select 2"]);
  });

  it("keeps a comment with the statement under it", () => {
    expect(texts("select 1;\n-- tuplenest:no-history\nalter role x password 'y'")).toEqual([
      "select 1",
      "-- tuplenest:no-history\nalter role x password 'y'",
    ]);
  });

  it("marks stretches of only comments and whitespace as empty", () => {
    const segs = splitStatements("select 1;\n-- the end\n");
    expect(segs.map((s) => s.empty)).toEqual([false, true]);
  });

  it("does not run a $1 parameter into a dollar-quote", () => {
    expect(texts("select $1; select $2")).toEqual(["select $1", "select $2"]);
  });

  it("keeps a SQL-standard function body whole (BEGIN ATOMIC … END)", () => {
    const fn =
      "create or replace function f(a int) returns int language sql begin atomic select case when a > 0 then 1 else 0 end; select 2; end";
    expect(texts(`${fn}; select 3`)).toEqual([fn, "select 3"]);
  });

  it("keeps a CREATE RULE's action list whole", () => {
    const rule = "create rule r as on insert to t do also (insert into a values (1); insert into b values (2))";
    expect(texts(`${rule}; select 1`)).toEqual([rule, "select 1"]);
  });

  it("splits a plain statement at a semicolon after a stray parenthesis", () => {
    // Balancing parentheses is only for CREATE RULE: anything else is split,
    // so broken text can never reach the server as two statements in one.
    expect(texts("select (1; select 2")).toEqual(["select (1", "select 2"]);
  });

  it("does not treat a column named begin as a block outside a trigger", () => {
    expect(texts("select begin from t; select 2")).toEqual(["select begin from t", "select 2"]);
  });

  describe("SQLite", () => {
    it("reads [brackets] and `backticks` as quoted names", () => {
      expect(texts("select [a;b] from t; select `c;d`", "sqlite")).toEqual(["select [a;b] from t", "select `c;d`"]);
      // PostgreSQL has no such quotes: there `[` is a subscript.
      expect(texts("select a[1]; select 2")).toEqual(["select a[1]", "select 2"]);
    });

    it("keeps a trigger body whole, CASE … END inside it included", () => {
      const trg =
        "create temp trigger if not exists t after insert on a begin insert into b values (case when new.x then 1 else 0 end); update c set n = n + 1; end";
      expect(texts(`${trg}; select 1`, "sqlite")).toEqual([trg, "select 1"]);
    });

    it("has no dollar-quoting: $name is a parameter", () => {
      expect(texts("select $a; select $a", "sqlite")).toEqual(["select $a", "select $a"]);
    });

    it("ends a block comment at the first close, as SQLite does", () => {
      expect(texts("select /* a /* b */ 1; select 2", "sqlite")).toEqual(["select /* a /* b */ 1", "select 2"]);
    });
  });

  it("is what completion's statementAt reads too", () => {
    const sql = "select $$a;b$$ from t; select 2 from users";
    expect(statementAt(sql, sql.length).text.trim()).toBe("select 2 from users");
  });
});

describe("statementAtCursor", () => {
  const at = (sql: string, cursor: number) => statementAtCursor(sql, cursor, "postgres")?.text;

  it("finds the statement the cursor is in", () => {
    const sql = "select 1;\nselect 2;\nselect 3;";
    expect(at(sql, 0)).toBe("select 1");
    expect(at(sql, 13)).toBe("select 2");
    expect(at(sql, sql.length - 2)).toBe("select 3");
  });

  it("takes the statement just ended when the cursor sits after its semicolon", () => {
    const sql = "select 1;  \nselect 2;";
    expect(at(sql, 9)).toBe("select 1");
    expect(at(sql, 11)).toBe("select 1");
  });

  it("takes the statement after when the cursor is on the next line", () => {
    const sql = "select 1;\n\nselect 2;";
    expect(at(sql, 10)).toBe("select 2");
  });

  it("takes the statement after when nothing before it is a statement", () => {
    // A stray leading `;` leaves an empty first segment with the cursor in it.
    expect(at(";\nselect 1; select 2", 0)).toBe("select 1");
  });

  it("takes the one before when the cursor is in a trailing comment", () => {
    const sql = "select 1;\nselect 2;\n-- notes";
    expect(at(sql, sql.length)).toBe("select 2");
  });
});

describe("runTarget", () => {
  const end = (sql: string) => runTarget(sql, sql.length, sql.length, "postgres");

  it("sends an editor of one statement exactly as typed, as before", () => {
    expect(end("select 1;\n")).toEqual({ kind: "all", sql: "select 1;\n", span: { start: 0, end: 8 } });
    expect(end("-- just a note\nselect 1")).toMatchObject({ kind: "all", sql: "-- just a note\nselect 1" });
  });

  it("sends only the statement under the cursor when there are several", () => {
    const sql = "select 1;\nselect 2;";
    expect(runTarget(sql, 3, 3, "postgres")).toEqual({ kind: "one", sql: "select 1", span: { start: 0, end: 8 } });
    expect(end(sql)).toMatchObject({ kind: "one", sql: "select 2" });
  });

  it("sends the selection when there is one", () => {
    const sql = "select 1, 2 from t";
    expect(runTarget(sql, 0, 11, "postgres")).toEqual({ kind: "one", sql: "select 1, 2", span: { start: 0, end: 11 } });
  });

  it("refuses a selection of several statements: that is Run script", () => {
    const sql = "select 1; select 2; select 3";
    expect(runTarget(sql, 0, sql.length, "postgres")).toEqual({ kind: "many", count: 3 });
  });

  it("has nothing to run in a selection of only comments", () => {
    expect(runTarget("-- a\nselect 1", 0, 4, "postgres")).toEqual({ kind: "empty" });
    expect(end("   ")).toEqual({ kind: "empty" });
  });

  it("never sends text holding two statements", () => {
    for (const sql of ["select 1; select 2", "select 1;\nselect 2;\n", "create table a(x int); insert into a values (1)"]) {
      for (let c = 0; c <= sql.length; c++) {
        const t = runTarget(sql, c, c, "postgres");
        if (t.kind === "one" || t.kind === "all") {
          expect(splitStatements(t.sql).filter((s) => !s.empty)).toHaveLength(1);
        }
      }
    }
  });
});

describe("scriptStatements", () => {
  it("is every statement of the editor, in order", () => {
    expect(scriptStatements("select 1;\n-- c\nselect 2;", 0, 0, "postgres").map((s) => s.text)).toEqual([
      "select 1",
      "-- c\nselect 2",
    ]);
  });

  it("is the selection's statements when there is a selection, at their offsets", () => {
    const sql = "select 1; select 2; select 3";
    const got = scriptStatements(sql, 10, sql.length, "postgres");
    expect(got.map((s) => s.text)).toEqual(["select 2", "select 3"]);
    expect(sql.slice(got[0].start, got[0].end)).toBe("select 2");
  });
});

describe("scriptStatus", () => {
  const report = (statuses: ScriptReport["steps"][number]["status"][], done = true, at = -1): ScriptReport => ({
    steps: statuses.map((status, i) => ({ sql: `s${i}`, span: { start: 0, end: 0 }, status, ms: 10, error: status === "error" ? "boom\nDETAIL: x" : undefined })),
    at,
    done,
  });

  it("says how far it has got while it runs", () => {
    expect(scriptStatus(report(["ok", "ok", "running", "pending"], false, 2)).text).toBe("Running statement 3 of 4…");
  });

  it("says where it stopped and why", () => {
    expect(scriptStatus(report(["ok", "error", "skipped"])).text).toBe("Script stopped at statement 2 of 3: boom");
    expect(scriptStatus(report(["ok", "declined", "skipped"])).text).toMatch(/before statement 2 of 3/);
    expect(scriptStatus(report(["ok", "cancelled", "skipped"])).text).toMatch(/cancelled at statement 2 of 3/);
  });

  it("totals the time when every statement ran", () => {
    expect(scriptStatus(report(["ok", "ok"]))).toEqual({ icon: "✓", text: "Script: 2 of 2 statements ran in 20 ms", ok: true });
  });
});
