import type { AssistantSettings as Settings } from "../assistant/api";

/** One switch in the group: what it lets the assistant receive, and when. */
type Item = { key: "schemaDetails" | "allowPlans" | "allowResultShape"; label: string; hint: string; fallback: boolean };

const ITEMS: Item[] = [
  {
    key: "schemaDetails",
    label: "Keys, indexes and table sizes",
    hint:
      "Adds primary keys, foreign keys, unique constraints, CREATE INDEX definitions, row estimates and table sizes " +
      "to the table listing, for the tables the explorer has loaded. Still no row values, but a partial index's " +
      "definition can contain a constant from its WHERE clause.",
    fallback: false,
  },
  {
    key: "allowPlans",
    label: "Query plans (when you press Ask about this plan)",
    hint:
      "A plan's operations, costs, timings and row counts, and any constants in its conditions, which can come from " +
      "a view or a row-level-security policy. Off hides the button and the assistant refuses plans.",
    fallback: true,
  },
  {
    key: "allowResultShape",
    label: "Result shape: columns, row count, timing (when you press Ask about this result)",
    hint: "Column names and types, the row count, the duration and rows affected. Never a value. Off hides the button.",
    fallback: true,
  },
];

/**
 * Settings › Assistant › What the assistant may receive. The always-sent
 * parts are listed, not switched; each switch is stored in the Rust side's
 * settings and enforced there, whatever the panel asks for.
 */
export default function ReceiveGroup(p: { s: Settings; persist: (patch: Partial<Settings>) => Promise<boolean> }) {
  return (
    <div className="as-card" role="group" aria-labelledby="as-receive-title">
      <div className="as-card-head">
        <span id="as-receive-title" className="as-card-title">
          What the assistant may receive
        </span>
      </div>
      <div className="as-hint">
        Always: your question, the SQL, error messages, and table and column names and types. Never result rows.
      </div>
      {ITEMS.map((it) => {
        const on = p.s[it.key] ?? it.fallback;
        return (
          <div key={it.key}>
            <div className="as-card-head">
              <span>{it.label}</span>
              <button
                className={`toggle ${on ? "on" : ""}`}
                role="switch"
                aria-checked={on}
                aria-label={it.label}
                onClick={() => void p.persist({ [it.key]: !on })}
              >
                <span className="knob" aria-hidden />
              </button>
            </div>
            <div className="as-hint">{it.hint}</div>
          </div>
        );
      })}
      <div className="as-hint">
        <b>What will be sent</b>, under the panel&apos;s message box, shows the exact request before you send it. It is
        built on this computer and has no switch.
      </div>
    </div>
  );
}
