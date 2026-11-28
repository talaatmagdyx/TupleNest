import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import ExplainModal from "./ExplainModal";
import { DEFAULT_EXPLAIN } from "../lib/explain";
import { clearPlanHistory, planHistory, recordPlan } from "../lib/plan-history";

/** Before: a Seq Scan under a Sort. After: the same query with an index. */
const BEFORE = JSON.stringify([
  {
    Plan: {
      "Node Type": "Sort",
      "Total Cost": 900,
      "Plan Rows": 50,
      "Actual Total Time": 30,
      "Actual Rows": 50,
      "Actual Loops": 1,
      "Shared Hit Blocks": 100,
      "Shared Read Blocks": 800,
      Plans: [
        {
          "Node Type": "Seq Scan",
          "Relation Name": "orders",
          Filter: "(customer_id = 7)",
          "Total Cost": 850,
          "Plan Rows": 50,
          "Actual Total Time": 28,
          "Actual Rows": 50,
          "Actual Loops": 1,
          "Shared Hit Blocks": 100,
          "Shared Read Blocks": 800,
        },
      ],
    },
    "Planning Time": 0.5,
    "Execution Time": 34,
  },
]);
const AFTER = JSON.stringify([
  {
    Plan: {
      "Node Type": "Sort",
      "Total Cost": 40,
      "Plan Rows": 50,
      "Actual Total Time": 9,
      "Actual Rows": 50,
      "Actual Loops": 1,
      "Shared Hit Blocks": 60,
      "Shared Read Blocks": 0,
      Plans: [
        {
          "Node Type": "Index Scan",
          "Relation Name": "orders",
          "Index Name": "orders_customer_idx",
          "Index Cond": "(customer_id = 7)",
          "Total Cost": 30,
          "Plan Rows": 50,
          "Actual Total Time": 1,
          "Actual Rows": 50,
          "Actual Loops": 1,
          "Shared Hit Blocks": 60,
          "Shared Read Blocks": 0,
        },
      ],
    },
    "Planning Time": 0.5,
    "Execution Time": 10,
  },
]);

const SQL = "select * from orders where customer_id = 7 order by created_at";

const props = (planId: number | null) => ({
  title: "orders.sql",
  sql: SQL,
  options: { ...DEFAULT_EXPLAIN, analyze: true },
  serverMajor: 18,
  statement: `EXPLAIN (ANALYZE, FORMAT JSON) ${SQL}`,
  raw: AFTER,
  stale: false,
  nodes: [],
  stats: [],
  suggestion: null,
  error: null,
  busy: false,
  onOptions: vi.fn(),
  onRerun: vi.fn(),
  onExport: vi.fn(),
  onCopy: vi.fn(),
  onClose: vi.fn(),
  planId,
});

const fetchSpy = vi.fn();
beforeEach(() => {
  clearPlanHistory();
  vi.stubGlobal("fetch", fetchSpy);
});
afterEach(() => vi.unstubAllGlobals());

const seed = (beforeSql = SQL) => {
  recordPlan({ sql: beforeSql, title: "orders.sql", source: "run", format: "json", raw: BEFORE, at: 1000 });
  return recordPlan({ sql: SQL, title: "orders.sql", source: "run", format: "json", raw: AFTER, at: 2000 }).id;
};

const openCompare = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.click(screen.getByRole("button", { name: /compare with/i }));
  const menu = screen.getByRole("menu", { name: "Compare with" });
  return menu;
};

