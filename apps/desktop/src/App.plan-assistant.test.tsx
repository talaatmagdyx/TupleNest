import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { listen } from "@tauri-apps/api/event";
import App from "./App";
import { CONNECTION, PLAN, PLAN_RESULT, backend, type Backend } from "./test/backend";
import { CHUNK_EVENT } from "./assistant/api";
import type { QueryResult } from "./ipc/types";

/** Ask the assistant about this plan: offered only where a plan is on screen,
 *  sends only the plan and the query, and only when pressed. */

type ChunkCb = (e: { payload: { id: string; text: string } }) => void;
let chunk: ChunkCb | null = null;
let be: Backend;

beforeEach(() => {
  be = backend();
  chunk = null;
  vi.mocked(listen).mockImplementation((async (ev: string, cb: ChunkCb) => {
    if (ev === CHUNK_EVENT) chunk = cb;
    return () => {};
  }) as never);
  be.on("assistant_models", () => ({
    options: [{ provider: "anthropic", model: "claude-sonnet-5-5", label: "Claude Sonnet 5.5 · your key" }],
    defaultProvider: "anthropic",
    defaultModel: "claude-sonnet-5-5",
    ollamaError: null,
  }));
  be.on("assistant_ask", async (a) => {
    chunk?.({ payload: { id: a.id as string, text: "The Seq Scan is the slowest node." } });
    return { cancelled: false };
  });
});

const BUTTON = "Ask the assistant about this plan";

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

const editor = () => screen.getByRole("textbox", { name: /sql editor/i }) as HTMLTextAreaElement;

const run = async (user: ReturnType<typeof userEvent.setup>, sql: string) => {
  await user.click(editor());
  await user.clear(editor());
  await user.type(editor(), sql);
  await user.keyboard("{Meta>}{Enter}{/Meta}");
};

/** What a typed EXPLAIN returns in text format: one row per line. */
const textPlan = (lines: string[]): QueryResult =>
  ({
    columns: [{ name: "QUERY PLAN", dbType: "text" }],
    totalRows: lines.length,
    storedRows: lines.length,
    truncated: false,
    rowsAffected: null,
    elapsedMs: 3,
  }) as unknown as QueryResult;

const pageOf = (lines: string[]) => (a: Record<string, unknown>) =>
  lines.slice(a.offset as number, (a.offset as number) + (a.limit as number)).map((l) => [l]);

const LINES = [
  "Seq Scan on orders  (cost=0.00..1834.00 rows=33333 width=48) (actual time=0.012..9.871 rows=31012 loops=1)",
  "  Filter: (total > '10'::numeric)",
  "  Rows Removed by Filter: 68988",
  "Planning Time: 0.080 ms",
  "Execution Time: 11.204 ms",
];

