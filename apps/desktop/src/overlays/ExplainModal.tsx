import { useState } from "react";
import { ModalHead, Overlay } from "./Overlays";
import { Menu, MenuGroup } from "../lib/a11y";
import PlanView from "./PlanView";
import type { PlanNode, PlanStats } from "./PlanView";
import {
  OPTION_META,
  explainLabel,
  optionIssues,
  type ExplainFormat,
  type ExplainOptions,
  type Insight,
} from "../lib/explain";
import type { IndexSuggestion } from "../lib/index-advisor";
import PlanAsk from "../assistant/PlanAsk";
import PlanCompare from "./PlanCompare";
import { readPlanDoc } from "../lib/plan-compare";
import { recordPlan, usePlanHistory } from "../lib/plan-history";
import { kbd } from "../lib/platform";

/** Re-exported so callers keep importing the node shape from here. The drawing
 *  itself lives in PlanView, which the paste-a-plan window shares. */
export type { PlanNode, PlanStats } from "./PlanView";

const FORMATS: ExplainFormat[] = ["json", "text", "yaml", "xml"];

type Props = {
  title: string;
  sql: string;
  options: ExplainOptions;
  serverMajor?: number;
  statement: string;
  /** Raw server payload — shown as-is for the non-JSON formats. */
  raw: string;
  /** True when the options have been changed since the shown plan was produced. */
  stale: boolean;
  nodes: PlanNode[] | null; // null = running
  stats: PlanStats;
  suggestion: string | null;
  /** Richer, ordered observations. When present, shown instead of `suggestion`. */
  insights?: Insight[];
  /** Runnable CREATE INDEX statements the plan implies. */
  indexSuggestions?: IndexSuggestion[];
  error: string | null;
  busy: boolean;
  onOptions: (o: ExplainOptions) => void;
  onRerun: () => void;
  onExport: (kind: "json" | "txt" | "md") => void;
  onCopy: (kind: "json" | "txt" | "md") => void;
  onClose: () => void;
  /** Ask the assistant about this plan. Absent, no button. */
  onAskAssistant?: () => void;
  /** The plan history entry this plan was kept as. Absent (a format that is
   *  not JSON or text, or a run that failed), nothing to compare. */
  planId?: number | null;
};

/** What "Compare with…" is showing: nothing, the paste box for the other
 *  side, or a comparison with a kept plan. */
type CompareState = null | { kind: "paste" } | { kind: "with"; otherId: number; swapped: boolean };

