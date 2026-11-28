/**
 * Compare a *before* and an *after* plan of the same query — what an index or
 * a rewrite changed.
 *
 * Nothing here parses a plan. Both sides arrive as the FORMAT JSON shape (a
 * pasted text plan is read by `parseTextPlan` first), and each node's numbers
 * come from the analyzer in `explain.ts`, so a node's self-time here is the
 * same self-time the Explain view shows. What this file adds is the pairing of
 * one tree's nodes with the other's, and the arithmetic on the pairs.
 *
 * Local only: no invoke, no network.
 */

import { formatRatio, parsePlan, type ParsedPlan, type ParsedPlanNode, type RawPlan } from "./explain";
import { detectPlanFormat, parseTextPlan } from "./explain-text";

/** One plan document: the object FORMAT JSON wraps in an array. */
export type PlanDoc = Record<string, unknown> & { Plan: RawPlan };

/** Read a plan from the text it was pasted or stored as, in either format.
 *  Null when it is not a plan the analyzer can walk. */
export function readPlanDoc(input: string): { doc: PlanDoc; format: "json" | "text" } | null {
  const format = detectPlanFormat(input);
  if (!format) return null;
  try {
    const parsed: unknown = format === "json" ? JSON.parse(input.trim()) : parseTextPlan(input);
    const first: unknown = Array.isArray(parsed) ? parsed[0] : parsed;
    if (!first || typeof first !== "object") return null;
    const plan = (first as Record<string, unknown>)["Plan"];
    if (!plan || typeof plan !== "object") return null;
    return { doc: first as PlanDoc, format };
  } catch {
    return null;
  }
}

// ── one side ────────────────────────────────────────────────────────────────

export type SideNode = {
  /** Pre-order position; also the index into the analyzer's `nodes`. */
  index: number;
  depth: number;
  type: string;
  relation: string | null;
  indexName: string | null;
  /** What identifies the node for pairing: type plus relation or index. */
  key: string;
  /** The analyzer's reading of this node: title, timings, flags. */
  node: ParsedPlanNode;
  /** Total Cost, inclusive, as the server reports it. */
  cost: number | null;
  /** Cost minus the children's: the estimate's version of self-time. */
  selfCost: number | null;
  /** Shared buffers, cumulative as PostgreSQL reports them. */
  hit: number | null;
  read: number | null;
  children: SideNode[];
};

type Side = { doc: PlanDoc; plan: ParsedPlan; root: SideNode; all: SideNode[] };

const num = (n: Record<string, unknown>, k: string): number | null => (typeof n[k] === "number" ? n[k] : null);
const str = (n: Record<string, unknown>, k: string): string | null => (typeof n[k] === "string" ? n[k] : null);
const kids = (n: RawPlan): RawPlan[] => (Array.isArray(n.Plans) ? n.Plans : []);

function buildSide(doc: PlanDoc): Side {
  const plan = parsePlan(doc);
  const all: SideNode[] = [];
  // Same walk order as `parsePlan` (node, then children in order), so the
  // n-th raw node is the analyzer's n-th node.
  const walk = (raw: RawPlan, depth: number): SideNode => {
    const index = all.length;
    const type = str(raw, "Node Type") ?? "node";
    const relation = str(raw, "Relation Name") ?? str(raw, "CTE Name") ?? str(raw, "Function Name");
    const indexName = str(raw, "Index Name");
    const cost = num(raw, "Total Cost");
    const side: SideNode = {
      index,
      depth,
      type,
      relation,
      indexName,
      key: [type, relation ?? "", indexName ?? ""].join("|"),
      node: plan.nodes[index],
      cost,
      selfCost: null,
      hit: num(raw, "Shared Hit Blocks"),
      read: num(raw, "Shared Read Blocks"),
      children: [],
    };
    all.push(side);
    side.children = kids(raw).map((c) => walk(c, depth + 1));
    if (cost !== null) {
      const childCost = side.children.reduce((s, c) => s + (c.cost ?? 0), 0);
      side.selfCost = Math.max(0, cost - childCost);
    }
    return side;
  };
  const root = walk(doc.Plan, 0);
  return { doc, plan, root, all };
}

