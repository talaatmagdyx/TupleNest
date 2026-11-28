import {
  DEFAULT_ENV_RULES,
  type AssistantSettings as Settings,
  type EnvRule,
  type EnvRuleKey,
  type EnvRules,
} from "../assistant/api";

const ROWS: { key: EnvRuleKey; label: string }[] = [
  { key: "prod", label: "prod" },
  { key: "staging", label: "staging" },
  { key: "test", label: "test" },
  { key: "dev", label: "dev" },
  { key: "untagged", label: "No tag" },
];

const CHOICES: { value: EnvRule; label: string }[] = [
  { value: "any", label: "Any provider" },
  { value: "localOnly", label: "Local models only" },
  { value: "off", label: "Off" },
];

/**
 * Settings › Assistant › Rules by environment. Stored in the Rust side's
 * settings and enforced there against the live session's own environment,
 * whatever the panel asks for.
 */
export default function EnvRulesGroup(p: { s: Settings; persist: (patch: Partial<Settings>) => Promise<boolean> }) {
  const rules: EnvRules = { ...DEFAULT_ENV_RULES, ...(p.s.envRules ?? {}) };
  return (
    <div className="as-card" role="group" aria-labelledby="as-env-title">
      <div className="as-card-head">
        <span id="as-env-title" className="as-card-title">
          Rules by environment
        </span>
      </div>
      <div className="as-hint">
        What the assistant may use while you are connected to a database with this tag. <b>Local models only</b> means
        Ollama on this computer: no Ollama cloud models, no Ollama on another computer, no Anthropic key and no Claude
        Code. <b>Off</b> sends nothing. Every environment starts at Any provider.
      </div>
      {ROWS.map((r) => (
        <div key={r.key} className="as-card-head">
          <span className="mono">{r.label}</span>
          <select
            aria-label={`Assistant rule for ${r.label}`}
            value={rules[r.key]}
            onChange={(e) => void p.persist({ envRules: { ...rules, [r.key]: e.target.value as EnvRule } })}
          >
            {CHOICES.map((c) => (
              <option key={c.value} value={c.value}>
                {c.label}
              </option>
            ))}
          </select>
        </div>
      ))}
      <div className="as-hint">
        The environment is the one TupleNest connected with, from the saved connection. With no connection open, no
        rule applies: nothing of a database is sent.
      </div>
    </div>
  );
}
