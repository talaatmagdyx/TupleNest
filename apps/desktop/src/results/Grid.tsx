import { memo, useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode, type RefObject } from "react";
import { cellText, errText } from "../lib/text";
import { isNumericType } from "../lib/chart";
import { invoke } from "@tauri-apps/api/core";
import { coerceValue, qualifiedName, rowKey, type CellEdit, type EditTarget } from "../lib/dml";
import { markGridRows } from "../lib/perf";

/**
 * HUD result grid.
 * - Virtualized (fixed 24px rows, spacer divs, 200-row backend blocks).
 * - Click a header to sort: the backend sorts its store and pages rows out
 *   in that order, so the grid never holds more than the visible blocks;
 *   a third click clears the sort.
 * - The quick filter above it narrows the rows to those with a cell holding
 *   the text. The backend filters its store (`pg_rows_filter`) and pages the
 *   matches, so it covers every loaded row, not just the blocks in the page.
 * - Right-click a header to pin the column at the left; right-click a row
 *   selection to copy it as CSV, Markdown or INSERT statements.
 * - Click a cell to select it (⌘C copies), Shift+click or Shift+arrows to
 *   select a range of rows; jsonb/json cells open the inspector.
 */

const ROW_H = 24;
const HEAD_H = 29;
const BLOCK = 200;
const OVERSCAN = 12;
/** Blocks kept on each side of the one just fetched. Scrolling through 100k
 *  rows used to keep every block it passed — the whole result, in the
 *  WebView, on top of the copy Rust holds. 2 each way is 1,000 rows — forty
 *  screens of scroll-back before anything is fetched again, and on a
 *  200-column result a fifth of the cells 10 each way held. */
const KEEP_BLOCKS = 2;
/** Columns drawn either side of the visible ones. */
const COL_OVERSCAN = 3;
/** Horizontal scroll is tracked in steps this wide, so a sideways drag
 *  re-renders once per step rather than once per pixel. */
const COL_STEP = 64;
const NUM_W = 56;
/** Typing pauses this long before the filter runs: one store scan per
 *  word, not per keystroke. */
export const FILTER_DEBOUNCE_MS = 200;
/** Rows a "Copy as…" of a selection holds at most — the same ceiling as
 *  copying the whole result (`COPY_ROW_CAP` in App.tsx, `COPY_ROW_MAX` in
 *  main.rs, which enforces it again). */
export const COPY_ROW_CAP = 10_000;
/** The INSERT target when the result is not one table's rows. */
export const INSERT_PLACEHOLDER = '"table_name"';

/** The cache with only the blocks near `center`; far ones are fetched again
 *  if scrolled back to. */
export function keepNear<T>(m: Record<number, T>, center: number, keep = KEEP_BLOCKS): Record<number, T> {
  const out: Record<number, T> = {};
  for (const k in m) if (Math.abs(Number(k) - center) <= keep) out[k] = m[k];
  return out;
}

/** Columns in display order: pinned ones first, in the order pinned, then
 *  the rest in result order. Each entry is a result column index. */
export function displayOrder(n: number, pins: number[]): number[] {
  const pinned = pins.filter((c) => c >= 0 && c < n);
  const set = new Set(pinned);
  const out = [...pinned];
  for (let c = 0; c < n; c++) if (!set.has(c)) out.push(c);
  return out;
}

/** Display positions a row draws: the pinned ones, always, and the window. */
export function drawnPositions(nPin: number, c0: number, c1: number): number[] {
  const out: number[] = [];
  for (let i = 0; i < nPin; i++) out.push(i);
  for (let i = Math.max(c0, nPin); i < c1; i++) out.push(i);
  return out;
}

export type GridColumn = { name: string; dbType: string };
export type CopyKind = "csv" | "md" | "insert";

type Props = {
  columns: GridColumn[];
  storedRows: number;
  epoch: number;
  onInspect: (text: string, colName: string) => void;
  onCopyable: (text: string | null) => void; // selected cell value for ⌘C
  onToast: (t: string) => void;
  onVisible?: (first: number, last: number) => void;
  /** Set when this result maps to editable rows of one table. */
  target?: EditTarget | null;
  /** Staged, not-yet-applied cell changes. */
  edits?: CellEdit[];
  onStage?: (e: CellEdit) => void;
  /** The result stopped at the row cap: a sort or filter covers only the
   *  loaded rows, and the grid says so. */
  truncated?: boolean;
  /** The SQL dialect INSERT statements are written in; absent is PostgreSQL. */
  engine?: "postgres" | "sqlite";
  /** CSV copies neutralize spreadsheet formulas, as exports do. */
  csvSafe?: boolean;
};

function colWidth(c: GridColumn): number {
  const n = c.dbType;
  if (n === "int4" || n === "int8" || n === "bigint" || n === "integer") return 90;
  if (n === "bool" || n === "boolean") return 64;
  if (n.startsWith("timestamp")) return 200;
  if (n === "numeric" || n.startsWith("numeric")) return 110;
  if (n === "jsonb" || n === "json") return 220;
  return 150;
}

function cellClass(c: GridColumn, v: unknown): string {
  if (v === null || v === undefined) return "t-null";
  const t = c.dbType;
  if (t === "jsonb" || t === "json") return "t-json";
  if (t === "bool" || t === "boolean") return v === true ? "t-true" : "t-null";
  if (isNumericType(t)) return "t-num";
  if (t.startsWith("timestamp") || t === "date" || t.startsWith("time")) return "t-time";
  return "";
}