describe("App — Ask the assistant about this plan", () => {
  it("offers it for a typed EXPLAIN, sends nothing until pressed, then only the plan and the SQL", async () => {
    be.on("pg_query", (a) => (a.detached ? PLAN_RESULT : textPlan(LINES)));
    be.on("pg_rows", pageOf(LINES));
    const user = await connected();
    const sql = "-- why slow\nEXPLAIN ANALYZE select * from orders where total > 10";
    await run(user, sql);

    const button = await screen.findByRole("button", { name: BUTTON });
    expect(screen.getByText(/Sends the query plan: operations, costs, timings, row counts/)).toBeInTheDocument();
    expect(screen.getByText(/Never result rows\./)).toBeInTheDocument();
    // On screen is not sent.
    expect(be.sent("assistant_ask")).toHaveLength(0);

    await user.click(button);
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const input = be.sent("assistant_ask")[0].input as Record<string, unknown>;
    expect(input.action).toBe("explainPlan");
    expect(input.plan).toBe(LINES.join("\n"));
    expect(input.sql).toBe(sql);
    expect(input.error).toBeNull();
    expect(Object.keys(input).sort()).toEqual(["action", "error", "message", "plan", "sql", "turns"]);
    // The answer is in the panel, which opened for it.
    expect(await screen.findByRole("complementary", { name: "Assistant" })).toBeInTheDocument();
    expect(await screen.findByText(/slowest node/)).toBeInTheDocument();
  });

  it("reads every page of a plan longer than the grid has loaded", async () => {
    const long = Array.from({ length: 2_500 }, (_, i) => `  ->  Node ${i}`);
    be.on("pg_query", () => textPlan(long));
    be.on("pg_rows", pageOf(long));
    const user = await connected();
    await run(user, "explain select 1");
    await user.click(await screen.findByRole("button", { name: BUTTON }));
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const plan = (be.sent("assistant_ask")[0].input as { plan: string }).plan;
    expect(plan.split("\n")).toHaveLength(2_500);
    expect(plan.endsWith("Node 2499")).toBe(true);
    // In the server's order: never a sorted page.
    expect(be.sent("pg_rows").every((a) => a.sort === null)).toBe(true);
  });

  it("is not offered for an ordinary SELECT", async () => {
    const user = await connected();
    await run(user, "select kind, n from t");
    expect(await screen.findByText("13109")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: BUTTON })).not.toBeInTheDocument();
  });

  it.each(["QUERY PLAN", "query plan"])("is not offered for a SELECT whose column is named %s", async (name) => {
    be.on("pg_query", () => ({ ...textPlan(["secret row value"]), columns: [{ name, dbType: "text" }] }));
    be.on("pg_rows", pageOf(["secret row value"]));
    const user = await connected();
    await run(user, `select secret as "${name}" from vault`);
    expect(await screen.findByText("secret row value")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: BUTTON })).not.toBeInTheDocument();
    expect(be.sent("assistant_ask")).toHaveLength(0);
  });

  it("is offered in the Explain view and sends that plan", async () => {
    const user = await connected();
    await user.click(editor());
    await user.clear(editor());
    await user.type(editor(), "select * from pg_class");
    await user.click(screen.getByRole("button", { name: "Plan" }));
    await screen.findAllByText(/Seq Scan on pg_class/);
    const button = await screen.findByRole("button", { name: BUTTON });
    expect(be.sent("assistant_ask")).toHaveLength(0);

    await user.click(button);
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const input = be.sent("assistant_ask")[0].input as Record<string, unknown>;
    expect(input).toMatchObject({ action: "explainPlan", sql: "select * from pg_class" });
    expect(JSON.parse(input.plan as string)).toEqual(PLAN);
    // The plan window gives way to the panel the answer lands in.
    await waitFor(() => expect(document.querySelector(".explain-modal")).not.toBeInTheDocument());
    expect(await screen.findByRole("complementary", { name: "Assistant" })).toBeInTheDocument();
  });

  it("other actions never carry a plan or a result shape", async () => {
    be.on("pg_query", (a) => (a.detached ? PLAN_RESULT : textPlan(LINES)));
    be.on("pg_rows", pageOf(LINES));
    const user = await connected();
    await run(user, "explain select * from orders");
    await screen.findByRole("button", { name: BUTTON });
    await user.keyboard("{Meta>}j{/Meta}");
    await user.type(await screen.findByRole("textbox", { name: "Ask the assistant" }), "what next?{Enter}");
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const input = be.sent("assistant_ask")[0].input as Record<string, unknown>;
    expect(input.action).toBe("chat");
    expect("plan" in input).toBe(false);
    expect("result" in input).toBe(false);
  });
});

