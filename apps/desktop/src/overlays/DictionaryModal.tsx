import { useEffect, useRef, useState } from "react";
import { DialogTitle, Overlay } from "./Overlays";
import { baseName } from "../lib/save";
import {
  abortDictionary,
  beginDictionary,
  doneMessage,
  stepDictionary,
  type DictionaryFormat,
} from "../lib/dictionary";

type Props = {
  /** The connected database's schemas, for the one-schema choice. */
  schemas: string[];
  /** Opened from a schema in the explorer: that schema, preselected. */
  initialSchema: string | null;
  onDone: (message: string) => void;
  onClose: () => void;
};

type Run = { done: number; total: number } | null;

/**
 * "Export data dictionary…": scope, views and format, then a streamed build
 * with progress and Cancel. The backend lists, reads the catalog and writes
 * the file; this only steps it along. Closing the dialog while it runs is a
 * Cancel, and a Cancel removes the partial file.
 */
export default function DictionaryModal(p: Props) {
  const [scope, setScope] = useState<"database" | "schema">(p.initialSchema ? "schema" : "database");
  const [schema, setSchema] = useState(p.initialSchema ?? p.schemas[0] ?? "");
  const [includeViews, setIncludeViews] = useState(true);
  const [format, setFormat] = useState<DictionaryFormat>("md");
  const [run, setRun] = useState<Run>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stopped = useRef(false);
  const live = useRef(true);

  useEffect(
    () => () => {
      live.current = false;
    },
    [],
  );

  const cancel = async () => {
    stopped.current = true;
    // Removes the partial file even while a step is waiting on the server.
    await abortDictionary().catch(() => {});
  };

  const close = () => {
    if (busy) void cancel();
    p.onClose();
  };

  const start = async () => {
    stopped.current = false;
    setError(null);
    setBusy(true);
    try {
      const begun = await beginDictionary({
        format,
        schema: scope === "schema" ? schema : null,
        includeViews,
      });
      // The save panel was dismissed: nothing was written.
      if (!begun) return;
      setRun({ done: 0, total: begun.total });
      for (;;) {
        if (stopped.current) return;
        const s = await stepDictionary();
        if (stopped.current || s.cancelled) return;
        if (live.current) setRun({ done: s.done, total: s.total });
        if (s.finished) {
          p.onDone(doneMessage(baseName(begun.path), begun, s));
          return;
        }
      }
    } catch (e) {
      // After a Cancel the backend has no export to step: not an error.
      if (stopped.current) return;
      if (live.current) setError(String(e));
    } finally {
      if (live.current) {
        setBusy(false);
        setRun(null);
      }
    }
  };

  const pct = run && run.total > 0 ? Math.round((run.done / run.total) * 100) : 0;

  return (
    <Overlay onClose={close} center>
      <div className="modal dialog dict-modal" style={{ width: 480 }}>
        <DialogTitle>Export data dictionary</DialogTitle>
        <p className="dict-note">Structure only. No rows are read.</p>

        <fieldset className="dict-field" disabled={busy}>
          <legend>Scope</legend>
          <div className="seg" role="group" aria-label="Scope">
            <button className={scope === "database" ? "on" : ""} aria-pressed={scope === "database"} onClick={() => setScope("database")}>
              Whole database
            </button>
            <button
              className={scope === "schema" ? "on" : ""}
              aria-pressed={scope === "schema"}
              disabled={p.schemas.length === 0}
              onClick={() => setScope("schema")}
            >
              One schema
            </button>
          </div>
          {scope === "schema" && (
            <div className="field" style={{ marginTop: 8 }}>
              <label htmlFor="dict-schema">Schema</label>
              <select id="dict-schema" value={schema} onChange={(e) => setSchema(e.target.value)}>
                {p.schemas.map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </select>
            </div>
          )}
          <label className="dict-check">
            <input type="checkbox" checked={includeViews} onChange={(e) => setIncludeViews(e.target.checked)} />
            Include views
          </label>
        </fieldset>

        <fieldset className="dict-field" disabled={busy}>
          <legend>Format</legend>
          <div className="seg" role="group" aria-label="Format">
            <button className={format === "md" ? "on" : ""} aria-pressed={format === "md"} onClick={() => setFormat("md")}>
              Markdown (.md)
            </button>
            <button className={format === "html" ? "on" : ""} aria-pressed={format === "html"} onClick={() => setFormat("html")}>
              HTML (.html)
            </button>
          </div>
        </fieldset>

        {run && (
          <div className="dict-progress" role="status" aria-live="polite">
            <div className="ep-bar">
              <div className="ep-fill" style={{ width: `${pct}%` }} />
            </div>
            <span>
              Described {run.done.toLocaleString("en-US")} of {run.total.toLocaleString("en-US")} objects
            </span>
          </div>
        )}
        {error && (
          <div className="error-box" role="alert">
            {error}
          </div>
        )}

        <div className="d-actions" style={{ marginTop: 10 }}>
          {busy ? (
            // Takes focus from the Export button it replaces, so Escape and
            // the keyboard still reach the dialog.
            <button
              autoFocus
              className="btn"
              aria-label="Cancel export"
              onClick={() => {
                void cancel();
                p.onClose();
              }}
            >
              Cancel export
            </button>
          ) : (
            <>
              <button className="btn primary" onClick={() => void start()} disabled={scope === "schema" && !schema}>
                Export…
              </button>
              <button className="btn" onClick={p.onClose}>
                Close
              </button>
            </>
          )}
        </div>
      </div>
    </Overlay>
  );
}
