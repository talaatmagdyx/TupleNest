import { beforeEach, describe, expect, it } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, RESULT, backend, type Backend } from "./test/backend";
import type { QueryResult } from "./ipc/types";

/*
 * The heavy-query warning: on a prod PostgreSQL connection a SELECT or write
 * is planned first (a plain detached EXPLAIN) and confirmed when its largest
 * sequential scan reads more rows than the threshold.
 */

let be: Backend;

/** A detached EXPLAIN's answer: one Seq Scan of `rows` rows. */
const planOf = (rows: number): QueryResult =>
  ({
    columns: [{ name: "QUERY PLAN", dbType: "json" }],
    totalRows: 1,
    storedRows: 1,
    truncated: false,
    rowsAffected: null,
    rows: [[JSON.stringify([{ Plan: { "Node Type": "Seq Scan", "Relation Name": "events", Schema: "public", "Plan Rows": rows } }])]],
  }) as unknown as QueryResult;

let planRows = 50_000_000;
beforeEach(() => {
  be = backend();
  planRows = 50_000_000;
  be.on("pg_query", (a) => (a.detached ? planOf(planRows) : RESULT));
});

const connectTo = async (name: string) => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), `Connect to ${name}`);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

const runSql = async (user: ReturnType<typeof userEvent.setup>, sql: string) => {
  const ta = screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;
  fireEvent.change(ta, { target: { value: sql } });
  ta.focus();
  ta.setSelectionRange(sql.length, sql.length);
  await user.keyboard("{Meta>}{Enter}{/Meta}");
};

const explains = () => be.sent("pg_query").filter((q) => q.detached).map((q) => String(q.sql));
const ran = () => be.sent("pg_query").filter((q) => !q.detached).map((q) => String(q.sql));
const settle = () => new Promise((r) => setTimeout(r, 100));