// ── numbers ─────────────────────────────────────────────────────────────────

/** A number on both sides and how it moved. `diff` is after − before; `ratio`
 *  is after ÷ before. Both null when either side lacks the field — a missing
 *  number is not a zero. */
export type Change = {
  before: number | null;
  after: number | null;
  diff: number | null;
  ratio: number | null;
};

export function change(before: number | null, after: number | null): Change {
  if (before === null || after === null) return { before, after, diff: null, ratio: null };
  const diff = after - before;
  // 0 → 0 is no change; 0 → n or n → 0 has no finite ratio, only a difference.
  const ratio = before === 0 && after === 0 ? 1 : before === 0 || after === 0 ? null : after / before;
  return { before, after, diff, ratio };
}

export type ChangeKind = "time" | "count" | "cost";

/** "3.4× faster", "2× more", "no change". Within 5% reads as about the same:
 *  "1×" next to a real difference would only confuse. */
export function describeChange(c: Change, kind: ChangeKind): string {
  if (c.diff === null || c.before === null || c.after === null) return "—";
  if (c.diff === 0) return "no change";
  const [down, up] = kind === "time" ? ["faster", "slower"] : kind === "cost" ? ["cheaper", "costlier"] : ["fewer", "more"];
  if (c.before === 0) return kind === "time" ? "up from 0" : `${up}, from 0`;
  if (c.after === 0) return kind === "time" ? "down to 0" : `${down}, down to 0`;
  const r = c.ratio as number;
  const factor = r >= 1 ? r : 1 / r;
  if (factor < 1.05) return "about the same";
  return `${formatRatio(factor)} ${r < 1 ? down : up}`;
}

// ── pairing ─────────────────────────────────────────────────────────────────

/** How a row's two sides relate.
 *  - matched: same type and relation/index at the same place in the tree
 *  - replaced: same place, different node (a Seq Scan that became an Index Scan)
 *  - moved: the same node found elsewhere in the other tree (a join reordered)
 *  - before-only / after-only: no counterpart */
export type RowStatus = "matched" | "replaced" | "moved" | "before-only" | "after-only";

export type NodeDelta = {
  /** Actual Total Time, per loop and inclusive, as PostgreSQL reports it. */
  totalMs: Change;
  /** Self-time from the analyzer: exclusive, loops and workers accounted for. */
  selfMs: Change;
  rows: Change;
  /** True when `rows` compares estimates because one side had no ANALYZE. */
  rowsEstimated: boolean;
  loops: Change;
  hit: Change;
  read: Change;
  cost: Change;
};

export type NodePair = {
  before: SideNode;
  after: SideNode;
  status: "matched" | "replaced" | "moved";
  /** Several same-looking siblings, so position decided the pairing. */
  ambiguous: boolean;
  delta: NodeDelta;
};

export type CompareRow = {
  depth: number;
  status: RowStatus;
  before: SideNode | null;
  after: SideNode | null;
  /** The pairing this row shows, when it has one. A moved node shows as two
   *  rows (one on each side, where it sits) sharing a pair. */
  pair: NodePair | null;
  ambiguous: boolean;
};

function nodeDelta(a: SideNode, b: SideNode): NodeDelta {
  const ra = a.node.rowsActual;
  const rb = b.node.rowsActual;
  const useActual = ra !== null && rb !== null;
  return {
    totalMs: change(a.node.ms, b.node.ms),
    selfMs: change(a.node.selfMs, b.node.selfMs),
    rows: useActual ? change(ra, rb) : change(a.node.rowsEst, b.node.rowsEst),
    rowsEstimated: !useActual,
    loops: change(a.node.loops, b.node.loops),
    hit: change(a.hit, b.hit),
    read: change(a.read, b.read),
    cost: change(a.cost, b.cost),
  };
}

/** Longest common subsequence of two key lists: the pairs (i, j) that keep
 *  both orders. Sibling lists are short, so the quadratic table is fine. */