export default function ExplainModal(p: Props) {
  const [menu, setMenu] = useState(false);
  const [cmpMenu, setCmpMenu] = useState(false);
  const [compare, setCompare] = useState<CompareState>(null);
  const [pasted, setPasted] = useState("");
  const [pasteError, setPasteError] = useState(false);
  const history = usePlanHistory();
  const current = history.find((e) => e.id === p.planId) ?? null;
  // Newest first: the plan you just ran before is the likeliest "before".
  const others = history.filter((e) => e.id !== p.planId).reverse();
  const other = compare?.kind === "with" ? (history.find((e) => e.id === compare.otherId) ?? null) : null;
  // The older plan is "before" unless swapped.
  const ordered =
    current && other
      ? (other.at <= current.at) !== (compare?.kind === "with" && compare.swapped)
        ? { before: other, after: current }
        : { before: current, after: other }
      : null;

  const comparePasted = () => {
    const read = readPlanDoc(pasted);
    if (!read) {
      setPasteError(true);
      return;
    }
    const e = recordPlan({ sql: null, title: "Pasted plan", source: "pasted", format: read.format, raw: pasted });
    setPasteError(false);
    setPasted("");
    // A paste made for this comparison is the "before" — you paste the plan
    // you had, to see what the one on screen changed.
    setCompare({ kind: "with", otherId: e.id, swapped: true });
  };

  if (compare && current) {
    return (
      <Overlay onClose={p.onClose}>
        <div className="modal explain-modal compare">
          <ModalHead
            title={
              <span style={{ display: "inline-flex", gap: 9, alignItems: "center" }}>
                <span className="chip" style={{ color: "var(--tn-accent)", background: "var(--tn-as)" }}>
                  COMPARE PLANS
                </span>
                <span className="mono" style={{ fontSize: 12, color: "var(--tn-tm)" }}>
                  read on this machine, nothing is run or sent
                </span>
              </span>
            }
            actions={
              <button className="btn" onClick={() => setCompare(null)}>
                Back to plan
              </button>
            }
            onClose={p.onClose}
          />
          {compare.kind === "paste" && (
            <div className="paste-wrap" style={{ paddingTop: 12 }}>
              <div className={`paste-zone ${pasted ? "filled" : ""}`}>
                <textarea
                  aria-label="Paste the plan to compare with"
                  placeholder="Paste the other plan — psql text or FORMAT JSON"
                  spellCheck={false}
                  autoCapitalize="none"
                  autoCorrect="off"
                  autoFocus
                  value={pasted}
                  onChange={(e) => {
                    setPasted(e.target.value);
                    setPasteError(false);
                  }}
                  onKeyDown={(e) => {
                    if ((e.metaKey || e.ctrlKey) && e.key === "Enter" && pasted.trim()) comparePasted();
                  }}
                />
              </div>
              <div className="paste-bar">
                <span className="pb-meta">The pasted plan is the before side; swap it once shown.</span>
                <span className="grow" />
                <span className="pb-meta">{kbd("mod", "↵")}</span>
                <button className="btn primary" disabled={!pasted.trim()} onClick={comparePasted}>
                  Compare
                </button>
              </div>
              {pasteError && (
                <div className="ex-issue error" role="alert" style={{ marginTop: 10 }}>
                  That doesn&apos;t look like a PostgreSQL plan. Paste the whole EXPLAIN output, text or JSON.
                </div>
              )}
            </div>
          )}
          {ordered && compare.kind === "with" && (
            <PlanCompare
              before={ordered.before}
              after={ordered.after}
              onSwap={() => setCompare({ ...compare, swapped: !compare.swapped })}
            />
          )}
        </div>
      </Overlay>
    );
  }
  const issues = optionIssues(p.options, p.sql, p.serverMajor);
  const errors = issues.filter((i) => i.level === "error");
  const warnings = issues.filter((i) => i.level === "warning");
  // FORMAT JSON is what we parse into the tree; anything else can only be
  // exported raw, so say so rather than showing an empty plan.
  const rawOnly = p.options.format !== "json";

  const toggle = (key: keyof ExplainOptions) => p.onOptions({ ...p.options, [key]: !p.options[key] });

  return (
    <Overlay onClose={p.onClose}>
      <div className="modal explain-modal">
        <ModalHead
          title={
            <span style={{ display: "inline-flex", gap: 9, alignItems: "center" }}>
              <span className="chip" style={{ color: "var(--tn-accent)", background: "var(--tn-as)" }}>
                {explainLabel(p.options)}
              </span>{" "}
              <span className="mono" style={{ fontSize: 12, color: "var(--tn-tm)" }}>
                {p.title}
              </span>
            </span>
          }
          actions={
            <>
              <div className="menu-wrap">
                <button
                  className="btn"
                  disabled={!p.nodes && !p.error}
                  onClick={() => setMenu((m) => !m)}
                  aria-haspopup="menu"
                  aria-expanded={menu}
                >
                  Export <span aria-hidden>▾</span>
                </button>
                {menu && (
                  <Menu className="drop-menu" label="Export plan" onClose={() => setMenu(false)}>
                    <MenuGroup id="plan-save" label="Save plan as">
                      <button role="menuitem" onClick={() => { setMenu(false); p.onExport("json"); }}>
                        JSON <span>.json</span>
                      </button>
                      <button role="menuitem" onClick={() => { setMenu(false); p.onExport("txt"); }}>
                        Text tree <span>.txt</span>
                      </button>
                      <button role="menuitem" onClick={() => { setMenu(false); p.onExport("md"); }}>
                        Markdown <span>.md</span>
                      </button>
                    </MenuGroup>
                    <div className="divider" role="separator" />
                    <MenuGroup id="plan-copy" label="Copy to clipboard">
                      <button role="menuitem" onClick={() => { setMenu(false); p.onCopy("json"); }}>
                        JSON <span>for pev2 / depesz</span>
                      </button>
                      <button role="menuitem" onClick={() => { setMenu(false); p.onCopy("txt"); }}>
                        Text tree
                      </button>
                    </MenuGroup>
                  </Menu>
                )}
              </div>
              <div className="menu-wrap">
                <button
                  className="btn"
                  disabled={!current || p.busy}
                  title={
                    current
                      ? "Compare this plan with an earlier one, or with a pasted plan"
                      : "Comparison needs a finished plan in JSON or text format"
                  }
                  onClick={() => setCmpMenu((m) => !m)}
                  aria-haspopup="menu"
                  aria-expanded={cmpMenu}
                >
                  Compare with… <span aria-hidden>▾</span>
                </button>
                {cmpMenu && (
                  <Menu className="drop-menu cmp-menu" label="Compare with" onClose={() => setCmpMenu(false)}>
                    <MenuGroup id="plan-earlier" label="Earlier plans this session">
                      {others.map((e) => (
                        <button
                          key={e.id}
                          role="menuitem"
                          onClick={() => {
                            setCmpMenu(false);
                            setCompare({ kind: "with", otherId: e.id, swapped: false });
                          }}
                        >
                          <b className="cmp-mi-title">{e.title}</b>
                          <span>
                            {new Date(e.at).toLocaleTimeString()} · {e.source === "pasted" ? "pasted" : e.format}
                          </span>
                        </button>
                      ))}
                      {others.length === 0 && <div className="menu-empty">None yet. Re-run or paste a plan.</div>}
                    </MenuGroup>
                    <div className="divider" role="separator" />
                    <button
                      role="menuitem"
                      onClick={() => {
                        setCmpMenu(false);
                        setCompare({ kind: "paste" });
                      }}
                    >
                      Paste a plan… <span>text or JSON</span>
                    </button>
                  </Menu>
                )}
              </div>
              <button className="btn primary" onClick={p.onRerun} disabled={p.busy || errors.length > 0}>
                {p.busy ? "Running…" : "Re-run"}
              </button>
            </>
          }
          onClose={p.onClose}
        />

        <div className="ex-opts">
          {OPTION_META.map((m) => {
            const on = !!p.options[m.key];
            const unavailable = m.since !== undefined && p.serverMajor !== undefined && p.serverMajor < m.since;
            return (
              <button
                key={m.key}
                className={`ex-opt ${on ? "on" : ""} ${m.key === "analyze" && on ? "danger" : ""}`}
                title={unavailable ? `${m.hint} — needs PostgreSQL ${m.since}+` : m.hint}
                disabled={unavailable || p.busy}
                onClick={() => toggle(m.key)}
              >
                {m.label}
              </button>
            );
          })}
          <span className="ex-sep" />
          <select
            className="ex-format"
            value={p.options.format}
            disabled={p.busy}
            onChange={(e) => p.onOptions({ ...p.options, format: e.target.value as ExplainFormat })}
            title="Server output format. Only JSON can be drawn as a tree."
          >
            {FORMATS.map((f) => (
              <option key={f} value={f}>
                {f.toUpperCase()}
              </option>
            ))}
          </select>
        </div>

        {errors.map((i, k) => (
          <div key={k} className="ex-issue error">
            {i.message}
          </div>
        ))}
        {warnings.map((i, k) => (
          <div key={k} className="ex-issue warn">
            <strong>Careful.</strong> {i.message}
          </div>
        ))}
        {/* Never let changed options imply the plan below reflects them. */}
        {p.stale && !p.busy && errors.length === 0 && (
          <div className="ex-issue stale">
            Options changed — the plan below is from the previous run. Press <strong>Re-run</strong>.
          </div>
        )}

        <div className="ex-stmt mono" title={p.statement}>
          {p.statement}
        </div>

        {/* Only a finished plan, and only when pressed: never while it runs
            or after it failed. */}
        {p.onAskAssistant && !p.busy && !p.error && p.nodes && p.raw.trim() && (
          <PlanAsk onAsk={p.onAskAssistant} />
        )}

        <PlanView
          nodes={p.nodes}
          stats={p.stats}
          suggestion={p.suggestion}
          insights={p.insights}
          indexSuggestions={p.indexSuggestions}
          error={p.error}
          busy={p.busy}
          rawOnly={rawOnly}
          raw={p.raw}
        />
      </div>
    </Overlay>
  );
}
