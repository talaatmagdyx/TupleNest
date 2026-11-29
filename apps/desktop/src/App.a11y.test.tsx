import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import App from "./App";
import { CONNECTION, PLAN_RESULT, backend, type Backend } from "./test/backend";
import { clearPlanHistory } from "./lib/plan-history";

/** What a screen reader hears from the main window: the query outcome region,
 *  and the editor tabs that own the query panel. */

let be: Backend;
beforeEach(() => {
  be = backend();
});

const connected = async () => {
  const user = userEvent.setup();
  render(<App />);
  await screen.findAllByText(CONNECTION.name);
  await user.keyboard("{Meta>}k{/Meta}");
  await user.type(await screen.findByPlaceholderText(/type a command/i), "Connect to local dev");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(be.sent("pg_connect")).toHaveLength(1));
  return user;
};

const run = async (user: ReturnType<typeof userEvent.setup>, sql: string) => {
  const ta = screen.getByRole("textbox", { name: /sql editor/i });
  await user.click(ta);
  await user.clear(ta);
  await user.type(ta, sql);
  await user.click(screen.getByRole("button", { name: /^Run(?! script)/ }));
};

const region = () => screen.getByRole("status", { name: "Query result" });

describe("App — query outcome live region", () => {
  it("is polite, atomic and empty before anything has run", async () => {
    await connected();
    expect(region()).toHaveAttribute("aria-live", "polite");
    expect(region()).toHaveAttribute("aria-atomic", "true");
    expect(region()).toBeEmptyDOMElement();
  });

  it("announces the row count once the run settles", async () => {
    const user = await connected();
    await run(user, "select 1");
    await waitFor(() => expect(region()).toHaveTextContent("2 rows"));
  });

  it("replaces the node on a repeat run, so the same words are read again", async () => {
    const user = await connected();
    await run(user, "select 1");
    await waitFor(() => expect(region()).toHaveTextContent("2 rows"));
    const before = region().firstElementChild;
    await run(user, "select 1");
    await waitFor(() => expect(be.sent("pg_query")).toHaveLength(2));
    await waitFor(() => expect(region().firstElementChild).not.toBe(before));
    expect(region()).toHaveTextContent(/^2 rows$/);
  });

  it("announces an error by its title", async () => {
    be.on("pg_query", () => {
      throw new Error('relation "nope" does not exist [SQLSTATE 42P01]\nThe table is not there.');
    });
    const user = await connected();
    await run(user, "select * from nope");
    await waitFor(() => expect(region()).toHaveTextContent('Error: relation "nope" does not exist [SQLSTATE 42P01]'));
  });

  it("announces a cancelled run as cancelled", async () => {
    be.on("pg_query", () => {
      throw new Error("Query cancelled [SQLSTATE 57014]\nThe operation was cancelled before it completed.");
    });
    const user = await connected();
    await run(user, "select pg_sleep(60)");
    await waitFor(() => expect(region()).toHaveTextContent(/^Cancelled$/));
  });
});

describe("App — editor tabs own the query panel", () => {
  it("labels the query panel by the selected tab", async () => {
    await connected();
    const editorTabs = screen.getByRole("tablist", { name: "Query tabs" });
    const tab = editorTabs.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]')!;
    const panel = document.getElementById(tab.getAttribute("aria-controls")!)!;
    expect(panel).toHaveAttribute("role", "tabpanel");
    expect(panel).toHaveAttribute("aria-labelledby", tab.id);
  });
});

describe("App — Compare with… from the keyboard", () => {
  beforeEach(() => clearPlanHistory());

  /** The same query after an index: the Seq Scan on pg_class is now an Index Scan. */
  const indexed = [
    {
      Plan: {
        "Node Type": "Index Scan",
        "Relation Name": "pg_class",
        "Index Name": "pg_class_oid_index",
        "Actual Total Time": 2.0,
        "Actual Rows": 21662,
        Plans: [{ "Node Type": "Result", "Actual Total Time": 1.0 }],
      },
      "Planning Time": 0.07,
      "Execution Time": 3.9,
    },
  ];

  it("picks the earlier plan and reads out the change, with nothing new sent", async () => {
    const user = await connected();
    const ta = screen.getByRole("textbox", { name: /sql editor/i });
    await user.click(ta);
    await user.clear(ta);
    await user.type(ta, "select * from pg_class");
    await user.click(screen.getByRole("button", { name: "Plan" }));
    await screen.findAllByText(/Seq Scan on pg_class/);

    be.on("pg_query", () => ({ ...PLAN_RESULT, rows: [[JSON.stringify(indexed)]] }));
    await user.click(screen.getByRole("button", { name: "Re-run" }));
    await screen.findAllByText(/Index Scan on pg_class/);
    // Count only what would mean work was done: a query (Explain runs through
    // pg_query too), a dry run, an export or an assistant request. Background
    // reads the app makes on its own (settings, the model list, the explorer's
    // pg_metadata) can land in this window, and a plain count of every call
    // made this test flaky in CI.
    const work = () => be.calls().filter((c) => /^(pg_query|pg_dry_run|export_|assistant_ask)$|^export_/.test(c));
    const sent = work().length;

    const compare = screen.getByRole("button", { name: /compare with/i });
    compare.focus();
    await user.keyboard("{Enter}");
    // The menu takes focus on its first item: the earlier plan.
    const menu = await screen.findByRole("menu", { name: "Compare with" });
    const first = within(menu).getAllByRole("menuitem")[0];
    await waitFor(() => expect(first).toHaveFocus());
    await user.keyboard("{Enter}");

    const head = await screen.findByRole("list", { name: "Headline numbers" });
    expect(within(head).getByText("Execution time").closest(".cmp-cell")).toHaveTextContent("3.4× faster");
    const table = screen.getByRole("table", { name: "Plans side by side" });
    expect(within(table).getAllByText("replaced").length).toBeGreaterThan(0);
    // Comparing is arithmetic on plans already in memory: no command sent.
    expect(work().slice(sent)).toEqual([]);
  });
});
