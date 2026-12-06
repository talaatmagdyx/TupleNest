import { useState } from "react";
import type { QueryResult } from "../ipc/types";
import { planResultKind, readPlanResult } from "../lib/plan-result";
import PlanAsk, { ResultAsk } from "../assistant/PlanAsk";
import { resultShape } from "../assistant/shape";
import type { ResultShape } from "../assistant/api";
import { kbd } from "../lib/platform";
import { rowCountNote, STOPPED_AT_LIMIT, totalRowsText } from "../lib/sql";
import type { Catalog } from "../lib/complete";
import type { CellEdit, EditTarget } from "../lib/dml";
import Grid from "../results/Grid";
import HistoryPanel, { type HistoryPanelProps } from "../history/HistoryPanel";
import SqlEditor from "./SqlEditor";
import { PlayIcon } from "../lib/icons";
import { Menu, MenuGroup, TabList, tabPanelProps } from "../lib/a11y";
import { QUERY_PANEL_ID } from "./TabsBar";
import { completedText, dryRunLabel, isFixableError } from "../hooks/useQuery";
import type { ScriptReport, ScriptStep } from "../lib/script";

export type ResultTab = "results" | "chart" | "messages" | "history";
export type ChartDatum = { label: string; v: number };

type Props = {
  sql: string;
  onSqlChange: (s: string) => void;
  connected: boolean;
  running: boolean;
  inTx: boolean;
  editorH: number;
  onSplitStart: (e: React.MouseEvent) => void;
  status: { icon: string; text: string; color: string } | null;
  result: QueryResult | null;
  lastError: string | null;
  queryEpoch: number;
  resultTab: ResultTab;
  onResultTab: (t: ResultTab) => void;
  onRun: () => void;
  /** Run every statement in order (Run script). Absent, no button. */
  onRunScript?: () => void;
  /** Run ▾ › Run without timeout. Absent (not PostgreSQL), not offered. */
  onRunNoTimeout?: () => void;
  /** The last Run script's progress and outcome, for Messages. */
  script?: ScriptReport | null;
  /** Passed to the editor: see SqlEditor. */
  selectionRef?: React.MutableRefObject<
    (() => { start: number; end: number }) | null
  >;
  flash?: { start: number; end: number } | null;
  /** Dry-run the editor's statement. Absent, no button: not a statement a
   *  dry run takes, not connected, or a read-only connection. */
  onDryRun?: () => void;
  /** Run the statement behind a dry-run result through the normal Run path. */
  onRunForReal?: () => void;
  onCancel: () => void;
  onBegin: () => void;
  onCommit: () => void;
  onRollback: () => void;
  onExplain: () => void;
  onFormat: () => void;
  exportMenu: boolean;
  onToggleExport: () => void;
  onExport: (kind: "csv" | "json" | "md") => void;
  onCopyResult?: (kind: "csv" | "json" | "md") => void;
  csvSafe: boolean;
  onCsvSafe: (v: boolean) => void;
  chart: { title: string; sub: string; data: ChartDatum[] } | null;
  onInspect: (text: string, colName: string) => void;
  onCopyable: (v: string | null) => void;
  onToast: (t: string) => void;
  onVisibleRows: (first: number, last: number) => void;
  catalog?: Catalog;
  onPrefetchTables?: (tables: { schema: string; name: string }[]) => void;
  onPrefetchSchema?: (schema: string) => void;
  editTarget?: EditTarget | null;
  editReason?: string | null;
  edits?: CellEdit[];
  onStageEdit?: (e: CellEdit) => void;
  onReviewEdits?: () => void;
  onDiscardEdits?: () => void;
  // Taken from the panel rather than restated: the two copies had already
  // drifted, and this one still claimed the actions were synchronous.
  history: HistoryPanelProps;
  /** Id of the editor tab this panel belongs to, which names it. */
  tabId?: string;
  /** Ask the assistant to fix the failed statement. Absent, no button. */
  onFix?: () => void;
  /** The statement that produced `result`, for telling an EXPLAIN's plan
   *  apart from any other result. */
  ranSql?: string;
  /** Ask the assistant about a typed EXPLAIN's plan, given its text. Absent,
   *  no button; shown only for a result `planResultKind` recognises. */
  onAskPlan?: (plan: string) => void;
  /** Ask the assistant about the finished result, from its shape alone.
   *  Absent, no button. */
  onAskResult?: (shape: ResultShape) => void;
};

