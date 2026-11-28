import { describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import PastePlanModal, { analyzePasted } from "./PastePlanModal";

/* Plans here are written by hand, not lifted from a real database — a plan
   carries table and index names, and those are not ours to commit. */

const TEXT_PLAN = [
  "Sort  (cost=92391.90..93141.90 rows=300000 width=85) (actual time=143.935..157.570 rows=300000.00 loops=1)",
  "  Sort Method: external merge  Disk: 27944kB",
  "  Buffers: shared hit=383 read=4295, temp read=13953 written=14714",
  "  ->  Seq Scan on t  (cost=0.00..7672.00 rows=300000 width=85) (actual time=0.055..24.336 rows=300000.00 loops=1)",
  "        Buffers: shared hit=377 read=4295",
  "Execution Time: 168.000 ms",
].join("\n");

const JSON_PLAN = JSON.stringify([
  {
    Plan: {
      "Node Type": "Sort",
      "Actual Total Time": 157.57,
      "Actual Loops": 1,
      "Sort Method": "external merge",
      Plans: [{ "Node Type": "Seq Scan", "Relation Name": "t", "Actual Total Time": 24.3, "Actual Loops": 1 }],
    },
    "Execution Time": 168,
  },
]);

/** A join, so that cutting the first line leaves two orphaned siblings — which
 *  is what a paste taken from the middle of a plan actually looks like. */
const JOIN_PLAN = [
  "Nested Loop  (cost=0.42..100.00 rows=10 width=8) (actual time=0.100..90.000 rows=10.00 loops=1)",
  "  ->  Seq Scan on a  (cost=0.00..10.00 rows=10 width=4) (actual time=0.010..1.000 rows=10.00 loops=1)",
  "  ->  Index Scan using ix on b  (cost=0.42..9.00 rows=1 width=4) (actual time=8.000..8.500 rows=1.00 loops=10)",
  "Execution Time: 90.500 ms",
].join("\n");
const HEADLESS = JOIN_PLAN.split("\n").slice(1).join("\n");

describe("analyzePasted", () => {
  it("reads a text plan", () => {
    const r = analyzePasted(TEXT_PLAN);
    expect(r.kind).toBe("ok");
    if (r.kind !== "ok") return;
    expect(r.format).toBe("text");
    expect(r.plan.nodes).toHaveLength(2);
    expect(r.plan.nodes[0].flags).toContain("disk-sort");
  });

  it("reads a JSON plan", () => {
    const r = analyzePasted(JSON_PLAN);
    expect(r.kind).toBe("ok");
    if (r.kind !== "ok") return;
    expect(r.format).toBe("json");
    expect(r.plan.nodes).toHaveLength(2);
  });

  it("reports nothing pasted separately from nonsense", () => {
    expect(analyzePasted("   ").kind).toBe("empty");
    expect(analyzePasted("select * from t").kind).toBe("unreadable");
  });

  it("refuses a document it can read but that holds no plan", () => {
    // Valid JSON, no nodes: drawing an empty tree would imply we understood it.
    expect(analyzePasted('{"hello":"world"}').kind).toBe("unreadable");
  });

  it("does not throw on truncated JSON", () => {
    expect(analyzePasted('[{"Plan": {').kind).toBe("unreadable");
  });

  it("reports a fragment as a fragment", () => {
    // Truncated JSON simply fails to parse. A truncated *text* plan is the
    // dangerous one: it parses cleanly and the analysis looks just as
    // confident, while being measured against the wrong whole.
    const r = analyzePasted(HEADLESS);
    expect(r.kind).toBe("ok");
    if (r.kind !== "ok") return;
    expect(r.caveats).toContain("missing-root");

    // Negative control: a whole plan carries no caveat.
    const whole = analyzePasted(TEXT_PLAN);
    expect(whole.kind === "ok" && whole.caveats).toEqual([]);
  });
});

describe("PastePlanModal", () => {
  const type = async (value: string) => {
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} />);
    const box = screen.getByLabelText(/paste a query plan/i);
    // `paste` rather than `type`: a 6-line plan typed key-by-key is slow, and
    // pasting is what actually happens.
    await user.click(box);
    await user.paste(value);
    await user.click(screen.getByRole("button", { name: "Analyze" }));
    return user;
  };

  it("says nothing has been analysed until asked", () => {
    render(<PastePlanModal onClose={vi.fn()} />);
    expect(screen.queryByText(/BOTTLENECK/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Analyze" })).toBeDisabled();
  });

  it("draws a pasted text plan and names the format it read", async () => {
    await type(TEXT_PLAN);
    expect(screen.getByText(/read as TEXT/)).toBeInTheDocument();
    expect(screen.getByText("DISK SORT")).toBeInTheDocument();
    expect(screen.getByText(/spilled to disk/)).toBeInTheDocument();
  });

  it("draws a pasted JSON plan too", async () => {
    await type(JSON_PLAN);
    expect(screen.getByText(/read as JSON/)).toBeInTheDocument();
  });

  it("explains itself rather than drawing an empty tree", async () => {
    await type("select 1");
    expect(screen.getByText(/doesn't look like a PostgreSQL plan/i)).toBeInTheDocument();
  });

  it("says on screen when it was only given part of a plan", async () => {
    // The fragment still gets analysed — a partial answer is useful — but the
    // reader is told the percentages are shares of the fragment.
    await type(HEADLESS);
    expect(screen.getByText(/looks like part of a plan/i)).toBeInTheDocument();
    expect(screen.getByText(/not of the whole query/i)).toBeInTheDocument();
  });

  it("stays quiet about a plan that is whole", async () => {
    await type(TEXT_PLAN);
    expect(screen.queryByText(/looks like part of a plan/i)).not.toBeInTheDocument();
  });

  it("promises the paste stays on the machine, because that is the point", () => {
    render(<PastePlanModal onClose={vi.fn()} />);
    expect(screen.getByText(/Nothing is sent anywhere/i)).toBeInTheDocument();
  });

  it("closes", async () => {
    const onClose = vi.fn();
    render(<PastePlanModal onClose={onClose} />);
    await userEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalled();
  });

  it("says what it found as you type, before anything is pressed", async () => {
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} />);
    await user.click(screen.getByLabelText(/paste a query plan/i));
    await user.paste(TEXT_PLAN);
    expect(screen.getByText("TEXT PLAN")).toBeInTheDocument();
  });

  it("warns as you type when the text is not a plan", async () => {
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} />);
    await user.click(screen.getByLabelText(/paste a query plan/i));
    await user.paste("select 1");
    expect(screen.getByText("NOT RECOGNISED")).toBeInTheDocument();
  });

  it("offers an example so the feature can be seen working", async () => {
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} />);
    await user.click(screen.getByRole("button", { name: /Try an example/ }));
    await user.click(screen.getByRole("button", { name: "Analyze" }));
    expect(screen.getByText("DISK SORT")).toBeInTheDocument();
  });

  it("analyzes on the keyboard shortcut", async () => {
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} />);
    const box = screen.getByLabelText(/paste a query plan/i);
    await user.click(box);
    await user.paste(TEXT_PLAN);
    await user.keyboard("{Meta>}{Enter}{/Meta}");
    expect(screen.getByText(/read as TEXT/)).toBeInTheDocument();
  });

  it("collapses the editor once a plan is drawn, and reopens on Edit", async () => {
    // The plan is the thing worth the space; the box that produced it is not.
    const user = await type(TEXT_PLAN);
    expect(screen.queryByLabelText(/paste a query plan/i)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /Edit plan/ }));
    expect(screen.getByLabelText(/paste a query plan/i)).toBeInTheDocument();
  });
});

describe("PastePlanModal — Ask the assistant about this plan", () => {
  const ask = /Ask the assistant about this plan/;

  it("is offered once a plan is analysed, and sends that plan when pressed", async () => {
    const onAsk = vi.fn();
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} onAskAssistant={onAsk} />);
    await user.click(screen.getByLabelText(/paste a query plan/i));
    await user.paste(TEXT_PLAN);
    // Pasted but not analysed: nothing offered, nothing sent.
    expect(screen.queryByRole("button", { name: ask })).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Analyze" }));
    expect(onAsk).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: ask }));
    expect(onAsk).toHaveBeenCalledWith(TEXT_PLAN);
  });

  it("is not offered for a paste it could not read", async () => {
    const user = userEvent.setup();
    render(<PastePlanModal onClose={vi.fn()} onAskAssistant={vi.fn()} />);
    await user.click(screen.getByLabelText(/paste a query plan/i));
    await user.paste("select 1");
    await user.click(screen.getByRole("button", { name: "Analyze" }));
    expect(screen.queryByRole("button", { name: ask })).not.toBeInTheDocument();
  });
});
