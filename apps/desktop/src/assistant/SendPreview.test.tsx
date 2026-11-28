import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { listen } from "@tauri-apps/api/event";
import AssistantPanel from "./AssistantPanel";
import { backend, type Backend } from "../test/backend";

/** "What will be sent": the Rust side's own prompt for the next Send, asked
 *  for only while the section is open, and never a request of its own. */

let be: Backend;

beforeEach(() => {
  be = backend();
  vi.mocked(listen).mockImplementation((async () => () => {}) as never);
  be.on("assistant_models", () => ({
    options: [{ provider: "anthropic", model: "claude-sonnet-5-5", label: "Claude Sonnet 5.5 · your key" }],
    defaultProvider: "anthropic",
    defaultModel: "claude-sonnet-5-5",
    ollamaError: null,
  }));
  be.on("assistant_preview", (a) => ({
    system: "SYSTEM TEXT FROM RUST",
    messages: [{ role: "user", text: `BODY FOR ${(a.input as { message: string }).message}` }],
  }));
  be.on("assistant_ask", async () => ({ cancelled: false }));
});

const props = () => ({
  sql: "select * from orders",
  env: "dev",
  request: null,
  onInsert: vi.fn(),
  onApply: vi.fn(),
  onOpenSettings: vi.fn(),
  onClose: vi.fn(),
  onToast: vi.fn(),
});

describe("What will be sent", () => {
  it("is not computed while closed", async () => {
    const user = userEvent.setup();
    render(<AssistantPanel {...props()} />);
    await screen.findByRole("combobox", { name: "Model" });
    await user.type(screen.getByRole("textbox", { name: "Ask the assistant" }), "why slow");
    await new Promise((r) => setTimeout(r, 400));
    expect(be.sent("assistant_preview")).toHaveLength(0);
  });

  it("shows the Rust prompt for exactly the request Send then makes", async () => {
    const user = userEvent.setup();
    render(<AssistantPanel {...props()} />);
    await screen.findByRole("combobox", { name: "Model" });
    await user.click(screen.getByText("What will be sent"));
    await user.type(screen.getByRole("textbox", { name: "Ask the assistant" }), "why slow");
    expect(await screen.findByText("SYSTEM TEXT FROM RUST")).toBeInTheDocument();
    expect(await screen.findByText("BODY FOR why slow")).toBeInTheDocument();
    // Debounced: one preview for the whole word, not one per key.
    expect(be.sent("assistant_preview").length).toBeLessThan(3);
    // Nothing was sent to a model to build it.
    expect(be.sent("assistant_ask")).toHaveLength(0);

    await user.keyboard("{Enter}");
    await waitFor(() => expect(be.sent("assistant_ask")).toHaveLength(1));
    const previews = be.sent("assistant_preview");
    const previewed = previews[previews.length - 1];
    const asked = be.sent("assistant_ask")[0];
    expect(previewed.provider).toBe(asked.provider);
    expect(previewed.input).toEqual(asked.input);
  });
});
