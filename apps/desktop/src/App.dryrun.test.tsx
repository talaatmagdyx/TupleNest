import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, PROD, backend, type Backend } from "./test/backend";
import type { ConnectionRecord, QueryResult } from "./ipc/types";

/*
 * Dry run: a write run and rolled back in one backend call (`pg_dry_run`).
 * It really executes, so it meets the guard as Run does, and Run for real is
 * Run, guard and all.
 */

let be: Backend;

/** The window's own runs. On prod the heavy-query check sends a detached
 *  EXPLAIN first; it is not one of them. */
const ranQ = () => be.sent("pg_query").filter((q) => !q.detached);

/** What `pg_dry_run` answers for a DELETE that would remove three rows. */
const DRY: QueryResult = {
  columns: [{ name: "id", dbType: "int4" }],
  totalRows: 3,
  storedRows: 3,
  truncated: false,
  rowsAffected: 3,
  elapsedMs: 2,
  dryRun: { verb: "delete", scope: "transaction", rows: "added" },
};

const READ_ONLY: ConnectionRecord = {
  ...CONNECTION,
  id: "c3",
  name: "replica",
  readOnly: true,
} as unknown as ConnectionRecord;

beforeEach(() => {
  be = backend();
  be.on("connection_list", () => [CONNECTION, PROD, READ_ONLY]);
  be.on("pg_dry_run", () => DRY);
});

type User = ReturnType<typeof userEvent.setup>;

const mount = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  return user;
};

const connectTo = async (name: string) => {
  const user = await mount();
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), `Connect to ${name}`);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

const type = async (user: User, sql: string) => {
  const editor = screen.getByRole("textbox", { name: /sql editor/i });
  await user.click(editor);
  await user.clear(editor);
  // Pasted, not typed key by key: these tests are about the statement, not
  // the editor, and there are many of them.
  await user.paste(sql);
};

const dryRunButton = () => screen.queryByRole("button", { name: /^Dry run$/ });

describe("App — dry run: when it is offered", () => {
  it("offers Dry run for INSERT, UPDATE, DELETE and MERGE, and not for a query or DDL", async () => {
    const user = await connectTo("local dev");
    for (const sql of [
      "update users set a = 1 where id = 1",
      "delete from users where id = 1",
      "insert into users values (1)",
      "merge into users u using s on u.id = s.id when matched then delete",
      "with x as (select 1) delete from users where id = 1",
    ]) {
      await type(user, sql);
      expect(dryRunButton(), sql).toBeInTheDocument();
    }
    for (const sql of [
      "select * from users",
      "drop table users",
      "alter table users add c int",
      "truncate users",
      "with d as (delete from users returning *) select * from d",
    ]) {
      await type(user, sql);
      expect(dryRunButton(), sql).not.toBeInTheDocument();
    }
  }, 30_000);

  it("is not offered on a read-only profile", async () => {
    const user = await connectTo("replica");
    await type(user, "delete from users where id = 1");
    expect(dryRunButton()).not.toBeInTheDocument();
  });
});