/** What a dry run does not undo, in one line. Said in the docs too. */
export const DRY_RUN_CAVEAT =
  "It really ran: it took the same locks and fired triggers, sequences advanced, and anything done outside the transaction (dblink, external calls, session advisory locks) was not undone. The count is the statement's own rows: rows changed by triggers or ON DELETE CASCADE are not in it. Run for real may change a different number of rows if the data changes in between.";

/** What the rows under a dry run's label are. */
function dryRunRowsNote(r: QueryResult): string {
  const d = r.dryRun!;
  if (d.rows === "countOnly")
    return "MERGE returns rows from PostgreSQL 17; the count only.";
  if (r.columns.length === 0) return "";
  const what =
    d.verb === "delete"
      ? "The rows that would be removed"
      : d.verb === "insert"
        ? "The rows that would be inserted"
        : d.verb === "update"
          ? "The rows with their new values"
          : "The rows as MERGE leaves them";
  const cap = r.truncated ? `, the first ${r.storedRows.toLocaleString()}` : "";
  return d.rows === "own"
    ? `What its own RETURNING returned${cap}.`
    : `${what}${cap}.`;
}

const STEP_ICON: Record<ScriptStep["status"], string> = {
  pending: "·",
  running: "▶",
  ok: "✓",
  error: "✕",
  declined: "■",
  cancelled: "■",
  skipped: "·",
};

const STEP_WORD: Partial<Record<ScriptStep["status"], string>> = {
  pending: "waiting",
  running: "running…",
  declined: "not run: you chose not to run it",
  cancelled: "cancelled",
  skipped: "not run: the script stopped before it",
};

/** Every statement of the last script and how it ended, in order. */
function ScriptMessages({ report }: { report: ScriptReport }) {
  return (
    <ol className="script-steps" aria-label="Script statements">
      {report.steps.map((st, i) => (
        <li key={i} className={`script-step ${st.status}`}>
          <span className="ss-icon" aria-hidden>
            {STEP_ICON[st.status]}
          </span>
          <span className="ss-n">{i + 1}</span>
          <code className="ss-sql mono">
            {st.sql.replace(/\s+/g, " ").slice(0, 120)}
          </code>
          <span className="ss-out">
            {st.status === "ok"
              ? `${st.summary ?? ""} · ${st.ms ?? 0} ms`
              : st.status === "error"
                ? st.error
                : (STEP_WORD[st.status] ?? "")}
          </span>
        </li>
      ))}
    </ol>
  );
}