function lcs(a: string[], b: string[]): [number, number][] {
  const t = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i--)
    for (let j = b.length - 1; j >= 0; j--)
      t[i][j] = a[i] === b[j] ? t[i + 1][j + 1] + 1 : Math.max(t[i + 1][j], t[i][j + 1]);
  const out: [number, number][] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    if (a[i] === b[j]) {
      out.push([i, j]);
      i++;
      j++;
    } else if (t[i + 1][j] >= t[i][j + 1]) i++;
    else j++;
  }
  return out;
}

/**
 * Pair two trees, top down.
 *
 * At each level the children are paired in three passes:
 * 1. Same key, in order (an LCS, so tree position is kept): matched.
 * 2. In the gaps between those, a node and one on the same relation:
 *    replaced — the Seq Scan on orders that became an Index Scan on orders.
 * 3. A gap with one node on each side, neither of which reads a relation the
 *    other tree has elsewhere: replaced by position (a Sort that became an
 *    Incremental Sort). The relation check is what keeps a reordered join from
 *    being "replaced" scan by scan; those are left for the moved pass.
 *
 * Whatever is left is on one side only. Then, across the whole tree, a
 * one-sided node whose key appears exactly once on each side is paired as
 * moved — the same scan, now under a different join — and after that, one
 * whose relation does, as replaced from elsewhere. Those pairs keep their own
 * rows, one per side, where each node actually sits.
 */
export function pairTrees(before: SideNode, after: SideNode, afterRelations: Set<string>, beforeRelations: Set<string>) {
  const rows: CompareRow[] = [];
  const pairs: NodePair[] = [];

  const oneSided = (n: SideNode, depth: number, side: "before" | "after") => {
    rows.push({
      depth,
      status: side === "before" ? "before-only" : "after-only",
      before: side === "before" ? n : null,
      after: side === "after" ? n : null,
      pair: null,
      ambiguous: false,
    });
    for (const c of n.children) oneSided(c, depth + 1, side);
  };

  const paired = (a: SideNode, b: SideNode, depth: number, status: "matched" | "replaced", ambiguous: boolean) => {
    const pair: NodePair = { before: a, after: b, status, ambiguous, delta: nodeDelta(a, b) };
    pairs.push(pair);
    rows.push({ depth, status, before: a, after: b, pair, ambiguous });
    level(a.children, b.children, depth + 1, ambiguous);
  };

  const gap = (ga: SideNode[], gb: SideNode[], depth: number, ambiguous: boolean) => {
    const partner = new Map<SideNode, SideNode>();
    const claimed = new Set<SideNode>();
    // Pass 2: same relation, different node.
    for (const x of ga) {
      if (!x.relation) continue;
      const y = gb.find((n) => !claimed.has(n) && n.relation === x.relation);
      if (y) {
        partner.set(x, y);
        claimed.add(y);
      }
    }
    // Pass 3: one left over on each side, by position.
    const restA = ga.filter((n) => !partner.has(n));
    const restB = gb.filter((n) => !claimed.has(n));
    if (restA.length === 1 && restB.length === 1) {
      const [x, y] = [restA[0], restB[0]];
      const elsewhere = (x.relation && afterRelations.has(x.relation)) || (y.relation && beforeRelations.has(y.relation));
      if (!elsewhere) {
        partner.set(x, y);
        claimed.add(y);
      }
    }
    for (const x of ga) {
      const y = partner.get(x);
      if (y) paired(x, y, depth, "replaced", ambiguous);
      else oneSided(x, depth, "before");
    }
    for (const y of gb) if (!claimed.has(y)) oneSided(y, depth, "after");
  };

  const level = (a: SideNode[], b: SideNode[], depth: number, ambiguous: boolean) => {
    const anchors = lcs(
      a.map((n) => n.key),
      b.map((n) => n.key),
    );
    let pi = 0;
    let pj = 0;
    for (const [i, j] of anchors) {
      gap(a.slice(pi, i), b.slice(pj, j), depth, ambiguous);
      const key = a[i].key;
      // Two siblings that look alike: which is "the same node" was decided by
      // order, which is a guess. Said, not hidden.
      const twins = a.filter((n) => n.key === key).length > 1 || b.filter((n) => n.key === key).length > 1;
      paired(a[i], b[j], depth, "matched", ambiguous || twins);
      pi = i + 1;
      pj = j + 1;
    }
    gap(a.slice(pi), b.slice(pj), depth, ambiguous);
  };

  level([before], [after], 0, false);

  // Moved: a node on one side only, whose twin is on the other side only.
  const lone = (status: RowStatus) => rows.filter((r) => r.status === status);
  const byKey = (rs: CompareRow[], pick: (r: CompareRow) => SideNode) => {
    const m = new Map<string, CompareRow[]>();
    for (const r of rs) {
      const n = pick(r);
      // Only nodes that name a relation or index: two lone Hash nodes say
      // nothing about being the same step.
      if (!n.relation && !n.indexName) continue;
      m.set(n.key, [...(m.get(n.key) ?? []), r]);
    }
    return m;
  };
  const link = (l: CompareRow, r: CompareRow, status: "moved" | "replaced") => {
    const pair: NodePair = { before: l.before!, after: r.after!, status, ambiguous: false, delta: nodeDelta(l.before!, r.after!) };
    pairs.push(pair);
    l.status = status;
    r.status = status;
    l.pair = pair;
    r.pair = pair;
  };
  const left = byKey(lone("before-only"), (r) => r.before!);
  const right = byKey(lone("after-only"), (r) => r.after!);
  for (const [key, ls] of left) {
    const rs = right.get(key);
    if (ls.length === 1 && rs?.length === 1) link(ls[0], rs[0], "moved");
  }

  // Then the same relation under a different node, at different places: a
  // Seq Scan under a Sort that became the Index Scan the Sort is no longer
  // needed above. Only when the relation is read once on each side, so there
  // is no choosing between candidates.
  const byRel = (rs: CompareRow[], pick: (r: CompareRow) => SideNode) => {
    const m = new Map<string, CompareRow[]>();
    for (const r of rs) {
      const rel = pick(r).relation;
      if (rel) m.set(rel, [...(m.get(rel) ?? []), r]);
    }
    return m;
  };
  const relLeft = byRel(lone("before-only"), (r) => r.before!);
  const relRight = byRel(lone("after-only"), (r) => r.after!);
  for (const [rel, ls] of relLeft) {
    const rs = relRight.get(rel);
    if (ls.length === 1 && rs?.length === 1) link(ls[0], rs[0], "replaced");
  }

  return { rows, pairs };
}

