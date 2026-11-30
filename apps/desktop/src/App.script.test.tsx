import { beforeEach, describe, expect, it, vi } from "vitest";
import { sendNotification } from "@tauri-apps/plugin-notification";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, RESULT, backend, type Backend } from "./test/backend";
import type { QueryResult } from "./ipc/types";

/*
 * Run takes the statement under the cursor (or the selection); Run script
 * runs every statement, one call each, through the same guard, prompt and
 * transaction rules as Run. Neither ever sends two statements in one call.
 */

let be: Backend;
beforeEach(() => {
  be = backend();
});

type User = ReturnType<typeof userEvent.setup>;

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

/** Put `sql` in the editor with the caret (or selection) at `from`..`to`. */
const editor = (sql: string, from = sql.length, to = from) => {
  const ta = screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;
  fireEvent.change(ta, { target: { value: sql } });
  ta.focus();
  ta.setSelectionRange(from, to);
  return ta;
};

/** What reached the server for the window's own runs (not EXPLAIN's). */
const ran = () => be.sent("pg_query").filter((q) => !q.detached).map((q) => String(q.sql));

const runKey = (user: User) => user.keyboard("{Meta>}{Enter}{/Meta}");
const scriptKey = (user: User) => user.keyboard("{Meta>}{Shift>}{Enter}{/Shift}{/Meta}");

const NO_ROWS: QueryResult = { ...RESULT, columns: [], totalRows: 0, storedRows: 0, rowsAffected: 1, elapsedMs: 2 } as QueryResult;

describe("Run — the statement under the cursor", () => {
  it("sends an editor of one statement exactly as it is, as before", async () => {
    const user = await connectTo("local dev");
    editor("select 1;\n", 3);
    await runKey(user);
    await waitFor(() => expect(ran()).toEqual(["select 1;\n"]));
  });

  it("sends only the statement the cursor is in", async () => {
    const user = await connectTo("local dev");
    editor("select 1;\nselect 2;\nselect 3;", 12);
    await runKey(user);
    await waitFor(() => expect(ran()).toEqual(["select 2"]));
  });

  it("sends the selection when there is one", async () => {
    const user = await connectTo("local dev");
    editor("select 1, 2 from t", 0, 11);
    await runKey(user);
    await waitFor(() => expect(ran()).toEqual(["select 1, 2"]));
  });

  it("does the same from the Run button", async () => {
    const user = await connectTo("local dev");
    editor("select 1;\nselect 2;", 2);
    await user.click(screen.getByRole("button", { name: /^Run(?! script)/ }));
    await waitFor(() => expect(ran()).toEqual(["select 1"]));
  });

  it("refuses a selection of several statements and points at Run script", async () => {
    const user = await connectTo("local dev");
    const sql = "select 1; select 2";
    editor(sql, 0, sql.length);
    await runKey(user);
    expect(await screen.findByText(/selection holds 2 statements/)).toBeInTheDocument();
    expect(ran()).toEqual([]);
  });

  it("highlights the statement that ran", async () => {
    const user = await connectTo("local dev");
    editor("select 1;\nselect 2;", 12);
    // Watched rather than polled: the highlight lasts under a second, and a
    // loaded test machine can take longer than that to look.
    const lit: string[] = [];
    const watch = new MutationObserver(() => {
      document.querySelectorAll(".eline.ran").forEach((el) => lit.push(el.textContent ?? ""));
    });
    watch.observe(document.body, { subtree: true, attributes: true, attributeFilter: ["class"], childList: true });
    await runKey(user);
    await waitFor(() => expect(lit.length).toBeGreaterThan(0));
    watch.disconnect();
    // Every line that was ever lit: a failure names the wrong ones.
    expect(lit.filter((t) => !t.includes("select 2"))).toEqual([]);
  });

  it("lights the copy the cursor is in when the same statement appears twice", async () => {
    const user = await connectTo("local dev");
    editor("select 1;\nselect 1;", 13);
    const lit: string[] = [];
    const watch = new MutationObserver(() => {
      document.querySelectorAll(".eline.ran .lnum").forEach((el) => lit.push(el.textContent ?? ""));
    });
    watch.observe(document.body, { subtree: true, attributes: true, attributeFilter: ["class"], childList: true });
    await runKey(user);
    await waitFor(() => expect(lit.length).toBeGreaterThan(0));
    watch.disconnect();
    // Line numbers, not text: both lines read the same.
    expect([...new Set(lit)]).toEqual(["2"]);
  });
});