describe("Compare with…", () => {
  it("is unavailable until the plan on screen has been kept", () => {
    render(<ExplainModal {...props(null)} />);
    expect(screen.getByRole("button", { name: /compare with/i })).toBeDisabled();
  });

  it("lists the earlier plans, not the one on screen", async () => {
    const user = userEvent.setup();
    const id = seed();
    render(<ExplainModal {...props(id)} />);
    const menu = await openCompare(user);
    const group = within(menu).getByRole("group", { name: "Earlier plans this session" });
    expect(within(group).getAllByRole("menuitem")).toHaveLength(1);
    expect(within(menu).getByRole("menuitem", { name: /paste a plan/i })).toBeInTheDocument();
  });

  it("picks an earlier plan and shows the headline numbers", async () => {
    const user = userEvent.setup();
    const id = seed();
    render(<ExplainModal {...props(id)} />);
    const menu = await openCompare(user);
    await user.click(within(menu).getAllByRole("menuitem")[0]);

    const head = screen.getByRole("list", { name: "Headline numbers" });
    const exec = within(head).getByText("Execution time").closest(".cmp-cell") as HTMLElement;
    expect(exec).toHaveTextContent("34.0 ms → 10.0 ms");
    expect(exec).toHaveTextContent("−24.0 ms");
    expect(exec).toHaveTextContent("3.4× faster");
    expect(exec).toHaveClass("good");
    expect(within(head).getByText("Shared buffers read").closest(".cmp-cell")).toHaveTextContent("down to 0");
    // Same SQL on both sides: no mismatch notice.
    expect(screen.queryByText(/different sql/i)).not.toBeInTheDocument();
  });

  it("marks the Seq Scan that became an Index Scan as replaced, on one row", async () => {
    const user = userEvent.setup();
    const id = seed();
    render(<ExplainModal {...props(id)} />);
    await user.click(within(await openCompare(user)).getAllByRole("menuitem")[0]);

    const table = screen.getByRole("table", { name: "Plans side by side" });
    const rows = within(table).getAllByRole("row").slice(1);
    expect(rows).toHaveLength(2);
    expect(rows[1]).toHaveTextContent("replaced");
    expect(rows[1]).toHaveTextContent("Seq Scan on orders");
    expect(rows[1]).toHaveTextContent("Index Scan on orders");
    expect(rows[1].querySelectorAll(".plan-node.cmp-mark-replaced")).toHaveLength(2);
    // And it is the biggest improvement.
    expect(screen.getByText("Biggest improvement").closest(".cmp-hl")).toHaveTextContent("Seq Scan on orders → Index Scan on orders");
  });

  it("opens a node's full deltas from the keyboard", async () => {
    const user = userEvent.setup();
    const id = seed();
    render(<ExplainModal {...props(id)} />);
    await user.click(within(await openCompare(user)).getAllByRole("menuitem")[0]);

    const details = screen.getByRole("button", { name: "Details for Seq Scan on orders" });
    details.focus();
    await user.keyboard("{Enter}");
    expect(details).toHaveAttribute("aria-expanded", "true");
    const dt = screen.getByRole("table", { name: /Seq Scan on orders → Index Scan on orders/ });
    expect(within(dt).getByRole("rowheader", { name: "Actual time (inclusive, per loop)" })).toBeInTheDocument();
    expect(within(dt).getByRole("rowheader", { name: "Self time (exclusive)" })).toBeInTheDocument();
    expect(within(dt).getByRole("rowheader", { name: "Loops" })).toBeInTheDocument();
    expect(within(dt).getByRole("rowheader", { name: "Shared buffers hit" })).toBeInTheDocument();
  });

  it("says when the two plans are for different SQL, and compares them anyway", async () => {
    const user = userEvent.setup();
    const id = seed("select * from orders o where o.customer_id = 7 order by 1");
    render(<ExplainModal {...props(id)} />);
    await user.click(within(await openCompare(user)).getAllByRole("menuitem")[0]);
    expect(screen.getByText(/different sql/i)).toBeInTheDocument();
    expect(screen.getByRole("list", { name: "Headline numbers" })).toBeInTheDocument();
  });

  it("compares with a pasted plan, kept as the before side", async () => {
    const user = userEvent.setup();
    const id = recordPlan({ sql: SQL, title: "orders.sql", source: "run", format: "json", raw: AFTER }).id;
    render(<ExplainModal {...props(id)} />);
    await user.click(within(await openCompare(user)).getByRole("menuitem", { name: /paste a plan/i }));

    const box = screen.getByRole("textbox", { name: "Paste the plan to compare with" });
    await user.click(box);
    await user.paste("not a plan");
    await user.click(screen.getByRole("button", { name: "Compare" }));
    expect(screen.getByRole("alert")).toHaveTextContent(/doesn.t look like a PostgreSQL plan/);

    await user.clear(box);
    await user.paste(BEFORE);
    await user.click(screen.getByRole("button", { name: "Compare" }));
    expect(planHistory().map((e) => e.source)).toEqual(["run", "pasted"]);
    expect(screen.getByText(/carries no SQL/)).toBeInTheDocument();
    const exec = screen.getByText("Execution time").closest(".cmp-cell") as HTMLElement;
    expect(exec).toHaveTextContent("3.4× faster");

    // Swapping turns the improvement into a regression.
    await user.click(screen.getByRole("button", { name: "Swap before and after" }));
    expect(screen.getByText("Execution time").closest(".cmp-cell")).toHaveTextContent("3.4× slower");
  });

  it("goes back to the plan", async () => {
    const user = userEvent.setup();
    const id = seed();
    render(<ExplainModal {...props(id)} />);
    await user.click(within(await openCompare(user)).getAllByRole("menuitem")[0]);
    await user.click(screen.getByRole("button", { name: "Back to plan" }));
    expect(screen.getByRole("button", { name: /compare with/i })).toBeInTheDocument();
    expect(screen.queryByRole("table", { name: "Plans side by side" })).not.toBeInTheDocument();
  });

  it("runs nothing and sends nothing: no invoke, no fetch", async () => {
    const user = userEvent.setup();
    const id = seed();
    render(<ExplainModal {...props(id)} />);
    await user.click(within(await openCompare(user)).getAllByRole("menuitem")[0]);
    await user.click(screen.getByRole("button", { name: "Details for Seq Scan on orders" }));
    await user.click(screen.getByRole("button", { name: "Swap before and after" }));
    expect(vi.mocked(invoke)).not.toHaveBeenCalled();
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});
