import { invoke } from "@tauri-apps/api/core";

/**
 * The assistant's IPC surface. Every network request is made by the Rust
 * side (src-tauri/src/assistant); the WebView only sends what the user typed
 * and the editor's text, and never sees the API key or its keychain ref.
 */

/** `claudecode`: the user's own installed and signed-in Claude Code CLI. */
export type Provider = "anthropic" | "ollama" | "claudecode";
/** `explainPlan`: Ask about this plan, the only action that sends a plan.
 *  `askResult`: Ask about this result, the only one that sends a result's shape. */
export type Action = "chat" | "explain" | "fix" | "write" | "explainPlan" | "askResult";

/** A result's shape for Ask about this result: names, types and counts,
 *  never a value. The Rust side refuses any other field. */
export type ResultShape = {
  columns: { name: string; dbType: string }[];
  rowCount: number;
  /** Reading stopped at the app's row limit; the query returns more. */
  stoppedAtLimit: boolean;
  elapsedMs: number | null;
  rowsAffected: number | null;
  /** The statement failed; the error goes in `AskInput.error`. */
  failed: boolean;
};
export type Role = "user" | "assistant";

/** Event each piece of an answer arrives on (`CHUNK_EVENT` in Rust). */
export const CHUNK_EVENT = "assistant:chunk";
export type ChunkPayload = { id: string; text: string };

/** Shown in the panel footer. Says what the Rust side enforces. */
export const PRIVACY_NOTE = "Sends the query and table names. Row data is never sent.";

/** Shown next to every Ask about this plan button. */
export const PLAN_NOTE =
  "Sends the query plan: operations, costs, timings, row counts and any constants in its conditions. Never result rows.";

/** Shown next to every Ask about this result button. */
export const RESULT_NOTE = "Sends column names and types, the row count and timing. Never any values.";

export type AssistantSettings = {
  anthropicConfigured: boolean;
  ollamaEnabled: boolean;
  ollamaUrl: string;
  ollamaAllowRemote: boolean;
  /** Opt-in to Ollama's cloud models, which run on ollama.com. Enforced in Rust. */
  ollamaAllowCloud: boolean;
  /** Claude via the user's own Claude Code. Off by default. */
  claudeCodeEnabled: boolean;
  /** An explicit path to `claude`; null means search PATH and the usual places. */
  claudeCodePath: string | null;
  defaultProvider: Provider | null;
  defaultModel: string | null;
  /** What the assistant may receive: keys, index definitions and table sizes
   *  in the schema listing. Off by default; enforced in Rust. */
  schemaDetails?: boolean;
  /** Query plans, when you press Ask about this plan. On by default. */
  allowPlans?: boolean;
  /** A result's shape, when you press Ask about this result. On by default. */
  allowResultShape?: boolean;
  /** Rules by environment: which providers may be used while connected to a
   *  database with this tag. Any provider by default; enforced in Rust. */
  envRules?: EnvRules;
};

/** `localOnly`: Ollama on this computer only. `off`: nothing is sent. */
export type EnvRule = "any" | "localOnly" | "off";
export type EnvRuleKey = "prod" | "staging" | "test" | "dev" | "untagged";
export type EnvRules = Record<EnvRuleKey, EnvRule>;
export const DEFAULT_ENV_RULES: EnvRules = { prod: "any", staging: "any", test: "any", dev: "any", untagged: "any" };

export type AssistantSettingsInput = Omit<AssistantSettings, "anthropicConfigured">;

/**
 * `cloud`: runs off this computer (an Ollama cloud model on ollama.com).
 * `available`: false for a cloud model the user has not opted in to, or one
 * the rule for the connected environment does not allow (`unavailableReason`).
 * `parameterSize`: Ollama's `details.parameter_size`, when listed.
 */
