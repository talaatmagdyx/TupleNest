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

  it("other actions never carry a plan", async () => {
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
  });
});
