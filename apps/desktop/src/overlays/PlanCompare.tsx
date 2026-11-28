import { Fragment, useMemo, useState } from "react";
import { PlanNodeCard } from "./PlanView";
import {
  comparePlanDocs,
  describeChange,
  readPlanDoc,
  sameSql,
  type Change,
  type ChangeKind,
  type CompareRow,
  type NodePair,
  type RowStatus,
} from "../lib/plan-compare";
import type { PlanEntry } from "../lib/plan-history";

/**
 * Two plans side by side: the headline numbers, the biggest improvement and
 * regression, and both trees with the matching nodes on the same row.
 *
 * Everything is computed here from plans already in memory. Nothing is run
 * and nothing is sent.
 */

type Props = {
  before: PlanEntry;
  after: PlanEntry;
  onSwap: () => void;
};

const STATUS_LABEL: Record<RowStatus, string> = {
  matched: "same node",
  replaced: "replaced",
  moved: "moved",
  "before-only": "only before",
  "after-only": "only after",
};

const STATUS_HINT: Record<RowStatus, string> = {
  matched: "The same node type on the same relation or index, at the same place in both trees",
  replaced: "A different node doing this step — for example a Seq Scan that became an Index Scan",
  moved: "The same node, found at a different place in the other tree — a reordered join",
  "before-only": "Only in the before plan",
  "after-only": "Only in the after plan",
};

const minus = "−";

export function fmtNum(v: number, unit: string): string {
  if (unit === "ms") return `${v.toFixed(Math.abs(v) < 10 ? 2 : 1)} ms`;
  const n = Number.isInteger(v) ? v.toLocaleString() : v.toLocaleString(undefined, { maximumFractionDigits: 2 });
  return unit ? `${n} ${unit}` : n;
}

export function fmtDiff(v: number | null, unit: string): string {
  if (v === null) return "—";
  if (v === 0) return "0";
  return `${v > 0 ? "+" : minus}${fmtNum(Math.abs(v), unit)}`;
}

/** Green for a fall in a lower-is-better number, red for a rise. */
const tone = (c: Change, better: "lower" | "neutral"): "good" | "bad" | "" => {
  if (better === "neutral" || c.diff === null || c.diff === 0 || c.ratio === 1) return "";
  const factor = c.ratio === null ? Infinity : c.ratio >= 1 ? c.ratio : 1 / c.ratio;
  if (factor < 1.05) return "";
  return c.diff < 0 ? "good" : "bad";
};

const entryLabel = (e: PlanEntry) => `${e.title} · ${new Date(e.at).toLocaleTimeString()}`;

