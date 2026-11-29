import { useEffect, useState } from "react";
import { MAX_THRESHOLD_S, MIN_THRESHOLD_S, type NotifySettings as Settings } from "../lib/notify";

/**
 * Settings › General › Notifications: "Notify when a long query finishes"
 * and how long counts as long. When the system refused permission the line
 * says so and how to allow it; the app does not ask again by itself.
 */
export function NotifySettings(p: {
  settings: Settings;
  onChange: (s: Settings) => void;
  blocked: boolean;
  onRecheck: () => void;
}) {
  const { settings, onChange, blocked, onRecheck } = p;
  // The box holds what is typed; the setting changes once it is a valid number.
  const [draft, setDraft] = useState(String(settings.thresholdS));
  const [shown, setShown] = useState(settings.thresholdS);
  if (shown !== settings.thresholdS) {
    // Loaded or changed elsewhere: the box follows.
    setShown(settings.thresholdS);
    setDraft(String(settings.thresholdS));
  }
  // Opening Settings is when someone who just allowed notifications in the
  // system looks for it to say so.
  useEffect(() => {
    if (blocked) onRecheck();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const commit = (text: string) => {
    const n = Number(text);
    if (Number.isInteger(n) && n >= MIN_THRESHOLD_S && n <= MAX_THRESHOLD_S) onChange({ ...settings, thresholdS: n });
    else setDraft(String(settings.thresholdS));
  };

  return (
    <div className="set-group">
      <h3 className="set-h">Notifications</h3>
      <div className="set-row">
        <div className="set-text">
          <div className="st" id="notify-long-label">
            Notify when a long query finishes
          </div>
          <div className="sd">
            A system notification when a query or script that ran at least this long ends while TupleNest is in the
            background. It shows only how long it took and how many rows, never the SQL or any value.
          </div>
          {blocked && (
            <div className="sd set-blocked" role="status">
              Blocked: the system refused TupleNest permission to show notifications. Allow them in the system
              settings, then{" "}
              <button className="btn xs" onClick={onRecheck}>
                Check again
              </button>
            </div>
          )}
        </div>
        <input
          type="checkbox"
          aria-labelledby="notify-long-label"
          checked={settings.enabled}
          onChange={(e) => onChange({ ...settings, enabled: e.target.checked })}
        />
      </div>
      <div className="set-row">
        <div className="set-text">
          <label className="st" htmlFor="notify-threshold">
            Long means at least
          </label>
          <div className="sd">
            Seconds, {MIN_THRESHOLD_S} to {MAX_THRESHOLD_S.toLocaleString()}. The default is 10.
          </div>
        </div>
        <span className="set-value">
          <input
            id="notify-threshold"
            type="number"
            min={MIN_THRESHOLD_S}
            max={MAX_THRESHOLD_S}
            step={1}
            disabled={!settings.enabled}
            value={draft}
            style={{ width: 72 }}
            onChange={(e) => setDraft(e.target.value)}
            onBlur={(e) => commit(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") commit((e.target as HTMLInputElement).value);
            }}
          />{" "}
          s
        </span>
      </div>
    </div>
  );
}