describe("App — Ask the assistant about this result", () => {
  const RESULT_BUTTON = "Ask the assistant about this result";

  it("sends the SQL and the shape only, never a cell, and only when pressed", async () => {
    const user = await connected();
    await run(user, "select kind, n from t");
    expect(await screen.findByText("13109")).toBeInTheDocument();
    expect(screen.getByText("Sends column names and types, the row count and timing. Never any values.")).toBeInTheDocument();
    expect(be.sent("assistant_ask")).toHaveLength(0);

    await user.click(screen.getByRole("button", { name: RESULT_BUTTON }));
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const input = be.sent("assistant_ask")[0].input as Record<string, unknown>;
    expect(input).toMatchObject({ action: "askResult", sql: "select kind, n from t", error: null });
    expect(input.result).toEqual({
      columns: [
        { name: "kind", dbType: "text" },
        { name: "n", dbType: "int4" },
      ],
      rowCount: 2,
      stoppedAtLimit: false,
      elapsedMs: null,
      rowsAffected: null,
      failed: false,
    });
    // The grid's values are nowhere in the request.
    const json = JSON.stringify(input);
    for (const cell of ["13109", "4132", '"r"', '"i"']) expect(json).not.toContain(cell);
    expect(await screen.findByRole("complementary", { name: "Assistant" })).toBeInTheDocument();
  });

  it("says when reading stopped at the row limit", async () => {
    be.on("pg_query", () => ({ ...textPlan(["x"]), columns: [{ name: "id", dbType: "int8" }], totalRows: 20_000, storedRows: 20_000, totalKnown: false }));
    be.on("pg_rows", pageOf(["1"]));
    const user = await connected();
    await run(user, "select id from big");
    await user.click(await screen.findByRole("button", { name: RESULT_BUTTON }));
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    expect((be.sent("assistant_ask")[0].input as { result: unknown }).result).toMatchObject({
      rowCount: 20_000,
      stoppedAtLimit: true,
      elapsedMs: 3,
    });
  });

  it("is offered for a failed statement, with its error and no columns", async () => {
    be.on("pg_query", () => {
      throw new Error("Undefined column [SQLSTATE 42703]\ncolumn \"totl\" does not exist");
    });
    const user = await connected();
    await run(user, "select totl from orders");
    await user.click(await screen.findByRole("button", { name: RESULT_BUTTON }));
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const input = be.sent("assistant_ask")[0].input as Record<string, unknown>;
    expect(input).toMatchObject({
      action: "askResult",
      error: expect.stringContaining("SQLSTATE 42703"),
      result: { columns: [], failed: true },
    });
  });

  it("is not offered before anything has run", async () => {
    await connected();
    expect(screen.queryByRole("button", { name: RESULT_BUTTON })).not.toBeInTheDocument();
  });
});

describe("App — the switches in What the assistant may receive", () => {
  const settings = (over: Record<string, boolean>) =>
    be.on("assistant_settings_get", () => ({
      anthropicConfigured: true,
      ollamaEnabled: false,
      ollamaUrl: "http://localhost:11434",
      ollamaAllowRemote: false,
      ollamaAllowCloud: false,
      claudeCodeEnabled: false,
      claudeCodePath: null,
      defaultProvider: "anthropic",
      defaultModel: "claude-sonnet-5-5",
      schemaDetails: false,
      allowPlans: true,
      allowResultShape: true,
      ...over,
    }));

  it("hides every plan button when query plans are off", async () => {
    settings({ allowPlans: false });
    be.on("pg_query", (a) => (a.detached ? PLAN_RESULT : textPlan(LINES)));
    be.on("pg_rows", pageOf(LINES));
    const user = await connected();
    await run(user, "explain analyze select * from orders");
    expect(await screen.findByText(/Rows Removed by Filter/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: BUTTON })).not.toBeInTheDocument();
    // The result button is its own switch, still on.
    expect(screen.getByRole("button", { name: "Ask the assistant about this result" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Plan" }));
    await screen.findAllByText(/Seq Scan on pg_class/);
    expect(screen.queryByRole("button", { name: BUTTON })).not.toBeInTheDocument();
  });

  it("hides the result button when the result shape is off", async () => {
    settings({ allowResultShape: false });
    const user = await connected();
    await run(user, "select kind, n from t");
    expect(await screen.findByText("13109")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Ask the assistant about this result" })).not.toBeInTheDocument();
  });
});