export default function QueryPanel(p: Props) {
  const r = p.result;
  const [runMenu, setRunMenu] = useState(false);
  const [readingPlan, setReadingPlan] = useState(false);
  // A result that is itself a plan (a typed EXPLAIN), and nothing else.
  const planKind =
    r && !p.lastError && p.onAskPlan
      ? planResultKind(p.ranSql ?? "", r.columns)
      : null;
  const askPlan = async () => {
    if (!r || !planKind || !p.onAskPlan) return;
    setReadingPlan(true);
    try {
      const text = await readPlanResult(planKind, r);
      if (text.trim()) p.onAskPlan(text);
    } catch (e) {
      p.onToast(
        `Could not read the plan: ${e instanceof Error ? e.message : String(e)}`,
      );
    } finally {
      setReadingPlan(false);
    }
  };
  // "CREATE INDEX completed" for a statement without rows that writes none:
  // "0 row(s) affected" said nothing about what had happened.
  const done = r ? completedText(r, p.ranSql) : null;
  const meta = p.lastError
    ? "error"
    : r
      ? r.dryRun
        ? `${dryRunLabel(r)} · ${r.elapsedMs} ms`
        : done
          ? `${done} · ${r.elapsedMs} ms`
          : r.columns.length === 0
            ? `${r.rowsAffected ?? 0} rows affected · ${r.elapsedMs} ms`
            : r.totalKnown === false
              ? `${rowCountNote(r.storedRows, r)} · ${r.elapsedMs} ms · streamed`
              : r.truncated
                ? `${r.storedRows.toLocaleString()} of ${r.totalRows.toLocaleString()} rows · ${r.elapsedMs} ms · streamed`
                : `${r.totalRows.toLocaleString()} rows · ${r.elapsedMs} ms · streamed`
      : "—";

  const tabs: [ResultTab, string][] = [
    ["results", "Results"],
    ["chart", "Chart"],
    ["messages", "Messages"],
    ["history", "History"],
  ];

  return (
    // The panel the editor tab strip controls. A box rather than a fragment so
    // it can carry the role; it lays out exactly as .main-col did.
    <div
      className="query-tabpanel"
      role="tabpanel"
      id={QUERY_PANEL_ID}
      aria-labelledby={p.tabId}
    >
      {/* Two islands: the editor (toolbar and text) and the results. Plain
          boxes for the panel look; the splitter between them is the gap. */}
      <div className="editor-island">
        <div className="toolbar">
          <button
            className="btn primary"
            onClick={p.onRun}
            disabled={!p.connected || p.running}
          >
            {p.running ? <span className="spin" /> : <PlayIcon />}{" "}
            {p.running ? "Running" : "Run"}{" "}
            <span className="kbd on-fill">{kbd("mod", "enter")}</span>
          </button>
          {p.onRunNoTimeout && (
            <div className="menu-wrap">
              <button
                className="btn"
                aria-label="More ways to run"
                title="More ways to run"
                aria-haspopup="menu"
                aria-expanded={runMenu}
                disabled={!p.connected || p.running}
                onClick={() => setRunMenu((v) => !v)}
              >
                <span aria-hidden>▾</span>
              </button>
              {runMenu && (
                <Menu
                  className="drop-menu left"
                  label="Run"
                  onClose={() => setRunMenu(false)}
                >
                  <button
                    role="menuitem"
                    onClick={() => {
                      setRunMenu(false);
                      p.onRunNoTimeout!();
                    }}
                  >
                    Run without timeout
                  </button>
                  {p.onRunScript && (
                    <button
                      role="menuitem"
                      onClick={() => {
                        setRunMenu(false);
                        p.onRunScript!();
                      }}
                    >
                      Run script <span>{kbd("mod", "shift", "enter")}</span>
                    </button>
                  )}
                </Menu>
              )}
            </div>
          )}
          {p.onRunScript && (
            <button
              className="btn"
              onClick={p.onRunScript}
              disabled={!p.connected || p.running}
              title={`Run every statement in order, one at a time; stops at the first error (${kbd("mod", "shift", "enter")})`}
            >
              Run script
            </button>
          )}
          {p.onDryRun && (
            <button
              className="btn"
              onClick={p.onDryRun}
              disabled={p.running}
              title="Run it and roll it back, to see what it would change"
            >
              Dry run
            </button>
          )}
          <button className="btn" onClick={p.onCancel} disabled={!p.running}>
            Cancel
          </button>
          <span className="sep" />
          {p.inTx ? (
            <>
              <span className="tx-chip">
                <span className="pulse" /> IN TRANSACTION
              </span>
              <button className="btn commit" onClick={p.onCommit}>
                Commit
              </button>
              <button className="btn rollback" onClick={p.onRollback}>
                Rollback
              </button>
            </>
          ) : (
            <button className="btn" onClick={p.onBegin} disabled={!p.connected}>
              Begin transaction
            </button>
          )}
          <div className="grow" />
          {/* Wrapped, not passed by reference: onClick would hand the click event
              to onExplain's first parameter. */}
          <button
            className="btn"
            onClick={() => p.onExplain()}
            disabled={!p.connected}
          >
            Explain
          </button>
          <button
            className="btn"
            onClick={p.onFormat}
            title={`Format SQL (${kbd("mod", "shift", "F")})`}
          >
            Format
          </button>
          <div className="menu-wrap">
            <button
              className="btn"
              onClick={p.onToggleExport}
              disabled={!r || r.columns.length === 0}
              aria-haspopup="menu"
              aria-expanded={p.exportMenu}
            >
              Export <span aria-hidden>▾</span>
            </button>
            {/* Nothing to export (a failed or empty run) means no menu, even
                if it was open when the result went away. */}
            {p.exportMenu && r && r.columns.length > 0 && (
              <Menu
                className="drop-menu"
                label="Export result"
                onClose={p.onToggleExport}
              >
                <MenuGroup id="export-save" label="Save result as">
                  <button role="menuitem" onClick={() => p.onExport("csv")}>
                    CSV <span>.csv</span>
                  </button>
                  <button role="menuitem" onClick={() => p.onExport("json")}>
                    JSON <span>.json</span>
                  </button>
                  <button role="menuitem" onClick={() => p.onExport("md")}>
                    Markdown <span>.md</span>
                  </button>
                </MenuGroup>
                <div className="divider" role="separator" />
                {/* A menuitemcheckbox, not a checkbox in a label: a menu may only
                    own menu items, and the arrows have to be able to land here.
                    The native box stays as the visual, hidden from the tree. */}
                <div
                  className="menu-check"
                  role="menuitemcheckbox"
                  aria-checked={p.csvSafe}
                  tabIndex={-1}
                  title="Prefixes cells starting with = + - @ so spreadsheets treat them as text, not formulas"
                  onClick={() => p.onCsvSafe(!p.csvSafe)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      p.onCsvSafe(!p.csvSafe);
                    }
                  }}
                >
                  <input
                    type="checkbox"
                    checked={p.csvSafe}
                    readOnly
                    tabIndex={-1}
                    aria-hidden
                  />
                  <span>Spreadsheet-safe CSV</span>
                </div>
                {p.onCopyResult && (
                  <>
                    <div className="divider" role="separator" />
                    <MenuGroup id="export-copy" label="Copy to clipboard">
                      <button
                        role="menuitem"
                        onClick={() => p.onCopyResult!("csv")}
                      >
                        CSV
                      </button>
                      <button
                        role="menuitem"
                        onClick={() => p.onCopyResult!("md")}
                      >
                        Markdown
                      </button>
                    </MenuGroup>
                  </>
                )}
              </Menu>
            )}
          </div>
        </div>

        <div className="editor-zone">
          <SqlEditor
            sql={p.sql}
            /* Editable whether or not a connection is up. Drafting a query,
               searching it (⌘F), commenting it (⌘/) and formatting it are all
               things you do *before* you connect — and disabling the editor made
               two of those, shipped in beta.6, unreachable in exactly the state
               where you would reach for them. Running is what needs a server, and
               the Run button and the "Not connected" note already say so. */
            disabled={false}
            height={p.editorH}
            onChange={p.onSqlChange}
            catalog={p.catalog}
            onPrefetchTables={p.onPrefetchTables}
            onPrefetchSchema={p.onPrefetchSchema}
            selectionRef={p.selectionRef}
            flash={p.flash}
          />
          {p.status && (
            <div className="run-status" style={{ color: p.status.color }}>
              <span>{p.status.icon}</span>
              <span>{p.status.text}</span>
            </div>
          )}
        </div>
      </div>

      <div
        className="splitter"
        onMouseDown={p.onSplitStart}
        title="Drag to resize"
      >
        <span />
      </div>

      <div className="results-island">
        <div className="rtabs">
          {/* Plan runs EXPLAIN and opens a modal: it is an action, not a view,
              so it sits beside the tablist rather than in it. */}
          <TabList
            className="rtab-list"
            label="Result views"
            idBase="results"
            tabs={tabs}
            active={p.resultTab}
            onSelect={p.onResultTab}
          />
          <button
            className="rtab"
            onClick={() => p.onExplain()}
            title="Run EXPLAIN and show the plan"
          >
            Plan
          </button>
          {p.editTarget && (
            <span
              className="edit-chip"
              title={`Rows map to ${p.editTarget.schema}.${p.editTarget.table} — double-click a cell to edit`}
            >
              editable
            </span>
          )}
          <div className="meta">
            {r && !p.lastError && (
              <span style={{ color: "var(--tn-success)" }}>✓</span>
            )}
            <span>{meta}</span>
          </div>
        </div>

        {/* `editReason` was declared, passed in by App, and never rendered — so
            the specific explanation analyzeEditability works to produce ("no
            primary key", "more than one table is referenced") was computed and
            thrown away, leaving cells that just silently refuse to edit. Only
            shown when there is a result to explain and nothing staged. */}
        {p.editReason &&
          r &&
          r.columns.length > 0 &&
          (p.edits?.length ?? 0) === 0 && (
            <div className="edit-bar readonly">
              <span className="muted">Read-only — {p.editReason}.</span>
            </div>
          )}

        {(p.edits?.length ?? 0) > 0 && (
          <div className="edit-bar">
            <span className="dot-pulse" />
            <span>
              <strong>{p.edits!.length}</strong> pending change
              {p.edits!.length === 1 ? "" : "s"}
            </span>
            <span className="sep-dot">·</span>
            <span className="muted">nothing is written until you apply</span>
            <div className="grow" />
            <button className="btn" onClick={p.onDiscardEdits}>
              Discard
            </button>
            <button className="btn primary" onClick={p.onReviewEdits}>
              Review &amp; apply
            </button>
          </div>
        )}

        <div
          className="results-zone"
          {...tabPanelProps("results", p.resultTab)}
        >
          {p.resultTab === "results" && (
            <>
              {/* Any finished run — rows, none, a write, a failure. */}
              {p.onAskResult && !p.running && (r || p.lastError) && (
                <ResultAsk
                  onAsk={() => {
                    const shape = resultShape(r, p.lastError);
                    if (shape) p.onAskResult!(shape);
                  }}
                />
              )}
              {p.lastError && <div className="error-box">{p.lastError}</div>}
              {p.lastError && p.onFix && isFixableError(p.lastError) && (
                <div className="error-acts">
                  <button className="btn primary xs" onClick={p.onFix}>
                    Fix with the assistant
                  </button>
                  <span className="muted">
                    Changes only the editor, and only when you apply it.
                  </span>
                </div>
              )}
              {!p.lastError && !r && !p.connected && (
                <div className="center-note">
                  <div className="big">Not connected</div>
                  <div>
                    Connect to a database to run queries — {kbd("mod", "K")} or
                    the connection menu.
                  </div>
                </div>
              )}
              {!p.lastError && !r && p.connected && (
                <div className="center-note">
                  Run the query ({kbd("mod", "enter")}) to see results
                </div>
              )}
              {!p.lastError && r?.dryRun && (
                <div className="dry-run-bar" role="status">
                  <div className="dry-run-head">
                    <strong>{dryRunLabel(r)}</strong>
                    <span className="muted">{dryRunRowsNote(r)}</span>
                    <div className="grow" />
                    {p.onRunForReal && (
                      <button
                        className="btn primary xs"
                        onClick={p.onRunForReal}
                        disabled={p.running}
                      >
                        Run for real
                      </button>
                    )}
                  </div>
                  <div className="muted">
                    {r.dryRun.scope === "savepoint"
                      ? "Rolled back to a savepoint inside your open transaction; your earlier work in it is untouched. "
                      : ""}
                    {DRY_RUN_CAVEAT}
                  </div>
                </div>
              )}
              {!p.lastError && r && done && (
                <div className="center-note">
                  <div className="big">
                    <span style={{ color: "var(--tn-success)" }}>✓</span> {done}{" "}
                    in {r.elapsedMs} ms
                  </div>
                </div>
              )}
              {!p.lastError &&
                r &&
                r.columns.length === 0 &&
                !r.dryRun &&
                !done && (
                  <div className="center-note">
                    <div className="big">
                      {r.rowsAffected ?? 0} row(s) affected
                    </div>
                    <div>{r.elapsedMs} ms</div>
                  </div>
                )}
              {!p.lastError &&
                r &&
                r.columns.length > 0 &&
                r.totalRows === 0 && (
                  <div className="center-note">
                    <div className="big">0 rows</div>
                    <div>The query ran fine but matched no rows.</div>
                  </div>
                )}
              {!p.lastError && r && r.columns.length > 0 && r.totalRows > 0 && (
                <>
                  {planKind && (
                    <PlanAsk
                      onAsk={() => void askPlan()}
                      disabled={readingPlan}
                    />
                  )}
                  {r.truncated && (
                    <div className="trunc-note">
                      showing first {r.storedRows.toLocaleString()} of{" "}
                      {totalRowsText(r)} rows
                      {r.totalKnown === false && ` ${STOPPED_AT_LIMIT}`}
                    </div>
                  )}
                  {r.spillFailed && (
                    <div className="trunc-note" role="note">
                      The disk could not hold the rest of this result, so only
                      the rows above were kept. Free disk space and run it
                      again for the full result.
                    </div>
                  )}
                  {(r.cellsTruncated ?? 0) > 0 && (
                    <div className="trunc-note" role="note">
                      {r.cellsTruncated!.toLocaleString()}{" "}
                      {r.cellsTruncated === 1 ? "value was" : "values were"} too
                      large to show whole and{" "}
                      {r.cellsTruncated === 1 ? "is" : "are"} cut. This result
                      can&apos;t be edited, exported or copied: select narrower
                      values to do that.
                    </div>
                  )}
                  <Grid
                    columns={r.columns}
                    storedRows={r.storedRows}
                    epoch={p.queryEpoch}
                    onInspect={p.onInspect}
                    onCopyable={p.onCopyable}
                    onToast={p.onToast}
                    onVisible={p.onVisibleRows}
                    target={p.editTarget}
                    edits={p.edits}
                    onStage={p.onStageEdit}
                    truncated={r.truncated}
                    engine={p.catalog?.engine ?? p.editTarget?.engine}
                    csvSafe={p.csvSafe}
                  />
                </>
              )}
            </>
          )}
          {p.resultTab === "messages" && (
            <div className="msg-pane">
              {p.script && <ScriptMessages report={p.script} />}
              {!p.script && !r && !p.lastError && <div>no messages yet</div>}
              {p.lastError && (
                <div style={{ color: "var(--tn-danger)" }}>✕ {p.lastError}</div>
              )}
              {r && (
                <>
                  <div style={{ color: "var(--tn-success)" }}>✓ {meta}</div>
                  {r.truncated && (
                    <div>
                      first {r.storedRows.toLocaleString()} rows kept in memory
                      for scrolling
                    </div>
                  )}
                  <div>
                    columns:{" "}
                    {r.columns.map((c) => `${c.name} ${c.dbType}`).join(", ") ||
                      "—"}
                  </div>
                </>
              )}
            </div>
          )}
          {p.resultTab === "chart" && (
            <div className="chart-pane">
              {!p.chart && (
                <div className="center-note" style={{ padding: 40 }}>
                  Chart needs a result with one text column and one numeric
                  column.
                </div>
              )}
              {p.chart && (
                <>
                  <div className="chart-title">{p.chart.title}</div>
                  <div className="chart-sub">{p.chart.sub}</div>
                  <div
                    style={{ display: "flex", flexDirection: "column", gap: 8 }}
                  >
                    {p.chart.data.map((d, i) => {
                      const max = Math.max(...p.chart!.data.map((x) => x.v), 1);
                      return (
                        <div key={i} className="chart-row">
                          <div className="lbl">{d.label}</div>
                          <div className="track">
                            <div
                              className="fill"
                              style={{ width: `${(d.v / max) * 100}%` }}
                            />
                          </div>
                          <div className="val">
                            {d.v.toLocaleString(undefined, {
                              maximumFractionDigits: 2,
                            })}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                </>
              )}
            </div>
          )}
          {p.resultTab === "history" && <HistoryPanel {...p.history} />}
        </div>
      </div>
    </div>
  );
}