describe("heavy-query warning", () => {
  it("asks before a SELECT the planner thinks reads more than the threshold", async () => {
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    expect(await screen.findByText(/about 50,000,000 rows read by a sequential scan of/)).toBeInTheDocument();
    expect(screen.getByText("public.events")).toBeInTheDocument();
    expect(explains()).toEqual(["EXPLAIN (FORMAT JSON)\nselect * from events"]);
    expect(ran()).toEqual([]);
  });

  it("runs nothing when the user backs out", async () => {
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    await user.click(await screen.findByRole("button", { name: /Don.t run it/ }));
    await settle();
    expect(ran()).toEqual([]);
  });

  it("runs the statement once the user says Run anyway", async () => {
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    await user.click(await screen.findByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(ran()).toEqual(["select * from events"]));
  });

  it("stays quiet at the threshold and below it", async () => {
    planRows = 10_000_000;
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    await waitFor(() => expect(ran()).toEqual(["select * from events"]));
    expect(explains()).toHaveLength(1);
    expect(screen.queryByText(/may read a lot of rows/)).not.toBeInTheDocument();
  });

  it("runs as normal when the EXPLAIN itself fails", async () => {
    be.on("pg_query", (a) => {
      if (a.detached) throw new Error("there is no parameter $1 [SQLSTATE 42P02]");
      return RESULT;
    });
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    await waitFor(() => expect(ran()).toEqual(["select * from events"]));
    expect(screen.queryByText(/may read a lot of rows/)).not.toBeInTheDocument();
  });

  it("never asks for ANALYZE", async () => {
    const user = await connectTo("prod db");
    await runSql(user, "delete from events where id > 0");
    // Every write on prod asks first; then the heavy-query check runs.
    await user.click(await screen.findByRole("button", { name: /^Run anyway$/ }));
    await screen.findByText(/may read a lot of rows/);
    expect(explains().every((q) => !/analy[sz]e/i.test(q))).toBe(true);
  });

  it("is not asked on a dev connection", async () => {
    const user = await connectTo("local dev");
    await runSql(user, "select * from events");
    await waitFor(() => expect(ran()).toEqual(["select * from events"]));
    expect(explains()).toEqual([]);
  });

  it("is not asked for DDL, which the guard and the lock notes cover", async () => {
    const user = await connectTo("prod db");
    await runSql(user, "create index concurrently on events (id)");
    await user.click(await screen.findByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(ran()).toHaveLength(1));
    expect(explains()).toEqual([]);
  });

  it("is not asked when switched off in Settings", async () => {
    be.on("settings_get", (a) => (a.key === "run_settings" ? { heavyWarn: false, heavyRows: 10_000_000 } : a.key === "tour_done" ? true : null));
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    await waitFor(() => expect(ran()).toEqual(["select * from events"]));
    expect(explains()).toEqual([]);
  });

  it("follows the threshold set in Settings", async () => {
    planRows = 2_000;
    be.on("settings_get", (a) => (a.key === "run_settings" ? { heavyWarn: true, heavyRows: 1_000 } : a.key === "tour_done" ? true : null));
    const user = await connectTo("prod db");
    await runSql(user, "select * from events");
    expect(await screen.findByText(/about 2,000 rows/)).toBeInTheDocument();
  });

  it("applies to each statement of a script", async () => {
    be.on("pg_query", (a) => (a.detached ? planOf(String(a.sql).includes("events") ? 50_000_000 : 5) : RESULT));
    const user = await connectTo("prod db");
    const ta = screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;
    fireEvent.change(ta, { target: { value: "select 1 from users; select * from events; select 3 from users" } });
    ta.focus();
    await user.keyboard("{Meta>}{Shift>}{Enter}{/Shift}{/Meta}");
    await screen.findByText(/may read a lot of rows/);
    expect(ran()).toEqual(["select 1 from users"]);
    await user.click(screen.getByRole("button", { name: /Don.t run it/ }));
    expect(await screen.findByText(/stopped before statement 2 of 3/)).toBeInTheDocument();
    expect(ran()).toEqual(["select 1 from users"]);
    expect(explains()).toHaveLength(2);
  });

  describe("inside an open transaction", () => {
    /** The server's view of the transaction, following what was run. */
    const trackTransaction = () => {
      let open = false;
      be.on("pg_in_transaction", () => open);
      be.on("pg_query", (a) => {
        if (a.detached) return planOf(planRows);
        const sql = String(a.sql).trim().toLowerCase();
        if (sql === "begin") open = true;
        if (sql === "commit" || sql === "rollback") open = false;
        return RESULT;
      });
    };

    it("sends no EXPLAIN while the server has a transaction open", async () => {
      be.on("pg_in_transaction", () => true);
      const user = await connectTo("prod db");
      await runSql(user, "select * from events");
      await waitFor(() => expect(ran()).toEqual(["select * from events"]));
      expect(explains()).toEqual([]);
      expect(screen.queryByText(/may read a lot of rows/)).not.toBeInTheDocument();
    });

    it("sends none after a BEGIN typed in the editor, which the UI never hears of", async () => {
      trackTransaction();
      const user = await connectTo("prod db");
      await runSql(user, "begin");
      await waitFor(() => expect(ran()).toEqual(["begin"]));
      await runSql(user, "select * from events");
      await waitFor(() => expect(ran()).toEqual(["begin", "select * from events"]));
      expect(explains()).toEqual([]);
    });

    it("sends none inside a script after its BEGIN, and checks again after its COMMIT", async () => {
      trackTransaction();
      planRows = 5;
      const user = await connectTo("prod db");
      const ta = screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;
      fireEvent.change(ta, {
        target: { value: "select 1 from a; begin; select * from events; commit; select 2 from b" },
      });
      ta.focus();
      await user.keyboard("{Meta>}{Shift>}{Enter}{/Shift}{/Meta}");
      await screen.findByText(/Script: 5 of 5/);
      expect(explains()).toEqual(["EXPLAIN (FORMAT JSON)\nselect 1 from a", "EXPLAIN (FORMAT JSON)\nselect 2 from b"]);
    });

    it("sends none when the transaction check itself fails", async () => {
      be.on("pg_in_transaction", () => {
        throw new Error("Connection busy");
      });
      const user = await connectTo("prod db");
      await runSql(user, "select * from events");
      await waitFor(() => expect(ran()).toEqual(["select * from events"]));
      expect(explains()).toEqual([]);
    });

    it("still checks outside a transaction, having asked the server", async () => {
      const user = await connectTo("prod db");
      await runSql(user, "select * from events");
      await screen.findByText(/may read a lot of rows/);
      expect(be.sent("pg_in_transaction").length).toBeGreaterThan(0);
      expect(explains()).toHaveLength(1);
    });
  });

  it("is changed in Settings › General", async () => {
    const user = await connectTo("prod db");
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Open settings");
    await user.keyboard("{Enter}");
    await user.click(await screen.findByRole("checkbox", { name: /On/ }));
    await waitFor(() =>
      expect(be.sent("settings_set")).toContainEqual({ key: "run_settings", value: expect.objectContaining({ heavyWarn: false }) }),
    );
    const box = screen.getByRole("textbox", { name: "Heavy query threshold in rows" });
    expect(box).toBeDisabled();
  });
});