// ── the comparison ──────────────────────────────────────────────────────────

export type HeadlineKey = "execution" | "planning" | "hit" | "read" | "rows" | "cost";

export type Headline = {
  key: HeadlineKey;
  label: string;
  unit: "ms" | "blocks" | "rows" | "";
  /** Cost and estimated rows: the planner's guess, not a measurement. */
  estimate: boolean;
  change: Change;
  /** "3.4× faster" */
  text: string;
  /** Lower is better for every headline but rows, where a change means the
   *  two queries may not return the same result. */
  better: "lower" | "neutral";
};

export type PlanComparison = {
  rows: CompareRow[];
  pairs: NodePair[];
  headline: Headline[];
  /** "actual" when both plans ran with ANALYZE; otherwise only estimates are
   *  compared, and the view says so. */
  mode: "actual" | "estimate";
  /** One side ran with ANALYZE and the other did not. */
  mixedAnalyze: boolean;
  /** The paired node whose self-time (self-cost without ANALYZE) fell most,
   *  and the one whose rose most. Null below the noise floor. */
  best: NodePair | null;
  worst: NodePair | null;
  counts: Record<RowStatus, number>;
};

/** Below these a node's change is noise: flagging it as "the biggest
 *  improvement" trains people to ignore the flag. */
const MIN_MS = 0.1;
const MIN_COST_SHARE = 0.01;
const MIN_REL = 0.1;

const relations = (s: Side) =>
  new Set(s.all.map((n) => n.relation).filter((r): r is string => r !== null));

const analyzed = (s: Side) => num(s.doc.Plan, "Actual Total Time") !== null || num(s.doc, "Execution Time") !== null;