describe("Run script", () => {
  it("runs every statement in order, one call each", async () => {
    const user = await connectTo("local dev");
    editor("create table a (x int);\ninsert into a values (1);\nselect * from a;");
    await scriptKey(user);
    await waitFor(() =>
      expect(ran()).toEqual(["create table a (x int)", "insert into a values (1)", "select * from a"]),
    );
    expect(await screen.findByText("Script: 3 of 3 statements ran in 0 ms")).toBeInTheDocument();
  });

  it("is on the toolbar", async () => {
    const user = await connectTo("local dev");
    editor("select 1; select 2");
    await user.click(screen.getByRole("button", { name: "Run script" }));
    await waitFor(() => expect(ran()).toEqual(["select 1", "select 2"]));
  });

  it("is in the palette", async () => {
    const user = await connectTo("local dev");
    editor("select 1; select 2");
    await user.keyboard("{Meta>}k{/Meta}");
    await user.type(await screen.findByPlaceholderText(/type a command/i), "Run script");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(ran()).toEqual(["select 1", "select 2"]));
  });

  it("runs only the selected statements when there is a selection", async () => {
    const user = await connectTo("local dev");
    const sql = "select 1; select 2; select 3";
    editor(sql, 10, sql.length);
    await scriptKey(user);
    await waitFor(() => expect(ran()).toEqual(["select 2", "select 3"]));
  });

  it("stops at the first error and lists every statement's outcome", async () => {
    be.on("pg_query", (a) => {
      if (String(a.sql).startsWith("select 2")) throw new Error("relation \"nope\" does not exist [SQLSTATE 42P01]");
      return String(a.sql).startsWith("insert") ? NO_ROWS : RESULT;
    });
    const user = await connectTo("local dev");
    editor("insert into a values (1); select 2 from nope; select 3");
    await scriptKey(user);
    expect(await screen.findByText(/Script stopped at statement 2 of 3: relation "nope"/)).toBeInTheDocument();
    expect(ran()).toEqual(["insert into a values (1)", "select 2 from nope"]);

    await user.click(screen.getByRole("tab", { name: "Messages" }));
    const list = screen.getByRole("list", { name: "Script statements" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(3);
    expect(items[0]).toHaveTextContent("1 row affected · 2 ms");
    expect(items[1]).toHaveTextContent(/relation "nope" does not exist/);
    expect(items[2]).toHaveTextContent(/not run: the script stopped before it/);
  });

  it("keeps the last result with rows in the grid when a later statement has none", async () => {
    be.on("pg_query", (a) => (String(a.sql).startsWith("select") ? RESULT : NO_ROWS));
    const user = await connectTo("local dev");
    editor("select kind, n from t; insert into log values (1)");
    await scriptKey(user);
    await screen.findByText(/Script: 2 of 2/);
    expect(await screen.findByRole("grid")).toBeInTheDocument();
  });

  it("asks the guard for a guarded statement, and Don't run it stops the script", async () => {
    const user = await connectTo("prod db");
    editor("select 1; delete from users; select 3");
    await scriptKey(user);
    expect(await screen.findByText(/no where clause/i)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Don.t run it/ }));
    expect(await screen.findByText(/stopped before statement 2 of 3/)).toBeInTheDocument();
    expect(ran()).toEqual(["select 1"]);
  });

  it("carries on past the guard when the user says Run anyway", async () => {
    const user = await connectTo("prod db");
    editor("delete from users; select 2");
    await scriptKey(user);
    await user.type(await screen.findByRole("textbox", { name: "Type users to confirm" }), "users");
    await user.click(screen.getByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(ran()).toEqual(["delete from users", "select 2"]));
  });

  it("asks for a statement's parameters, as Run does", async () => {
    const user = await connectTo("local dev");
    editor("select 1; select $1::int");
    await scriptKey(user);
    await user.type(await screen.findByRole("textbox", { name: /\$1/ }), "7");
    await user.click(screen.getByRole("button", { name: /Run with values/ }));
    await waitFor(() => expect(ran()).toEqual(["select 1", "select $1::int"]));
    expect(be.sent("pg_query").slice(-1)[0]?.params).toEqual(["7"]);
  });

  it("holds a COMMIT in a script to the transaction's owner (TN-035)", async () => {
    const user = await connectTo("local dev");
    await user.click(await screen.findByRole("button", { name: /Begin transaction/ }));
    await waitFor(() => expect(be.sent("pg_begin")).toHaveLength(1));
    await user.keyboard("{Meta>}t{/Meta}");
    editor("select 1; commit; select 3");
    await scriptKey(user);
    expect(await screen.findByText(/Script stopped at statement 2 of 3: The open transaction belongs to untitled-1\.sql/)).toBeInTheDocument();
    expect(ran()).toEqual(["select 1"]);
  });

  it("ends the transaction in the UI when the owning tab's script commits it", async () => {
    const user = await connectTo("local dev");
    await user.click(await screen.findByRole("button", { name: /Begin transaction/ }));
    await waitFor(() => expect(be.sent("pg_begin")).toHaveLength(1));
    be.on("pg_in_transaction", () => false);
    editor("insert into a values (1); commit");
    await scriptKey(user);
    await waitFor(() => expect(ran()).toEqual(["insert into a values (1)", "commit"]));
    expect(await screen.findByRole("button", { name: /Begin transaction/ })).toBeInTheDocument();
  });

  it("Cancel stops the running statement and the rest", async () => {
    let finish: (v: unknown) => void = () => {};
    be.on("pg_query", (a) =>
      String(a.sql) === "select pg_sleep(10)" ? new Promise((r) => (finish = r)) : RESULT,
    );
    const user = await connectTo("local dev");
    editor("select pg_sleep(10); select 2; select 3");
    await scriptKey(user);
    await waitFor(() => expect(ran()).toEqual(["select pg_sleep(10)"]));
    await user.click(screen.getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(be.sent("pg_cancel")).toHaveLength(1));
    // The server may still finish it; nothing after it starts either way.
    finish(RESULT);
    expect(await screen.findByText(/Script cancelled at statement 2 of 3/)).toBeInTheDocument();
    expect(ran()).toEqual(["select pg_sleep(10)"]);
  });

  it("refuses a Run while a script is waiting on a question", async () => {
    const user = await connectTo("prod db");
    editor("delete from users; select 2");
    await scriptKey(user);
    await screen.findByText(/no where clause/i);
    await runKey(user);
    expect(await screen.findByText(/A script is running/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Don.t run it/ }));
    await screen.findByText(/stopped before statement 1 of 2/);
    expect(ran()).toEqual([]);
  });
});

