import { useState } from "react";
import type { RunSettings } from "../hooks/useRunSettings";

/**
 * Settings › General › Running queries. A slot, like the others, so the
 * Settings dialog makes no backend calls: App owns the row and saves it.
 */
export default function RunSettingsGroup(p: { value: RunSettings; onChange: (next: RunSettings) => void }) {
  const v = p.value;
  // The box keeps what is typed; only a whole number is saved.
  const [rows, setRows] = useState(String(v.heavyRows));
  const commitRows = () => {
    const n = Number(rows.replace(/[,_\s]/g, ""));
    if (Number.isFinite(n) && n >= 0) p.onChange({ ...v, heavyRows: Math.floor(n) });
    else setRows(String(v.heavyRows));
  };
  return (
    <div className="set-group">
      <h3 className="set-h">Running queries</h3>
      <div className="set-row">
        <div className="set-text">
          <div className="st">Warn before a heavy query on production</div>
          <div className="sd">
            On a prod PostgreSQL connection, a SELECT or write is planned first with a plain EXPLAIN (it does not run)
            and you are asked to confirm when one sequential scan would read more rows than this.
          </div>
        </div>
        <label className="set-check">
          <input
            type="checkbox"
            checked={v.heavyWarn}
            onChange={(e) => p.onChange({ ...v, heavyWarn: e.target.checked })}
          />{" "}
          On
        </label>
      </div>
      <div className="set-row">
        <div className="set-text">
          <div className="st">Rows before it warns</div>
          <div className="sd">Estimated rows read by the largest sequential scan. Default 10,000,000.</div>
        </div>
        <input
          className="mono set-num"
          aria-label="Heavy query threshold in rows"
          inputMode="numeric"
          value={rows}
          disabled={!v.heavyWarn}
          onChange={(e) => setRows(e.target.value)}
          onBlur={commitRows}
          onKeyDown={(e) => {
            if (e.key === "Enter") commitRows();
          }}
        />
      </div>
    </div>
  );
}
