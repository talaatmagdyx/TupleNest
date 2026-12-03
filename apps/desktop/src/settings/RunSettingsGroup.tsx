import { useState } from "react";
import { BUILTIN_TIMEOUTS, MAX_TIMEOUT_MS, TIMEOUT_ENVS, type RunSettings, type TimeoutEnv } from "../hooks/useRunSettings";

const ENV_LABEL: Record<TimeoutEnv, string> = {
  prod: "prod",
  staging: "staging",
  test: "test",
  dev: "dev",
  untagged: "No tag",
};

/** One environment's default timeout, typed in seconds; empty or 0 is the built-in default. */
function TimeoutBox(p: { env: TimeoutEnv; ms: number; onCommit: (ms: number) => void }) {
  const [text, setText] = useState(p.ms > 0 ? String(p.ms / 1000) : "");
  const commit = () => {
    const t = text.trim();
    const s = t === "" ? 0 : Number(t);
    if (Number.isFinite(s) && s >= 0) p.onCommit(Math.min(Math.round(s * 1000), MAX_TIMEOUT_MS));
    else setText(p.ms > 0 ? String(p.ms / 1000) : "");
  };
  return (
    <label className="set-timeout">
      <span className="mono">{ENV_LABEL[p.env]}</span>
      <input
        className="mono set-num"
        aria-label={`Default statement timeout for ${ENV_LABEL[p.env]}, in seconds`}
        inputMode="decimal"
        placeholder={String(BUILTIN_TIMEOUTS[p.env] / 1000)}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
        }}
      />
      <span className="muted">s</span>
    </label>
  );
}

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
            and you are asked to confirm when one sequential scan would read more rows than this. Not checked inside
            an open transaction, where a failed EXPLAIN would abort it.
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
      <div className="set-row set-row-wrap">
        <div className="set-text">
          <div className="st">Default statement timeout</div>
          <div className="sd">
            For connections without a timeout of their own, by environment. Every query has a limit: an empty box
            uses the built-in default shown in it (60 s on prod and staging, 5 min elsewhere). A connection&apos;s own
            timeout always wins. Takes effect at the next connect. Run ▾ › Run without timeout lifts it for one
            PostgreSQL statement.
          </div>
        </div>
        <div className="set-timeouts">
          {TIMEOUT_ENVS.map((env) => (
            <TimeoutBox
              key={`${env}:${v.timeouts[env]}`}
              env={env}
              ms={v.timeouts[env]}
              onCommit={(ms) => {
                if (ms !== v.timeouts[env]) p.onChange({ ...v, timeouts: { ...v.timeouts, [env]: ms } });
              }}
            />
          ))}
        </div>
      </div>
    </div>
  );
}