describe("Run script and the long-run notification", () => {
  it("notifies once, for the whole script, not per statement", async () => {
    const send = vi.mocked(sendNotification);
    send.mockReset();
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    // One second is the shortest threshold; each statement takes longer.
    be.on("settings_get", (a) =>
      a.key === "notify.longRun" ? { enabled: true, thresholdS: 1 } : a.key === "tour_done" ? true : null,
    );
    be.on("pg_query", () => new Promise((r) => setTimeout(() => r(RESULT), 1_100)));
    const user = await connectTo("local dev");
    editor("select 1; select 2");
    await scriptKey(user);
    await screen.findByText(/Script: 2 of 2/, {}, { timeout: 10_000 });
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(send.mock.calls[0][0]).toMatchObject({ body: expect.stringMatching(/^Script finished in \d+ s: 2 rows$/) });
    await new Promise((r) => setTimeout(r, 100));
    expect(send).toHaveBeenCalledTimes(1);
    focus.mockRestore();
  }, 20_000);
});

describe("the status line for a statement without rows", () => {
  it("names what DDL did, in the status line, the panel and the script's Messages", async () => {
    be.on("pg_query", () => ({ ...NO_ROWS, rowsAffected: 0, elapsedMs: 168 }));
    const user = await connectTo("local dev");
    editor("create index on t (a)");
    await runKey(user);
    await waitFor(() => expect(document.querySelector(".run-status")).toHaveTextContent("✓CREATE INDEX completed in 168 ms"));
    expect(document.querySelector(".center-note .big")).toHaveTextContent("✓ CREATE INDEX completed in 168 ms");
    expect(screen.queryByText(/row\(s\) affected/)).not.toBeInTheDocument();

    editor("vacuum t; analyze t");
    await scriptKey(user);
    await screen.findByText(/Script: 2 of 2/);
    await user.click(screen.getByRole("tab", { name: "Messages" }));
    const items = within(screen.getByRole("list", { name: "Script statements" })).getAllByRole("listitem");
    expect(items[0]).toHaveTextContent("VACUUM completed · 168 ms");
    expect(items[1]).toHaveTextContent("ANALYZE completed · 168 ms");
  });

  it("keeps rows affected for a write", async () => {
    be.on("pg_query", () => ({ ...NO_ROWS, rowsAffected: 4 }));
    const user = await connectTo("local dev");
    editor("update t set a = 1 where id < 5");
    await runKey(user);
    expect(await screen.findByText("4 row(s) affected in 2ms")).toBeInTheDocument();
  });
});