export function comparePlanDocs(beforeDoc: PlanDoc, afterDoc: PlanDoc): PlanComparison {
  const a = buildSide(beforeDoc);
  const b = buildSide(afterDoc);
  const { rows, pairs } = pairTrees(a.root, b.root, relations(b), relations(a));

  const both = analyzed(a) && analyzed(b);
  const mode = both ? "actual" : "estimate";
  const headline: Headline[] = [];
  const add = (
    key: HeadlineKey,
    label: string,
    unit: Headline["unit"],
    estimate: boolean,
    kind: ChangeKind,
    c: Change,
    better: Headline["better"] = "lower",
  ) => {
    // Only what both plans carry: a number on one side is not a comparison.
    if (c.before === null || c.after === null) return;
    headline.push({ key, label, unit, estimate, change: c, text: describeChange(c, kind), better });
  };

  const ra = a.doc.Plan;
  const rb = b.doc.Plan;
  if (both) {
    add("execution", "Execution time", "ms", false, "time", change(num(a.doc, "Execution Time"), num(b.doc, "Execution Time")));
    add("planning", "Planning time", "ms", false, "time", change(num(a.doc, "Planning Time"), num(b.doc, "Planning Time")));
    add("hit", "Shared buffers hit", "blocks", false, "count", change(num(ra, "Shared Hit Blocks"), num(rb, "Shared Hit Blocks")));
    add("read", "Shared buffers read", "blocks", false, "count", change(num(ra, "Shared Read Blocks"), num(rb, "Shared Read Blocks")));
    add("rows", "Rows (top node)", "rows", false, "count", change(num(ra, "Actual Rows"), num(rb, "Actual Rows")), "neutral");
  } else {
    add("cost", "Estimated cost", "", true, "cost", change(num(ra, "Total Cost"), num(rb, "Total Cost")));
    add("rows", "Estimated rows (top node)", "rows", true, "count", change(num(ra, "Plan Rows"), num(rb, "Plan Rows")), "neutral");
    add("planning", "Planning time", "ms", false, "time", change(num(a.doc, "Planning Time"), num(b.doc, "Planning Time")));
  }

  // Biggest improvement and regression, by exclusive time — inclusive time
  // charges every ancestor with its child's change, so the root would always
  // win. Without ANALYZE, exclusive cost stands in.
  const score = (p: NodePair): number | null => {
    if (both) {
      const d = p.delta.selfMs;
      if (d.diff === null || Math.abs(d.diff) < MIN_MS) return null;
      if (d.before && Math.abs(d.diff) / d.before < MIN_REL) return null;
      return d.diff;
    }
    const d = change(p.before.selfCost, p.after.selfCost);
    const scale = Math.max(a.root.cost ?? 0, b.root.cost ?? 0);
    if (d.diff === null || Math.abs(d.diff) < scale * MIN_COST_SHARE) return null;
    if (d.before && Math.abs(d.diff) / d.before < MIN_REL) return null;
    return d.diff;
  };
  let best: NodePair | null = null;
  let worst: NodePair | null = null;
  let bestVal = 0;
  let worstVal = 0;
  for (const p of pairs) {
    const s = score(p);
    if (s === null) continue;
    if (s < bestVal) [best, bestVal] = [p, s];
    if (s > worstVal) [worst, worstVal] = [p, s];
  }

  // Pairings, not rows: a moved node shows as two rows but is one pairing.
  const counts: Record<RowStatus, number> = { matched: 0, replaced: 0, moved: 0, "before-only": 0, "after-only": 0 };
  for (const p of pairs) counts[p.status]++;
  for (const r of rows) if (r.status === "before-only" || r.status === "after-only") counts[r.status]++;

  return { rows, pairs, headline, mode, mixedAnalyze: analyzed(a) !== analyzed(b), best, worst, counts };
}

/** Whitespace, case, comments and a trailing semicolon aside, is this the same
 *  statement? Null when either side has no SQL — a pasted plan carries none. */
export function sameSql(a: string | null, b: string | null): boolean | null {
  if (a === null || b === null) return null;
  const norm = (s: string) =>
    s
      .replace(/\/\*[\s\S]*?\*\//g, " ")
      .replace(/--[^\n]*/g, " ")
      .replace(/\s+/g, " ")
      .trim()
      .replace(/;$/, "")
      .trim()
      .toLowerCase();
  return norm(a) === norm(b);
}