/** A cell value as a number, for the magnitude bar; null when it is not one. */
export function numberOf(v: unknown): number | null {
  if (typeof v === "number") return Number.isFinite(v) ? v : null;
  if (typeof v === "bigint") return Number(v);
  if (typeof v === "string" && v.trim() !== "") {
    const n = Number(v);
    return Number.isFinite(n) ? n : null;
  }
  return null;
}

/**
 * The largest magnitude in each numeric column, over the rows loaded now.
 * Null for a column that is not numeric, or holds nothing but zeros and
 * nulls — there is no scale to draw against.
 */
export function columnMaxima(columns: GridColumn[], blocks: Record<number, unknown[][]>): (number | null)[] {
  return columns.map((c, ci) => {
    if (!isNumericType(c.dbType)) return null;
    let max = 0;
    for (const k in blocks) {
      for (const row of blocks[k]) {
        const n = numberOf(row[ci]);
        if (n !== null && Math.abs(n) > max) max = Math.abs(n);
      }
    }
    return max > 0 ? max : null;
  });
}

type Handlers = {
  pick: (ri: number, extend: boolean) => void;
  select: (ri: number, ci: number, col: GridColumn, v: unknown) => void;
  beginEdit: (ri: number, ci: number, v: unknown) => void;
  commitEdit: (ri: number, ci: number, original: unknown) => void;
  setDraft: (text: string) => void;
  cancelEdit: () => void;
};

type RowProps = {
  i: number;
  row: unknown[] | null;
  columns: GridColumn[];
  /** Display position → result column index. */
  order: number[];
  /** Widths and left edges by display position (`offs[n]` is the full width). */
  widths: number[];
  offs: number[];
  /** Pinned columns: display positions `0 .. nPin - 1`. */
  nPin: number;
  /** The drawn window of display positions, `c0` up to but not including `c1`. */
  c0: number;
  c1: number;
  selected: boolean;
  /** The selected / edited column, on the one row that has it. */
  selCol: number | null;
  editCol: number | null;
  draft: string;
  target: EditTarget | null | undefined;
  staged: Map<string, unknown>;
  /** Per column: the largest magnitude loaded, for the bar; null for none. */
  maxima: (number | null)[];
  viewRef: RefObject<HTMLDivElement | null>;
  h: Handlers;
};

/** The sticky offset of a pinned cell, or nothing for an unpinned one. */
function pinStyle(pos: number, nPin: number, offs: number[]): CSSProperties | undefined {
  return pos < nPin ? { left: NUM_W + offs[pos] } : undefined;
}

/**
 * One body row. Memoized, and every prop is a primitive or a reference that
 * outlives a render, so moving the selection re-renders the row it left and
 * the row it entered — not every row on screen.
 */
const Row = memo(function Row(p: RowProps) {
  const { i, row, target, widths, offs, order, nPin, selCol, editCol, draft, staged, maxima, viewRef, h } = p;
  const bodyW = offs[p.columns.length];
  const totalW = NUM_W + bodyW;
  // Identity by primary key, not row position — the grid may be
  // sorted after an edit was staged. Once per row, not per cell.
  const rk = row && target ? rowKey(target.pk.map((k) => row[k.index])) : "";

  const cells: ReactNode[] = [];
  if (row !== null) {
    // Spacers stand in for the columns not drawn, so every drawn cell sits
    // at its own left edge.
    let x = 0;
    for (const pos of drawnPositions(nPin, p.c0, p.c1)) {
      if (offs[pos] > x) cells.push(<div key={`gap${pos}`} aria-hidden="true" style={{ flex: "none", width: offs[pos] - x }} />);
      x = offs[pos + 1];
      const ci = order[pos];
      const c = p.columns[ci];
      const original = row[ci];
      const key = `${rk}:${c.name}`;
      const isStaged = !!target && staged.size > 0 && staged.has(key);
      const v = isStaged ? staged.get(key) : original;
      const text = cellText(v);
      // Boolean, not `selCell && …`: that yields null when nothing is
      // selected, and `aria-selected` must be a real true/false.
      const isSel = selCol === ci;
      const isEditing = editCol === ci;
      const canEdit = !!target?.writable[ci];
      const pinned = pos < nPin;
      const pinCls = pinned ? ` pinned${pos === nPin - 1 ? " pin-edge" : ""}` : "";
      // How big this value is next to the column's largest loaded one.
      const max = maxima[ci];
      const n = max === null ? null : numberOf(v);
      const frac = n === null || max === null ? 0 : Math.min(1, Math.abs(n) / max);

      if (isEditing) {
        cells.push(
          <div key={ci} className={`g-cell editing${pinCls}`} style={{ width: widths[pos], ...pinStyle(pos, nPin, offs) }}>
            <input
              autoFocus
              className="g-edit"
              value={draft}
              onChange={(e) => h.setDraft(e.target.value)}
              onBlur={() => h.commitEdit(i, ci, original)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  h.commitEdit(i, ci, original);
                } else if (e.key === "Escape") {
                  e.preventDefault();
                  h.cancelEdit();
                }
              }}
            />
          </div>,
        );
        continue;
      }
      const base: CSSProperties = { width: widths[pos], ...pinStyle(pos, nPin, offs) };
      cells.push(
        <div
          key={ci}
          className={`g-cell ${cellClass(c, v)} ${max !== null ? "num" : ""} ${frac > 0 ? "bar" : ""} ${isSel ? "selcell" : ""} ${
            isStaged ? "staged" : ""
          } ${canEdit ? "editable" : ""}${pinCls}`}
          role="gridcell"
          aria-colindex={pos + 2}
          aria-selected={isSel}
          aria-readonly={!canEdit}
          // The roving stop: exactly one cell is tabbable, so Tab
          // reaches the grid and the arrows move inside it.
          tabIndex={isSel ? 0 : -1}
          ref={
            // Focus follows selection, but only once it is really the
            // selected cell — otherwise every render steals focus.
            // Only the selected cell gets a ref at all.
            isSel
              ? (el) => {
                  if (el && document.activeElement !== el && viewRef.current?.contains(document.activeElement)) {
                    el.focus();
                  }
                }
              : undefined
          }
          // The magnitude bar is a background, not an element: decoration
          // the number beside it already says, so there is nothing for a
          // screen reader to find and nothing in the way of a text selection.
          style={frac > 0 ? ({ ...base, "--g-frac": frac } as CSSProperties) : base}
          title={isStaged ? `${cellText(original)} → ${text} (pending)` : canEdit ? `${text} — double-click to edit` : text}
          onClick={() => h.select(i, ci, c, v)}
          onDoubleClick={() => h.beginEdit(i, ci, original)}
        >
          {text}
          {isStaged && (
            <span className="g-was">
              <span className="sr-only">, was </span>
              {cellText(original)}
            </span>
          )}
        </div>,
      );
    }
    if (bodyW > x) cells.push(<div key="gapEnd" aria-hidden="true" style={{ flex: "none", width: bodyW - x }} />);
  }
  return (
    <div
      className={`g-row ${p.selected ? "sel" : ""}`}
      role="row"
      // 1-based, and the header is row 1 — this is the number a screen
      // reader reads out, so it has to match what the eye sees.
      aria-rowindex={i + 2}
      style={{ minWidth: totalW }}
      onClick={(e) => h.pick(i, e.shiftKey)}
    >
      <div className="g-rownum" role="rowheader" style={{ width: NUM_W }}>
        {i + 1}
      </div>
      {row === null ? (
        <div className="g-cell loading" style={{ width: bodyW }}>
          …
        </div>
      ) : (
        cells
      )}
    </div>
  );
});

