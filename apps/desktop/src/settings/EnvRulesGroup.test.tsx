import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import AssistantSettings, { OLLAMA_DEFAULT_URL } from "./AssistantSettings";
import { backend, type Backend } from "../test/backend";
import type { AssistantSettings as S } from "../assistant/api";

/** Settings › Assistant › Rules by environment. */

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
  };
  be.on("assistant_settings_get", () => current);
  be.on("assistant_settings_set", (a) => {
    current = { ...current, ...(a.settings as Partial<S>) };
    return current;
  });
});

const group = async () => within(await screen.findByRole("group", { name: "Rules by environment" }));

describe("Rules by environment", () => {
  it("has a row per environment, every one on Any provider by default", async () => {
    render(<AssistantSettings />);
    const g = await group();
    for (const env of ["prod", "staging", "test", "dev", "No tag"]) {
      expect((g.getByRole("combobox", { name: `Assistant rule for ${env}` }) as HTMLSelectElement).value).toBe("any");
    }
    expect(g.getByText(/no Ollama cloud models, no Ollama on another computer/)).toBeInTheDocument();
  });

  it("is the first group in the section", async () => {
    render(<AssistantSettings />);
    const g = await screen.findByRole("group", { name: "Rules by environment" });
    const receive = screen.getByRole("group", { name: "What the assistant may receive" });
    expect(g.compareDocumentPosition(receive) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.getByRole("textbox", { name: "Ollama URL" }).compareDocumentPosition(g)).toBe(
      Node.DOCUMENT_POSITION_PRECEDING,
    );
  });

  it("saves a rule in the Rust settings, keeping the others", async () => {
    current.envRules = { prod: "any", staging: "off", test: "any", dev: "any", untagged: "any" };
    const user = userEvent.setup();
    render(<AssistantSettings />);
    const g = await group();
    await user.selectOptions(g.getByRole("combobox", { name: "Assistant rule for prod" }), "localOnly");
    await waitFor(() => expect(be.sent("assistant_settings_set")).toHaveLength(1));
    expect(be.sent("assistant_settings_set")[0].settings).toMatchObject({
      envRules: { prod: "localOnly", staging: "off", test: "any", dev: "any", untagged: "any" },
    });
  });

  it("leaves the rules out of an update when the backend did not report them", async () => {
    const user = userEvent.setup();
    render(<AssistantSettings />);
    await user.click(await screen.findByRole("switch", { name: "Use Ollama" }));
    await waitFor(() => expect(be.sent("assistant_settings_set")).toHaveLength(1));
    expect("envRules" in (be.sent("assistant_settings_set")[0].settings as object)).toBe(false);
  });
});
