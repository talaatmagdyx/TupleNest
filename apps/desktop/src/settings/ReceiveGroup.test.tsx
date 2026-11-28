import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import AssistantSettings, { OLLAMA_DEFAULT_URL } from "./AssistantSettings";
import { backend, type Backend } from "../test/backend";
import type { AssistantSettings as S } from "../assistant/api";

/** Settings › Assistant › What the assistant may receive. */

let be: Backend;
let current: S;

beforeEach(() => {
  be = backend();
  current = {
    anthropicConfigured: false,
    ollamaEnabled: false,
    ollamaUrl: OLLAMA_DEFAULT_URL,
    ollamaAllowRemote: false,
    ollamaAllowCloud: false,
    claudeCodeEnabled: false,
    claudeCodePath: null,
    defaultProvider: null,
    defaultModel: null,
    schemaDetails: false,
  };
  be.on("assistant_settings_get", () => current);
  be.on("assistant_settings_set", (a) => {
    current = { ...current, ...(a.settings as Partial<S>) };
    return current;
  });
});

const group = async () => within(await screen.findByRole("group", { name: "What the assistant may receive" }));

describe("What the assistant may receive", () => {
  it("lists what is always sent, and keys, indexes and sizes off", async () => {
    render(<AssistantSettings />);
    const g = await group();
    expect(g.getByText(/Always: your question, the SQL, error messages, and table and column names/)).toBeInTheDocument();
    expect(g.getByRole("switch", { name: "Keys, indexes and table sizes" })).toHaveAttribute("aria-checked", "false");
    expect(g.getByText(/partial index's definition can contain a constant/)).toBeInTheDocument();
  });

  it("turns keys, indexes and sizes on, in the Rust settings", async () => {
    const user = userEvent.setup();
    render(<AssistantSettings />);
    const g = await group();
    await user.click(g.getByRole("switch", { name: "Keys, indexes and table sizes" }));
    await waitFor(() => expect(be.sent("assistant_settings_set")).toHaveLength(1));
    expect(be.sent("assistant_settings_set")[0].settings).toMatchObject({ schemaDetails: true });
    await waitFor(() =>
      expect(g.getByRole("switch", { name: "Keys, indexes and table sizes" })).toHaveAttribute("aria-checked", "true"),
    );
  });

  it("has query plans and result shapes on by default, and turns them off", async () => {
    delete current.allowPlans;
    delete current.allowResultShape;
    const user = userEvent.setup();
    render(<AssistantSettings />);
    const g = await group();
    const plans = g.getByRole("switch", { name: "Query plans (when you press Ask about this plan)" });
    const shape = g.getByRole("switch", {
      name: "Result shape: columns, row count, timing (when you press Ask about this result)",
    });
    expect(plans).toHaveAttribute("aria-checked", "true");
    expect(shape).toHaveAttribute("aria-checked", "true");
    await user.click(plans);
    await waitFor(() => expect(be.sent("assistant_settings_set")).toHaveLength(1));
    expect(be.sent("assistant_settings_set")[0].settings).toMatchObject({ allowPlans: false });
    await user.click(
      g.getByRole("switch", { name: "Result shape: columns, row count, timing (when you press Ask about this result)" }),
    );
    await waitFor(() => expect(be.sent("assistant_settings_set")).toHaveLength(2));
    expect(be.sent("assistant_settings_set")[1].settings).toMatchObject({ allowPlans: false, allowResultShape: false });
    expect(g.getByText(/has no switch/)).toBeInTheDocument();
  });

  it("leaves a switch the backend did not report out of the update", async () => {
    delete current.schemaDetails;
    const user = userEvent.setup();
    render(<AssistantSettings />);
    await user.click(await screen.findByRole("switch", { name: "Use Ollama" }));
    await waitFor(() => expect(be.sent("assistant_settings_set")).toHaveLength(1));
    expect("schemaDetails" in (be.sent("assistant_settings_set")[0].settings as object)).toBe(false);
  });
});