export type ModelOption = {
  provider: Provider;
  model: string;
  label: string;
  cloud?: boolean;
  available?: boolean;
  unavailableReason?: string | null;
  parameterSize?: string | null;
};
export type ModelsOut = {
  options: ModelOption[];
  defaultProvider: Provider | null;
  defaultModel: string | null;
  ollamaError: string | null;
  ollamaAllowCloud?: boolean;
  /** Set when Claude Code is turned on but no usable `claude` was found. */
  claudeCodeError?: string | null;
  /** One line when the rule for the connected environment restricts the
   *  assistant. Worked out by the Rust side from the live session. */
  envNotice?: string | null;
};

/** Which `claude` would run, and its `--version`, or why none can. */
export type ClaudeCodeStatus = { path: string | null; version: string | null; error: string | null };

/** One model from Ollama's `/api/tags`, as the Rust side parsed it. */
export type OllamaModel = { name: string; cloud: boolean; remoteHost: string | null };

/** Where a cloud model's prompt goes, for labels. */
export function cloudHost(m: OllamaModel): string {
  try {
    return m.remoteHost ? new URL(m.remoteHost).hostname : "ollama.com";
  } catch {
    return "ollama.com";
  }
}

export const ollamaLabel = (m: OllamaModel) => (m.cloud ? `${m.name} · cloud via ${cloudHost(m)}` : `${m.name} · Ollama`);

export type AskInput = {
  action: Action;
  message: string;
  sql?: string | null;
  error?: string | null;
  turns?: { role: Role; text: string }[];
  /** The query plan, for `explainPlan` only; refused by the Rust side on any
   *  other action. */
  plan?: string | null;
  /** The result's shape, for `askResult` only; refused on any other action. */
  result?: ResultShape | null;
};

export const ANTHROPIC_MODELS: { model: string; label: string }[] = [
  { model: "claude-sonnet-5-5", label: "Claude Sonnet 5.5" },
  { model: "claude-opus-5-5", label: "Claude Opus 5.5" },
  { model: "claude-haiku-5-5", label: "Claude Haiku 5.5" },
];

/** The Claude Code CLI's model aliases; `default` uses what Claude Code is set to. */
export const CLAUDE_CODE_MODELS: { model: string; label: string }[] = [
  { model: "default", label: "Your Claude Code default" },
  { model: "sonnet", label: "Claude Sonnet" },
  { model: "opus", label: "Claude Opus" },
  { model: "haiku", label: "Claude Haiku" },
];

export const getSettings = () => invoke<AssistantSettings>("assistant_settings_get");
export const setSettings = (settings: AssistantSettingsInput) =>
  invoke<AssistantSettings>("assistant_settings_set", { settings });
export const saveKey = (key: string) => invoke<AssistantSettings>("assistant_key_save", { key });
export const removeKey = () => invoke<AssistantSettings>("assistant_key_remove");
export const testAnthropic = (key: string | null) => invoke<string>("assistant_anthropic_test", { key });
export const testOllama = (url: string, allowRemote: boolean) =>
  invoke<OllamaModel[]>("assistant_ollama_test", { url, allowRemote });
export const claudeCodeStatus = () => invoke<ClaudeCodeStatus>("assistant_claude_code_status");
export const testClaudeCode = () => invoke<string>("assistant_claude_code_test");
export const listModels = () => invoke<ModelsOut>("assistant_models");
export const ask = (id: string, provider: Provider, model: string, input: AskInput) =>
  invoke<{ cancelled: boolean }>("assistant_ask", { id, provider, model, input });
/** Exactly what `ask` would transmit for `input`, built by the same Rust code
 *  (`build_prompt`). Local: nothing is sent and nothing runs. */
export type PromptPreview = { system: string; messages: { role: Role; text: string }[] };
export const preview = (provider: Provider, input: AskInput, model?: string) =>
  invoke<PromptPreview>("assistant_preview", { provider, model: model ?? null, input });
export const cancel = (id: string) => invoke<boolean>("assistant_cancel", { id });

/** Tauri rejects with the command's error string; anything else is stringified. */
export function errorText(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}
