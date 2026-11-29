import type { HistoryEntry } from "../ipc/types";

export type HistoryPanelProps = {
  items: HistoryEntry[];
  search: string;
  onSearch: (s: string) => void;
  /** Clearing goes to the store and back; the panel does not wait. */
  onClear: () => void | Promise<void>;
  onToggleFavorite: (h: HistoryEntry) => void | Promise<void>;
  onLoad: (sql: string) => void;
};

const GLYPH: Record<string, [string, string]> = {
  success: ["✓", "var(--tn-success)"],
  error: ["✕", "var(--tn-danger)"],
  cancelled: ["⊘", "var(--tn-warning)"],
};

/** The first line pg.rs gives a dry run's history row (`DRY_RUN_MARKER`). */
export const DRY_RUN_MARKER = "-- tuplenest:dry-run";

/** A history row's SQL, split into whether it was a dry run and the
 *  statement itself. On prod a dry run's row is the marker alone. */
export function splitDryRun(sqlText: string | null): { dryRun: boolean; sql: string | null } {
  if (sqlText === null || !sqlText.startsWith(DRY_RUN_MARKER)) return { dryRun: false, sql: sqlText };
  const rest = sqlText.slice(DRY_RUN_MARKER.length).replace(/^\r?\n/, "");
  return { dryRun: true, sql: rest.trim() ? rest : null };
}

/** History as a result-drawer tab (HUD design). */
export default function HistoryPanel(p: HistoryPanelProps) {
  return (
    <div className="hist-pane">
      <div className="hist-bar">
        <div className="filter-box">
          <span className="muted">⌕</span>
          <input placeholder="Search history…" value={p.search} onChange={(e) => p.onSearch(e.target.value)} />
        </div>
        <button className="btn" onClick={p.onClear} title="Clear non-favorites">
          Clear
        </button>
      </div>
      <div className="hist-list">
        {p.items.length === 0 && (
          <div className="center-note" style={{ padding: 30 }}>
            No history yet.
          </div>
        )}
        {p.items.map((h) => {
          // A dry run is labelled, and loads as the statement alone: the
          // marker is a record of how it ran, not part of what to run.
          const { dryRun, sql } = splitDryRun(h.sqlText);
          const hidden = sql === null;
          const [glyph, color] = hidden ? ["—", "var(--tn-tm)"] : GLYPH[h.status];
          return (
            <div key={h.id} className="hist-row" title={h.errorText ?? h.sqlText ?? ""}>
              <span className="glyph" style={{ color }}>
                {glyph}
              </span>
              <span
                className={`sqltxt ${hidden ? "hidden-prod" : ""}`}
                onClick={() => sql && p.onLoad(sql)}
              >
                {dryRun && <span className="hist-dry">dry run</span>}
                {sql ?? "(query text hidden — prod)"}
              </span>
              <span className="hmeta">
                {h.status === "success" ? `${h.rowsReturned || h.rowsAffected || 0} rows` : h.status}
                {" · "}
                {h.durationMs}ms
                {" · "}
                {new Date(h.startedAt * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
              </span>
              <button
                className="star"
                style={{ color: h.favorite ? "var(--tn-warning)" : "var(--tn-bh)" }}
                title={h.favorite ? "Unfavorite" : "Favorite"}
                onClick={() => p.onToggleFavorite(h)}
              >
                ★
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}