type Menu =
  | { kind: "rows"; x: number; y: number }
  | { kind: "head"; x: number; y: number; col: number };

/**
 * A context menu: arrow keys move between its items, Escape or a click
 * elsewhere closes it, and the focus goes back where it came from.
 */
function GridMenu(p: { menu: Menu; label: string; onClose: () => void; children: ReactNode; extra?: ReactNode }) {
  const ref = useRef<HTMLDivElement | null>(null);
  // Behind a ref: the effect below runs once per opening, not per render
  // (each render hands a new `onClose`, and re-running would steal focus).
  const close = useRef(p.onClose);
  useEffect(() => {
    close.current = p.onClose;
  });
  const onClose = () => close.current();
  useEffect(() => {
    const back = document.activeElement as HTMLElement | null;
    ref.current?.querySelector<HTMLElement>("[role=menuitem]")?.focus();
    const away = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) close.current();
    };
    document.addEventListener("mousedown", away);
    return () => {
      document.removeEventListener("mousedown", away);
      if (back && document.contains(back)) back.focus();
    };
  }, []);
  return (
    <div
      ref={ref}
      className="drop-menu g-menu"
      style={{ left: p.menu.x, top: p.menu.y }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onClose();
          return;
        }
        if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
        const items = Array.from(ref.current?.querySelectorAll<HTMLElement>("[role=menuitem]") ?? []);
        const at = items.indexOf(document.activeElement as HTMLElement);
        const next = e.key === "ArrowDown" ? (at + 1) % items.length : (at - 1 + items.length) % items.length;
        items[next]?.focus();
        e.preventDefault();
        e.stopPropagation();
      }}
    >
      <div role="menu" aria-label={p.label}>
        {p.children}
      </div>
      {p.extra}
    </div>
  );
}