describe("App — dry run: the result", () => {
  it("runs through pg_dry_run, not pg_query, and labels the result as rolled back", async () => {
    const user = await connectTo("local dev");
    await type(user, "delete from users where id < 4");
    await user.click(dryRunButton()!);
    await waitFor(() => expect(be.sent("pg_dry_run")).toHaveLength(1));
    expect(be.sent("pg_dry_run")[0]).toMatchObject({ sql: "delete from users where id < 4" });
    expect(ranQ()).toHaveLength(0);
    const bar = await waitFor(() => {
      const b = document.querySelector(".dry-run-bar");
      expect(b).not.toBeNull();
      return b as HTMLElement;
    });
    expect(within(bar).getByText("Dry run, rolled back: 3 rows would change")).toBeInTheDocument();
    expect(within(bar).getByText(/rows that would be removed/)).toBeInTheDocument();
    // What a rollback does not undo is said where the result is.
    expect(within(bar).getByText(/dblink, external calls/)).toBeInTheDocument();
  });

  it("Run for real runs the same statement through the normal Run path", async () => {
    const user = await connectTo("local dev");
    await type(user, "delete from users where id < 4");
    await user.click(dryRunButton()!);
    await user.click(await screen.findByRole("button", { name: "Run for real" }));
    await waitFor(() => expect(ranQ()).toHaveLength(1));
    expect(ranQ()[0]).toMatchObject({ sql: "delete from users where id < 4" });
  });

  it("Run for real goes through the guard", async () => {
    // Off prod the worst case still asks (TN-034): for the dry run, and again
    // for the real thing.
    const user = await connectTo("local dev");
    await type(user, "delete from users");
    await user.click(dryRunButton()!);
    await user.click(await screen.findByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(be.sent("pg_dry_run")).toHaveLength(1));

    await user.click(await screen.findByRole("button", { name: "Run for real" }));
    expect(await screen.findByText(/Confirm this DELETE on dev/)).toBeInTheDocument();
    expect(ranQ()).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(ranQ()).toHaveLength(1));
    expect(be.sent("pg_dry_run")).toHaveLength(1);
  });

  it("on prod asks the guard first, and runs the dry run once it is answered", async () => {
    const user = await connectTo("prod db");
    await type(user, "delete from users");
    await user.click(dryRunButton()!);
    expect(await screen.findByText(/no where clause/i)).toBeInTheDocument();
    expect(be.sent("pg_dry_run")).toHaveLength(0);
    await user.type(screen.getByRole("textbox", { name: "Type users to confirm" }), "users");
    await user.click(screen.getByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(be.sent("pg_dry_run")).toHaveLength(1));
    // Answered for the dry run, not for Run: nothing ran for real.
    expect(ranQ()).toHaveLength(0);
  });

  it("on prod a dry run asks first, saying it really executes, and Run for real asks again", async () => {
    const user = await connectTo("prod db");
    await type(user, "delete from users where id < 4");
    await user.click(dryRunButton()!);
    expect(await screen.findByText(/Confirm this dry run of this DELETE on production/)).toBeInTheDocument();
    expect(screen.getByText(/really executes before it is rolled back/)).toBeInTheDocument();
    expect(be.sent("pg_dry_run")).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(be.sent("pg_dry_run")).toHaveLength(1));

    await user.click(await screen.findByRole("button", { name: "Run for real" }));
    expect(await screen.findByText(/On production every write asks first/)).toBeInTheDocument();
    expect(ranQ()).toHaveLength(0);
    await user.click(screen.getByRole("button", { name: /^Run anyway$/ }));
    await waitFor(() => expect(ranQ()).toHaveLength(1));
  });

  it("is refused from a tab that does not own the open transaction", async () => {
    const user = await connectTo("local dev");
    await user.click(await screen.findByRole("button", { name: /Begin transaction/ }));
    await waitFor(() => expect(be.sent("pg_begin")).toHaveLength(1));
    await user.keyboard("{Meta>}t{/Meta}");
    await type(user, "delete from users where id = 1");
    await user.click(dryRunButton()!);
    expect(await screen.findByText(/belongs to untitled-1\.sql/)).toBeInTheDocument();
    expect(be.sent("pg_dry_run")).toHaveLength(0);
  });

  it("says so loudly when the rollback failed, and shows the transaction still open", async () => {
    be.on("pg_dry_run", () => {
      // The fake backend rejects with the message alone, as Tauri does.
      throw new Error("Dry run NOT rolled back\nThe dry run's changes are in a transaction TupleNest opened for it.");
    });
    be.on("pg_in_transaction", () => true);
    const user = await connectTo("local dev");
    await type(user, "delete from users where id = 1");
    await user.click(dryRunButton()!);
    expect(await screen.findByText(/a transaction is still open/)).toBeInTheDocument();
    expect(screen.getByText(/IN TRANSACTION/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Rollback" })).toBeInTheDocument();
  });
});