export default function PlanCompare(p: Props) {
  const docs = useMemo(() => {
    const a = readPlanDoc(p.before.raw);
    const b = readPlanDoc(p.after.raw);
    return a && b ? { a: a.doc, b: b.doc } : null;
  }, [p.before.raw, p.after.raw]);
  const cmp = useMemo(() => (docs ? comparePlanDocs(docs.a, docs.b) : null), [docs]);
  const [open, setOpen] = useState<NodePair | null>(null);

  if (!cmp) {
    return (
      <div className="ex-issue error" role="alert">
        One of these plans could not be read as a PostgreSQL plan, so there is nothing to compare.
      </div>
    );
  }

  const same = sameSql(p.before.sql, p.after.sql);
  const showPair = (pair: NodePair) => {
    setOpen(pair);
    // Bring the row into view; the details are under it.
    requestAnimationFrame(() =>
      document.getElementById(`cmp-row-${pair.before.index}-${pair.after.index}`)?.scrollIntoView?.({ block: "nearest" }),
    );
  };

  return (
    <div className="cmp">
      <div className="cmp-sides">
        <div className="cmp-side">
          <span className="cmp-tag before">BEFORE</span>
          <span className="cmp-name">{entryLabel(p.before)}</span>
          <span className="cmp-src">{p.before.source === "pasted" ? "pasted" : (p.before.label ?? "run")}</span>
        </div>
        <button className="btn xs" onClick={p.onSwap} aria-label="Swap before and after" title="Swap before and after">
          ⇄
        </button>
        <div className="cmp-side">
          <span className="cmp-tag after">AFTER</span>
          <span className="cmp-name">{entryLabel(p.after)}</span>
          <span className="cmp-src">{p.after.source === "pasted" ? "pasted" : (p.after.label ?? "run")}</span>
        </div>
      </div>

      {same === false && (
        <div className="ex-issue warn" role="status">
          <strong>Different SQL.</strong> These plans are for different statements. They are compared anyway — a
          rewrite is a fair comparison — but a node that differs may be the query, not the planner.
        </div>
      )}
      {same === null && (
        <div className="ex-issue stale" role="status">
          A pasted plan carries no SQL, so whether both plans are for the same statement cannot be checked.
        </div>
      )}
      {cmp.mode === "estimate" && (
        <div className="ex-issue stale" role="status">
          {cmp.mixedAnalyze
            ? "Only one of these plans ran with ANALYZE, so only the planner's estimates are compared."
            : "Neither plan ran with ANALYZE: these are the planner's estimates, not measurements."}
        </div>
      )}

      <div className="cmp-body">
        <div className="sect-label" style={{ marginTop: 0 }}>
          Headline
        </div>
        <div className="cmp-head-grid" role="list" aria-label="Headline numbers">
          {cmp.headline.map((h) => (
            <div key={h.key} role="listitem" className={`cmp-cell ${tone(h.change, h.better)}`}>
              <span className="cmp-k">
                {h.label}
                {h.estimate && <span className="cmp-est"> · estimate</span>}
              </span>
              <span className="cmp-v mono">
                {fmtNum(h.change.before as number, h.unit)} → {fmtNum(h.change.after as number, h.unit)}
              </span>
              <span className="cmp-d mono">
                {fmtDiff(h.change.diff, h.unit)} · <b>{h.text}</b>
              </span>
            </div>
          ))}
          {cmp.headline.length === 0 && <div className="note muted">No number is present in both plans.</div>}
        </div>
        {cmp.headline.some((h) => h.key === "rows" && h.change.diff !== 0) && (
          <div className="note muted cmp-rows-note">
            The top node returns a different number of rows, so the two queries may not return the same result.
          </div>
        )}

        <div className="cmp-highlights">
          <Highlight label="Biggest improvement" pair={cmp.best} estimate={cmp.mode === "estimate"} cls="good" onShow={showPair} />
          <Highlight label="Biggest regression" pair={cmp.worst} estimate={cmp.mode === "estimate"} cls="bad" onShow={showPair} />
        </div>

        <div className="sect-label">
          Node by node
          <span className="cmp-counts">
            {" "}
            · {cmp.counts.matched} same · {cmp.counts.replaced} replaced · {cmp.counts.moved} moved ·{" "}
            {cmp.counts["before-only"]} only before · {cmp.counts["after-only"]} only after
          </span>
        </div>
        <div className="cmp-tree" role="table" aria-label="Plans side by side">
          <div className="cmp-tr cmp-th" role="row">
            <span role="columnheader">Before</span>
            <span role="columnheader">Change</span>
            <span role="columnheader">After</span>
          </div>
          {cmp.rows.map((r, i) => {
            const pair = r.pair;
            const isOpen = !!pair && open === pair;
            const id = pair ? `cmp-row-${pair.before.index}-${pair.after.index}` : undefined;
            // A pair found elsewhere in the tree (moved, or replaced from
            // another place) is drawn twice, once where each node sits; its
            // before row carries the id and the details.
            const split = !!pair && !(r.before && r.after);
            const rowId = split && !r.before ? undefined : id;
            return (
              <Fragment key={i}>
                <div className={`cmp-tr cmp-${r.status}`} role="row" id={rowId}>
                  <div role="cell" className="cmp-td">
                    {r.before && <SideCard row={r} side="before" />}
                  </div>
                  <div role="cell" className="cmp-td cmp-mid">
                    <span className={`cmp-badge cmp-${r.status}`} title={STATUS_HINT[r.status]}>
                      {STATUS_LABEL[r.status]}
                    </span>
                    {r.ambiguous && (
                      <span
                        className="pdiff-amb"
                        title="Several siblings look identical here, so which one this matches is a guess — treat the delta with suspicion."
                      >
                        ambiguous
                      </span>
                    )}
                    {pair && (
                      <button
                        className="cmp-delta"
                        aria-expanded={isOpen}
                        aria-label={`Details for ${pair.before.node.title}`}
                        onClick={() => setOpen(isOpen ? null : pair)}
                      >
                        <PrimaryDelta pair={pair} estimate={cmp.mode === "estimate"} />
                      </button>
                    )}
                  </div>
                  <div role="cell" className="cmp-td">
                    {r.after && <SideCard row={r} side="after" />}
                  </div>
                </div>
                {isOpen && (!split || r.before) && (
                  <div className="cmp-tr cmp-detail-row" role="row">
                    <div role="cell" className="cmp-detail">
                      <DeltaTable pair={pair} />
                    </div>
                  </div>
                )}
              </Fragment>
            );
          })}
        </div>
        <div className="note muted" style={{ marginTop: 8 }}>
          Nodes are paired by place in the tree and by node type plus relation or index. Times are as PostgreSQL
          reports them (per loop, inclusive); self time is the analyzer&apos;s, with children, loops and workers
          taken out.
        </div>
      </div>
    </div>
  );
}