export default function Grid(p: Props) {
  const [blocks, setBlocks] = useState<Record<number, unknown[][]>>({});
  const [scrollTop, setScrollTop] = useState(0);
  const [scrollLeft, setScrollLeft] = useState(0);
  const [viewH, setViewH] = useState(360);
  const [viewW, setViewW] = useState(0);
  const [sortCol, setSortCol] = useState<number | null>(null);
  const [sortDir, setSortDir] = useState<"asc" | "desc" | null>(null);
  const [selCell, setSelCell] = useState<{ r: number; c: number } | null>(null);
  const [selRow, setSelRow] = useState<number>(-1);
  /** A range of selected rows (view indexes), from the anchor to the focus. */
  const [range, setRange] = useState<{ anchor: number; focus: number } | null>(null);
  const [editing, setEditing] = useState<{ r: number; c: number } | null>(null);
  const [draft, setDraft] = useState("");
  /** What is typed in the filter box, and the filter actually applied. */
  const [filterText, setFilterText] = useState("");
  const [filter, setFilter] = useState("");
  /** Rows the applied filter matches; null while it is being counted. */
  const [matchCount, setMatchCount] = useState<number | null>(null);
  /** Pinned result columns, in the order they were pinned. */
  const [pins, setPins] = useState<number[]>([]);
  const [menu, setMenu] = useState<Menu | null>(null);
  const [insertTable, setInsertTable] = useState("");
  const pending = useRef<Set<number>>(new Set());
  /** Bumped by every sort or filter change, so a block fetched in the old
   *  order and arriving late is dropped instead of cached under the new one. */
  const sortGen = useRef(0);
  /** Bumped by every filter applied, so a late count is dropped. */
  const filterGen = useRef(0);
  /** Where a Shift-extended selection starts. */
  const anchor = useRef(-1);
  const viewRef = useRef<HTMLDivElement | null>(null);

  /** "rowKey:column" → staged value, for O(1) lookup while rendering.
   *  Keyed by primary key so sorting never repaints a pending value onto a
   *  different row. */
  const staged = useMemo(() => {
    const m = new Map<string, unknown>();
    for (const e of p.edits ?? []) m.set(`${e.rowKey}:${e.column}`, e.value);
    return m;
  }, [p.edits]);

  /**
   * A new result is a new grid.
   *
   * Adjusted during render, not in an effect: an effect commits first, so the
   * new result was painted once with the previous result's cached blocks, sort
   * and selection still in place — rows from the last query under the new one's
   * columns. React discards this render and re-runs before anything is shown.
   *
   * The DOM and the ref are touched in the effect below, where side effects
   * belong; only the state is adjusted here.
   */
  const [prevEpoch, setPrevEpoch] = useState(p.epoch);
  if (p.epoch !== prevEpoch) {
    setPrevEpoch(p.epoch);
    setBlocks({});
    setScrollTop(0);
    setScrollLeft(0);
    setSortCol(null);
    setSortDir(null);
    setSelCell(null);
    setSelRow(-1);
    setRange(null);
    setEditing(null);
    setFilterText("");
    setFilter("");
    setMatchCount(null);
    setPins([]);
    setMenu(null);
  }

  /** The open editor, for a block that arrives after the render that asked for it. */
  const editingRef = useRef(editing);
  useEffect(() => {
    editingRef.current = editing;
  }, [editing]);

  useEffect(() => {
    sortGen.current++; // a page still in flight belongs to the previous result
    filterGen.current++;
    pending.current.clear();
    anchor.current = -1;
    p.onCopyable(null);
    if (viewRef.current) {
      viewRef.current.scrollTop = 0;
      viewRef.current.scrollLeft = 0;
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [p.epoch]);

  useEffect(() => {
    const el = viewRef.current;
    if (!el) return;
    const measure = () => {
      setViewH(el.clientHeight);
      setViewW(el.clientWidth);
    };
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    measure();
    return () => ro.disconnect();
  }, []);

  /** Rows in the view: the filter's matches, or every stored row. */
  const nRows = filter ? (matchCount ?? 0) : p.storedRows;

  const first = Math.max(0, Math.floor(scrollTop / ROW_H) - OVERSCAN);
  const count = Math.ceil(viewH / ROW_H) + OVERSCAN * 2;
  const last = Math.min(nRows, first + count);

  useEffect(() => {
    p.onVisible?.(Math.min(first + 1, nRows), last);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [first, last, nRows]);

  // A block that could not be fetched. Its rows stay placeholders, so
  // without this the grid looked as if it were still loading, for ever.
  const [pageError, setPageError] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);

  const sortSpec = () => (sortCol !== null && sortDir ? { column: sortCol, desc: sortDir === "desc" } : null);

  // Backend block fetch, in the current sort order, narrowed by the filter.
  useEffect(() => {
    if (nRows === 0 || last <= first) return;
    const sort = sortSpec();
    const gen = sortGen.current;
    const b0 = Math.floor(first / BLOCK);
    const b1 = Math.floor((last - 1) / BLOCK);
    for (let b = b0; b <= b1; b++) {
      if (!(b in blocks) && !pending.current.has(b)) {
        pending.current.add(b);
        // `filter` only when there is one, so an unfiltered page asks
        // exactly what it always has.
        invoke<unknown[][]>("pg_rows", { offset: b * BLOCK, limit: BLOCK, sort, ...(filter ? { filter } : {}) })
          .then((rows) => {
            if (gen !== sortGen.current) return;
            setPageError(null);
            setBlocks((m) => {
              const next = keepNear({ ...m, [b]: rows }, b);
              // The row under an open editor stays cached however far the
              // view has moved: its cell is still drawn, and committing the
              // edit needs the row's key.
              const e = editingRef.current;
              const eb = e ? Math.floor(e.r / BLOCK) : -1;
              if (m[eb] && !next[eb]) next[eb] = m[eb];
              return next;
            });
          })
          .catch((e: unknown) => {
            if (gen === sortGen.current) setPageError(errText(e));
          })
          .finally(() => pending.current.delete(b));
      }
    }
    // `retry` is here to run this again; nothing in the body reads it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [first, last, blocks, nRows, sortCol, sortDir, filter, retry]);

  // Timing marks only (lib/perf.ts): what the viewport holds after this commit.
  useEffect(() => {
    if (nRows === 0 || last <= first) return;
    let any = false;
    let all = true;
    for (let b = Math.floor(first / BLOCK); b <= Math.floor((last - 1) / BLOCK); b++) {
      if (b in blocks) any = true;
      else all = false;
    }
    markGridRows(any, all);
  }, [first, last, blocks, nRows]);

  const rowAt = (i: number): unknown[] | null => blocks[Math.floor(i / BLOCK)]?.[i % BLOCK] ?? null;

  /** Every cached block is in the old order or the old filter: drop them. */
  const newView = () => {
    sortGen.current++;
    pending.current.clear();
    setBlocks({});
  };

  const sortBy = (ci: number) => {
    // A new order: every cached block is in the old one.
    newView();
    if (sortCol === ci) {
      if (sortDir === "asc") setSortDir("desc");
      else if (sortDir === "desc") {
        setSortDir(null);
        setSortCol(null);
      } else setSortDir("asc");
    } else {
      setSortCol(ci);
      setSortDir("asc");
    }
  };

  /**
   * Run the quick filter. The rows it matches are a different view, so the
   * cache, the selection and the scroll position all start again; the
   * backend counts the matches, and pages them once the count is in.
   */
  const applyFilter = (f: string) => {
    const gen = ++filterGen.current;
    newView();
    setFilter(f);
    setMatchCount(null);
    setSelCell(null);
    setSelRow(-1);
    setRange(null);
    setEditing(null);
    anchor.current = -1;
    p.onCopyable(null);
    setScrollTop(0);
    if (viewRef.current) viewRef.current.scrollTop = 0;
    if (!f) return;
    invoke<{ matches: number; total: number }>("pg_rows_filter", { filter: f })
      .then((out) => {
        if (gen === filterGen.current) setMatchCount(out.matches);
      })
      .catch((e: unknown) => {
        if (gen === filterGen.current) {
          setMatchCount(0);
          setPageError(errText(e));
        }
      });
  };

  // Debounced: a scan of the store per pause in typing, not per keystroke.
  useEffect(() => {
    const f = filterText.trim();
    if (f === filter) return;
    const t = setTimeout(() => applyFilter(f), FILTER_DEBOUNCE_MS);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [filterText, filter]);

  const select = (ri: number, ci: number, col: GridColumn, v: unknown) => {
    setSelCell({ r: ri, c: ci });
    setSelRow(ri);
    p.onCopyable(cellText(v));
    if ((col.dbType === "jsonb" || col.dbType === "json") && v !== null && v !== undefined) {
      p.onInspect(cellText(v), col.name);
    }
  };

  /** A click on a row: selects it, or with Shift extends the selection to it. */
  const pick = (ri: number, extend: boolean) => {
    setSelRow(ri);
    if (extend && anchor.current >= 0) setRange({ anchor: anchor.current, focus: ri });
    else {
      anchor.current = ri;
      setRange(null);
    }
  };

  const beginEdit = (ri: number, ci: number, v: unknown) => {
    if (!p.target || !p.onStage || !p.target.writable[ci]) return;
    setEditing({ r: ri, c: ci });
    setDraft(v === null || v === undefined ? "" : cellText(v));
  };

  const commitEdit = (ri: number, ci: number, original: unknown) => {
    const t = p.target;
    if (!t || !p.onStage) return setEditing(null);
    const row = rowAt(ri);
    if (!row) return setEditing(null);

    const value = coerceValue(draft, p.columns[ci].dbType);

    // Compare the way the editor filled the box.
    //
    // This used to be `String(value) === String(original)`, which for a jsonb
    // cell compared the typed JSON against "[object Object]" — never equal. So
    // opening a jsonb cell and pressing Enter, changing nothing, staged an
    // UPDATE for it. `cellText` is what `beginEdit` puts in the box, so it is
    // what "unchanged" has to mean.
    //
    // Null is settled first: `cellText` renders it "null", and a text cell
    // holding the word "null" is not the same fact as an empty one.
    const vNull = value === null || value === undefined;
    const oNull = original === null || original === undefined;
    const same = value === original || (vNull && oNull) || (!vNull && !oNull && cellText(value) === cellText(original));
    if (!same) {
      const pkValues = t.pk.map((k) => row[k.index]);
      p.onStage({
        rowKey: rowKey(pkValues),
        pkValues,
        column: p.columns[ci].name,
        value,
        // What was on screen when the user decided to change it. This goes
        // into the UPDATE's WHERE, so the write only lands if the cell still
        // holds it — the difference between changing the row you looked at and
        // overwriting whatever happens to be there now.
        oldValue: original,
      });
    }
    setEditing(null);
  };

  /** The handlers the rows call, behind references that never change, so a
   *  render of the grid does not re-render every row. */
  const live = useRef({ select, beginEdit, commitEdit, pick });
  useEffect(() => {
    live.current = { select, beginEdit, commitEdit, pick };
  });
  const [h] = useState<Handlers>(() => ({
    pick: (...a) => live.current.pick(...a),
    select: (...a) => live.current.select(...a),
    beginEdit: (...a) => live.current.beginEdit(...a),
    commitEdit: (...a) => live.current.commitEdit(...a),
    setDraft,
    cancelEdit: () => setEditing(null),
  }));

  /** The selected rows, lowest first: a Shift range, or the one row. */
  const selection = (): [number, number] | null => {
    if (range) return [Math.min(range.anchor, range.focus), Math.max(range.anchor, range.focus)];
    const r = selCell?.r ?? selRow;
    return r >= 0 && r < nRows ? [r, r] : null;
  };
  const sel = selection();
  const selCount = sel ? sel[1] - sel[0] + 1 : 0;

  // The rows in view — and the row being edited, and the row holding the
  // selected cell, wherever the view has gone: dropping either unmounts the
  // element that has the focus (the editor, or the cell the arrows move from),
  // and focus falls to <body>, where the grid's keys no longer reach. Each is
  // drawn in place, one row between two spacers, rather than by stretching
  // the window to reach it, which could be 100,000 rows.
  const keep = new Set<number>();
  if (editing) keep.add(editing.r);
  if (selCell && selCell.r < nRows) keep.add(selCell.r);
  const kept = [...keep].sort((a, b) => a - b);
  const indices: number[] = kept.filter((r) => r < first);
  for (let i = first; i < last; i++) indices.push(i);
  for (const r of kept) if (r >= last) indices.push(r);

  const nCols = p.columns.length;
  /** Display order (pinned first) and its inverse. */
  const order = useMemo(() => displayOrder(nCols, pins), [nCols, pins]);
  const posOf = useMemo(() => {
    const m: number[] = [];
    order.forEach((ci, pos) => (m[ci] = pos));
    return m;
  }, [order]);
  const nPin = pins.filter((c) => c >= 0 && c < nCols).length;

  /** Column widths and their running left edges by display position
   *  (`offs[n]` is the full width). */
  const layout = useMemo(() => {
    const widths = order.map((ci) => colWidth(p.columns[ci]));
    const offs = [0];
    for (const w of widths) offs.push(offs[offs.length - 1] + w);
    return { widths, offs };
  }, [p.columns, order]);
  const { widths, offs } = layout;
  const maxima = useMemo(() => columnMaxima(p.columns, blocks), [p.columns, blocks]);
  const bodyW = offs[nCols];
  const totalW = NUM_W + bodyW;
  /** The pinned columns' width: what sideways scrolling slides under. */
  const pinW = offs[nPin];

  // The columns in view. A 200-column result used to draw every cell of every
  // visible row — some 12,000 nodes — where a screen shows a dozen columns.
  // Cells outside the window are replaced by one spacer each side.
  let c0 = 0;
  while (c0 < nCols && offs[c0 + 1] <= scrollLeft) c0++;
  let c1 = c0;
  while (c1 < nCols && offs[c1] < scrollLeft + COL_STEP + viewW) c1++;
  c0 = Math.max(0, c0 - COL_OVERSCAN);
  c1 = Math.min(nCols, c1 + COL_OVERSCAN);

  const body: ReactNode[] = [];
  let next = 0;
  for (const i of indices) {
    if (i > next) body.push(<div key={`gap${next}`} style={{ height: (i - next) * ROW_H }} />);
    const selC = selCell?.r === i ? selCell.c : null;
    const ed = editing?.r === i ? editing.c : null;
    // The edited row's columns reach as far as its editor, and the selected
    // row's as far as its selected cell — for the same reason as the rows
    // above; one row of extra cells, not a screen of them. Without the
    // second, End on a wide result selected a column the window had not
    // reached yet: the new cell was not drawn, so it could not take the
    // focus, and the scroll that followed unmounted the cell that had it.
    let r0 = c0;
    let r1 = c1;
    for (const c of [ed, selC]) {
      if (c === null || c >= nCols) continue;
      const pos = posOf[c];
      r0 = Math.min(r0, pos);
      r1 = Math.max(r1, pos + 1);
    }
    body.push(
      <Row
        key={i}
        i={i}
        row={rowAt(i)}
        columns={p.columns}
        order={order}
        widths={widths}
        offs={offs}
        nPin={nPin}
        c0={r0}
        c1={r1}
        selected={i === selRow || (!!sel && selCount > 1 && i >= sel[0] && i <= sel[1])}
        selCol={selC}
        editCol={ed}
        draft={ed === null ? "" : draft}
        target={p.target}
        staged={staged}
        maxima={maxima}
        viewRef={viewRef}
        h={h}
      />,
    );
    next = i + 1;
  }
  if (next < nRows) body.push(<div key={`gap${next}`} style={{ height: (nRows - next) * ROW_H }} />);

  /*
   * Keyboard navigation.
   *
   * The grid was `div`s with onClick and nothing else: a keyboard user could
   * not select a cell, let alone edit one, and a screen reader was handed an
   * unlabelled pile of divs. For a database IDE the grid *is* the product, so
   * this was the largest gap in the app.
   *
   * Roving tabindex rather than making every cell tabbable: a 100,000-row
   * result would otherwise be 100,000 tab stops. One cell is in the tab order;
   * the arrows move within.
   *
   * Left and right move in display order, so a pinned column is the first
   * one the arrows reach, as it is the first one the eye does.
   */
  const move = (dr: number, dc: number, extend = false) => {
    if (nRows === 0 || nCols === 0) return;
    const cur = selCell ?? { r: first, c: order[0] };
    const r = Math.max(0, Math.min(cur.r + dr, nRows - 1));
    const pos = Math.max(0, Math.min((posOf[cur.c] ?? 0) + dc, nCols - 1));
    const c = order[pos];
    const row = rowAt(r);
    if (extend) {
      if (anchor.current < 0) anchor.current = cur.r;
      setRange({ anchor: anchor.current, focus: r });
    } else {
      anchor.current = r;
      setRange(null);
    }
    setSelCell({ r, c });
    setSelRow(r);
    if (row) p.onCopyable(cellText(row[c]));
    // Follow the selection with the viewport, or arrowing past the fold moves
    // a selection nobody can see.
    const view = viewRef.current;
    if (view) {
      const top = r * ROW_H;
      const bottom = top + ROW_H;
      if (top < view.scrollTop) view.scrollTop = top;
      else if (bottom > view.scrollTop + view.clientHeight) {
        view.scrollTop = bottom - view.clientHeight;
      }
      // Sideways too: a column outside the drawn window has no cell to focus,
      // so the browser cannot bring it into view for us. A pinned column is
      // always in view; any other has to clear the pinned ones.
      if (dc !== 0 && pos >= nPin) {
        const room = view.clientWidth - NUM_W;
        if (offs[pos] - pinW < view.scrollLeft) view.scrollLeft = offs[pos] - pinW;
        else if (room > 0 && offs[pos + 1] > view.scrollLeft + room) view.scrollLeft = offs[pos + 1] - room;
      }
    }
  };

  /** Open the row menu at a point; a row outside the selection is selected first. */
  const openRowMenu = (x: number, y: number, ri: number | null, ci: number | null) => {
    if (ri !== null && !(sel && ri >= sel[0] && ri <= sel[1])) {
      setSelRow(ri);
      setRange(null);
      anchor.current = ri;
      if (ci !== null) {
        setSelCell({ r: ri, c: ci });
        const row = rowAt(ri);
        if (row) p.onCopyable(cellText(row[ci]));
      }
    }
    if (ri === null && !sel) return;
    setInsertTable(p.target ? qualifiedName(p.target.schema, p.target.table) : INSERT_PLACEHOLDER);
    setMenu({ kind: "rows", x, y });
  };

  const onGridKey = (e: React.KeyboardEvent) => {
    // While a cell editor is open the keys are its business.
    if (editing) return;
    const k = e.key;
    const page = Math.max(1, Math.floor(viewH / ROW_H) - 1);
    if (k === "ArrowDown") move(1, 0, e.shiftKey);
    else if (k === "ArrowUp") move(-1, 0, e.shiftKey);
    else if (k === "ArrowRight") move(0, 1);
    else if (k === "ArrowLeft") move(0, -1);
    // A page is what the viewport actually shows, not a fixed guess.
    else if (k === "PageDown") move(page, 0, e.shiftKey);
    else if (k === "PageUp") move(-page, 0, e.shiftKey);
    else if (k === "Home") move(0, -nCols);
    else if (k === "End") move(0, nCols);
    else if ((k === "Enter" || k === "F2") && selCell) {
      const row = rowAt(selCell.r);
      if (row) beginEdit(selCell.r, selCell.c, row[selCell.c]);
    } else if ((k === "F10" && e.shiftKey) || k === "ContextMenu") {
      // The context menu without a mouse, at the selected cell.
      const el = (e.target as HTMLElement).getBoundingClientRect?.();
      openRowMenu(el ? el.left + 8 : 0, el ? el.bottom : 0, null, null);
    } else return;
    e.preventDefault();
  };

  /** Copy the selected rows, formatted by the backend, onto the clipboard. */
  const copyRows = async (kind: CopyKind) => {
    setMenu(null);
    const s = selection();
    if (!s) return;
    const asked = s[1] - s[0] + 1;
    const end = s[0] + Math.min(asked, COPY_ROW_CAP);
    const label = kind === "csv" ? "CSV" : kind === "md" ? "Markdown" : "INSERT statements";
    try {
      const n = await invoke<number>("copy_rows_text", {
        spec: {
          kind,
          mode: p.csvSafe === false ? "raw" : "spreadsheet-safe",
          start: s[0],
          end,
          sort: sortSpec(),
          filter: filter || null,
          table: kind === "insert" ? insertTable : null,
          engine: p.engine ?? p.target?.engine ?? "postgres",
        },
      });
      const capped = asked > COPY_ROW_CAP ? ` (the first ${COPY_ROW_CAP.toLocaleString()} of ${asked.toLocaleString()})` : "";
      const placeholder = kind === "insert" && insertTable.trim() === INSERT_PLACEHOLDER ? " — replace table_name" : "";
      p.onToast(`${label} copied — ${n.toLocaleString()} row${n === 1 ? "" : "s"}${capped}${placeholder}`);
    } catch (e) {
      p.onToast(`Copy failed: ${errText(e).slice(0, 60)}`);
    }
  };

  const togglePin = (ci: number) => {
    setMenu(null);
    setPins((ps) => (ps.includes(ci) ? ps.filter((c) => c !== ci) : [...ps, ci]));
  };

  const fmt = (n: number) => n.toLocaleString();
  const filterNote = !filter
    ? null
    : matchCount === null
      ? "Filtering…"
      : `${fmt(matchCount)} of ${fmt(p.storedRows)} ${p.truncated ? "loaded " : ""}rows match`;
  const sortNote =
    p.truncated && sortCol !== null && sortDir
      ? `Sorted the ${fmt(p.storedRows)} loaded rows, not the server's full result`
      : null;

  return (
    <>
      <div className="g-tools">
        <input
          type="search"
          className="g-filter"
          placeholder={p.truncated ? "Filter the loaded rows" : "Filter rows"}
          aria-label="Filter rows"
          aria-describedby="g-filter-note"
          spellCheck={false}
          value={filterText}
          onChange={(e) => setFilterText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && (filterText || filter)) {
              e.preventDefault();
              e.stopPropagation();
              setFilterText("");
              applyFilter("");
            }
          }}
        />
        <span id="g-filter-note" className="g-tools-note" role="status" aria-live="polite">
          {filterNote}
        </span>
        <div className="grow" />
        {selCount > 1 && <span className="g-tools-note">{fmt(selCount)} rows selected</span>}
        {sortNote && <span className="g-sort-note">{sortNote}</span>}
      </div>
      <div
        className="vgrid"
        ref={viewRef}
        role="grid"
        aria-rowcount={nRows}
        aria-colcount={nCols}
        aria-label="Query results"
        aria-multiselectable={true}
        onKeyDown={onGridKey}
        onContextMenu={(e) => {
          const cell = (e.target as HTMLElement).closest?.(".g-row");
          if (!cell) return;
          e.preventDefault();
          const ri = Number(cell.getAttribute("aria-rowindex")) - 2;
          const gc = (e.target as HTMLElement).closest?.("[role=gridcell]");
          const pos = gc ? Number(gc.getAttribute("aria-colindex")) - 2 : -1;
          openRowMenu(e.clientX, e.clientY, ri, pos >= 0 ? order[pos] : null);
        }}
        onScroll={(e) => {
          // Snapped to a row / a column step: the same value is no state change,
          // so a scroll re-renders when the window moves, not on every pixel.
          const el = e.currentTarget;
          setScrollTop(Math.floor(el.scrollTop / ROW_H) * ROW_H);
          setScrollLeft(Math.floor(el.scrollLeft / COL_STEP) * COL_STEP);
        }}
      >
        <div className="g-head" role="row" style={{ minWidth: totalW }}>
          <div className="g-rownum" role="columnheader" aria-label="Row number" style={{ width: NUM_W }} />
          {order.map((ci, pos) => {
            const c = p.columns[ci];
            const pinned = pos < nPin;
            return (
              <div
                key={ci}
                className={`g-hcell ${isNumericType(c.dbType) ? "num" : ""}${pinned ? ` pinned${pos === nPin - 1 ? " pin-edge" : ""}` : ""}`}
                role="columnheader"
                aria-sort={sortCol === ci && sortDir ? (sortDir === "asc" ? "ascending" : "descending") : "none"}
                style={{ width: widths[pos], ...pinStyle(pos, nPin, offs) }}
                title={`${c.name} ${c.dbType}`.trim()}
                tabIndex={0}
                onClick={() => sortBy(ci)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  e.stopPropagation();
                  setMenu({ kind: "head", x: e.clientX, y: e.clientY, col: ci });
                }}
                onKeyDown={(e) => {
                  // Sorting was mouse-only. Stop the grid's own key handling from
                  // treating this Enter as a cell edit.
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    e.stopPropagation();
                    sortBy(ci);
                  } else if ((e.key === "F10" && e.shiftKey) || e.key === "ContextMenu") {
                    e.preventDefault();
                    e.stopPropagation();
                    const r = e.currentTarget.getBoundingClientRect();
                    setMenu({ kind: "head", x: r.left + 8, y: r.bottom, col: ci });
                  }
                }}
              >
                <span className="g-hlabel">
                  <span className={`cn ${sortCol === ci && sortDir ? "sorted" : ""}`}>{c.name}</span>
                  <span className="ct">{c.dbType}</span>
                </span>
                {pinned && (
                  <span className="pin-mark" aria-hidden="true">
                    ·
                  </span>
                )}
                {pinned && <span className="sr-only">, pinned</span>}
                {sortCol === ci && sortDir && <span className="arrow">{sortDir === "asc" ? "▲" : "▼"}</span>}
              </div>
            );
          })}
        </div>
        {/* After the header, and stuck just under it: placed before it, this
            bar sat on top of the column names for as long as it was shown. */}
        {pageError && (
          <div className="g-error" role="alert">
            <span>Some rows could not be loaded: {pageError}</span>
            <button className="btn" onClick={() => setRetry((n) => n + 1)}>
              Retry
            </button>
          </div>
        )}
        {filter && matchCount === 0 && (
          <div className="g-empty" role="note">
            No loaded row contains “{filter}”. Esc in the filter box clears it.
          </div>
        )}
        {body}
        <div style={{ height: HEAD_H }} />
      </div>
      {menu?.kind === "head" && (
        <GridMenu menu={menu} label={`Column ${p.columns[menu.col]?.name ?? ""}`} onClose={() => setMenu(null)}>
          <button role="menuitem" onClick={() => togglePin(menu.col)}>
            {pins.includes(menu.col) ? "Unpin" : "Pin"}
          </button>
        </GridMenu>
      )}
      {menu?.kind === "rows" && (
        <GridMenu
          menu={menu}
          label={`Copy ${fmt(selCount)} row${selCount === 1 ? "" : "s"}`}
          onClose={() => setMenu(null)}
          extra={
            <label className="g-menu-table">
              <span>INSERT into</span>
              <input
                value={insertTable}
                spellCheck={false}
                onChange={(e) => setInsertTable(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    void copyRows("insert");
                  }
                }}
              />
            </label>
          }
        >
          <div className="menu-label">
            {fmt(selCount)} row{selCount === 1 ? "" : "s"}
            {selCount > COPY_ROW_CAP ? ` — the first ${fmt(COPY_ROW_CAP)} are copied` : ""}
          </div>
          <button role="menuitem" onClick={() => void copyRows("csv")}>
            Copy as CSV
          </button>
          <button role="menuitem" onClick={() => void copyRows("md")}>
            Copy as Markdown
          </button>
          <button role="menuitem" onClick={() => void copyRows("insert")}>
            Copy as INSERT statements
          </button>
        </GridMenu>
      )}
    </>
  );
}