function SideCard({ row, side }: { row: CompareRow; side: "before" | "after" }) {
  const n = side === "before" ? row.before! : row.after!;
  const marked = row.status === "replaced" || row.status === "before-only" || row.status === "after-only";
  return (
    <PlanNodeCard
      n={n.node}
      indentStep={12}
      className={marked ? `cmp-mark cmp-mark-${row.status}` : ""}
    />
  );
}

/** The one number a row is summarised by: self time with ANALYZE, else cost. */
function PrimaryDelta({ pair, estimate }: { pair: NodePair; estimate: boolean }) {
  const self = pair.delta.selfMs;
  const [c, unit, kind]: [Change, string, ChangeKind] =
    !estimate && self.diff !== null ? [self, "ms", "time"] : [pair.delta.cost, "", "cost"];
  if (c.diff === null) return <span className="muted">details</span>;
  return (
    <span className={`cmp-pd ${tone(c, "lower")}`}>
      <span className="mono">{fmtDiff(c.diff, unit)}</span>
      <span>{describeChange(c, kind)}</span>
    </span>
  );
}

function Highlight(p: {
  label: string;
  pair: NodePair | null;
  estimate: boolean;
  cls: "good" | "bad";
  onShow: (p: NodePair) => void;
}) {
  if (!p.pair) {
    return (
      <div className="cmp-hl">
        <span className="cmp-k">{p.label}</span>
        <span className="muted">None worth naming</span>
      </div>
    );
  }
  const pair = p.pair;
  const title =
    pair.before.node.title === pair.after.node.title
      ? pair.before.node.title
      : `${pair.before.node.title} → ${pair.after.node.title}`;
  return (
    <div className={`cmp-hl ${p.cls}`}>
      <span className="cmp-k">
        {p.label}
        {p.estimate && <span className="cmp-est"> · by estimated cost</span>}
      </span>
      <span className="cmp-hl-name">{title}</span>
      <span className="cmp-hl-row">
        <PrimaryDelta pair={pair} estimate={p.estimate} />
        <button className="btn xs" onClick={() => p.onShow(pair)}>
          Show
        </button>
      </span>
    </div>
  );
}

function DeltaTable({ pair }: { pair: NodePair }) {
  const d = pair.delta;
  // Rows and loops are told, not judged: fewer of either is not better in
  // itself, while less time, fewer blocks and lower cost are.
  const lines: [string, Change, string, ChangeKind, "lower" | "neutral"][] = [
    ["Actual time (inclusive, per loop)", d.totalMs, "ms", "time", "lower"],
    ["Self time (exclusive)", d.selfMs, "ms", "time", "lower"],
    [d.rowsEstimated ? "Rows (estimated)" : "Rows", d.rows, "", "count", "neutral"],
    ["Loops", d.loops, "", "count", "neutral"],
    ["Shared buffers hit", d.hit, "", "count", "lower"],
    ["Shared buffers read", d.read, "", "count", "lower"],
    ["Total cost (estimate)", d.cost, "", "cost", "lower"],
  ];
  const shown = lines.filter(([, c]) => c.before !== null || c.after !== null);
  return (
    <table className="cmp-dt">
      <caption>
        {pair.before.node.title}
        {pair.after.node.title !== pair.before.node.title && ` → ${pair.after.node.title}`}
      </caption>
      <thead>
        <tr>
          <th scope="col">Metric</th>
          <th scope="col">Before</th>
          <th scope="col">After</th>
          <th scope="col">Difference</th>
          <th scope="col">Change</th>
        </tr>
      </thead>
      <tbody>
        {shown.map(([label, c, unit, kind, better]) => (
          <tr key={label}>
            <th scope="row">{label}</th>
            <td className="mono">{c.before === null ? "—" : fmtNum(c.before, unit)}</td>
            <td className="mono">{c.after === null ? "—" : fmtNum(c.after, unit)}</td>
            <td className="mono">{fmtDiff(c.diff, unit)}</td>
            <td className={tone(c, better)}>
              {describeChange(c, kind)}
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
