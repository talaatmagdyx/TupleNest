import { useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { serverInTransaction } from "../lib/tx";
import { activeTabOwner, approve } from "../lib/exec";
import { ModalHead, Overlay } from "./Overlays";
import type { QueryResult } from "../ipc/types";
import {
  batchRows,
  buildCreateTable,
  buildInsert,
  checkRow,
  CsvStreamParser,
  displayCell,
  inferTypes,
  normalizeHeader,
  type CsvTable,
  type InferredType,
} from "../lib/csv";

/**
 * Read a file as text, a chunk at a time, feeding rows to `onRows`.
 *
 * Bytes are decoded here rather than with `TextDecoderStream` so the caller can
 * report progress against `file.size` — a row count is not available until the
 * file has been read, which is the whole thing we are avoiding. `{stream:true}`
 * keeps a multi-byte character split across two chunks intact.
 *
 * `onRows` returning false stops the read and releases the stream, which is how
 * the preview reads only its first few hundred rows of a very large file.
 */
async function streamRows(
  file: File,
  delimiter: string,
  onRows: (rows: string[][], bytesRead: number) => boolean | Promise<boolean>,
): Promise<number> {
  const reader = file.stream().getReader();
  const parser = new CsvStreamParser(delimiter);
  // `fatal`: without it, bytes that are not UTF-8 decode to U+FFFD and are
  // imported as that — a Latin-1 or UTF-16 export went in with its accented
  // letters replaced and nothing said.
  const decoder = new TextDecoder("utf-8", { fatal: true });
  const decode = (bytes?: Uint8Array) => {
    try {
      return bytes ? decoder.decode(bytes, { stream: true }) : decoder.decode();
    } catch {
      throw new Error(
        'This file is not UTF-8 text. Save it again as UTF-8 (a spreadsheet\'s "CSV UTF-8" option) and try again.',
      );
    }
  };
  let bytes = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      bytes += value.byteLength;
      const rows = parser.push(decode(value));
      if (rows.length && !(await onRows(rows, bytes))) return parser.blankLines;
    }
    // Flush: a file cut off inside a multi-byte character fails here.
    const tail = [...parser.push(decode()), ...parser.end()];
    if (tail.length) await onRows(tail, bytes);
    return parser.blankLines;
  } finally {
    // Releasing matters on the early-exit path: without it the preview would
    // hold the file open after it has what it needs.
    reader.cancel().catch(() => {});
  }
}

type Props = {
  schemas: string[];
  env: string | null;
  inTx: boolean;
  /** Told when an import starts and ends: while it runs, it owns a transaction. */
  onBusy?: (busy: boolean) => void;
  /** Every failure, so the app can notice a lost connection. */
  onError?: (message: string) => void;
  onDone: (msg: string) => void;
  onClose: () => void;
};

const TYPES: InferredType[] = [
  "int8",
  "numeric",
  "boolean",
  "timestamptz",
  "timestamp",
  "date",
  "text",
];
/** How the summary line names the separator. */
const DELIMITERS: Record<string, string> = {
  ",": "comma",
  "\t": "tab",
  ";": "semicolon",
  "|": "pipe",
};
const BATCH = 500;
/** Brackets an import inside the user's own transaction. */
const SAVEPOINT = "tuplenest_import";
const PREVIEW_ROWS = 8;
/** Rows read up front, to show a preview and infer types. Deliberately small:
 *  the point of streaming is never to hold the file. Rows past the sample are
 *  checked against the chosen types by `checkRow` as they are imported. */
const SAMPLE_ROWS = 500;

/** CSV → table. Parses locally, lets you fix names/types, then inserts in
 *  batches inside one transaction. */
export default function ImportModal(p: Props) {
  const fileRef = useRef<HTMLInputElement>(null);
  /** The file itself, not its contents — `run` re-reads it from disk. */
  const [file, setFile] = useState<File | null>(null);
  const cancelRef = useRef(false);
  const [fileName, setFileName] = useState("");
  /** Header plus the first `SAMPLE_ROWS` rows: enough to preview and to infer
   *  types, and bounded regardless of how large the file is. */
  const [table, setTable] = useState<CsvTable | null>(null);
  /** True when the file held more rows than we sampled — so the UI can avoid
   *  claiming a total it has not counted. */
  const [more, setMore] = useState(false);
  const [schema, setSchema] = useState(
    p.schemas.includes("public") ? "public" : (p.schemas[0] ?? "public"),
  );
  const [target, setTarget] = useState("");
  const [names, setNames] = useState<string[]>([]);
  const [types, setTypes] = useState<InferredType[]>([]);
  const [delimiter, setDelimiter] = useState(",");
  const [busy, setBusy] = useState(false);
  /** Percent of the file read — the honest progress metric, because the row
   *  total is not known until the import has finished reading. */
  const [progress, setProgress] = useState(0);
  const [inserted, setInserted] = useState(0);
  const [error, setError] = useState<string | null>(null);

  const load = async (f: File) => {
    setError(null);
    // Read only as far as the sample needs. On a multi-gigabyte export this
    // stops after the first few kilobytes instead of materialising the file.
    let header: string[] | null = null;
    const rows: string[][] = [];
    let sawMore = false;
    try {
      await streamRows(f, delimiter, (batch) => {
        for (const r of batch) {
          if (header === null) {
            header = r;
            continue;
          }
          if (rows.length < SAMPLE_ROWS) rows.push(r);
          else {
            sawMore = true;
            return false; // one row past the sample is all we need to know
          }
        }
        return true;
      });
    } catch (e) {
      setError(`Could not read that file: ${String(e)}`);
      return;
    }
    if (!header || (header as string[]).length === 0) {
      setError("That file has no header row.");
      return;
    }
    const t: CsvTable = { header, rows };
    setTable(t);
    setMore(sawMore);
    setFile(f);
    setFileName(f.name);
    setNames(normalizeHeader(t.header));
    setTypes(inferTypes(t));
    setTarget(
      f.name
        .replace(/\.[^.]+$/, "")
        .toLowerCase()
        .replace(/[^a-z0-9_]+/g, "_")
        .replace(/^_+|_+$/g, "")
        .slice(0, 63) || "imported",
    );
  };

  const columns = useMemo(
    () => names.map((name, i) => ({ name, type: types[i] })),
    [names, types],
  );

  const createSql = useMemo(
    () => (table && target ? buildCreateTable(schema, target, columns) : ""),
    [table, target, schema, columns],
  );

  const run = async () => {
    if (!table || !target || !file) return;
    setBusy(true);
    p.onBusy?.(true);
    setError(null);
    setProgress(0);
    setInserted(0);
    cancelRef.current = false;
    // `inTx` misses a BEGIN typed in the editor; the server does not.
    const joinExisting = p.inTx || (await serverInTransaction());
    // The tab that imports; read once. Choosing Import is the confirmation
    // the core takes for each statement that asks first on this connection.
    // The import's own transaction: owned by the tab in front, or by the
    // import itself, never by no one.
    const owner = activeTabOwner() ?? "import";
    const run = async (sql: string, params: unknown[] | null) =>
      invoke<QueryResult>("pg_query", {
        sql,
        params,
        owner,
        approval: await approve(sql, params),
      });
    let count = 0;
    try {
      // Inside the user's transaction we must not BEGIN, COMMIT or ROLLBACK:
      // that would decide the fate of their work. A savepoint lets a cancel or
      // a failure undo the import — table and rows — and nothing of theirs.
      if (joinExisting)
        await invoke("pg_query", {
          sql: `SAVEPOINT ${SAVEPOINT}`,
          params: [],
          owner,
        });
      else await invoke("pg_begin", { owner });
      await run(createSql, null);

      // The file is read again rather than kept from the preview: that is the
      // point. At most BATCH rows are held at once, so peak memory is set by
      // the batch size, not the file size.
      const batchSize = batchRows(columns.length, BATCH);
      let pending: string[][] = [];
      let isHeader = true;
      let rowNumber = 0;
      const flush = async () => {
        if (!pending.length) return;
        const ins = buildInsert(schema, target, columns, pending);
        await run(ins.sql, ins.params);
        count += pending.length;
        setInserted(count);
        pending = [];
      };

      const blank = await streamRows(file, delimiter, async (batch, bytes) => {
        for (const r of batch) {
          if (isHeader) {
            isHeader = false; // the header was already mapped in the preview
            continue;
          }
          // Types came from the first SAMPLE_ROWS (or the user); every row is
          // checked so a later one the cast would change stops the import.
          checkRow(r, columns, ++rowNumber);
          pending.push(r);
          if (pending.length >= batchSize) await flush();
        }
        setProgress(file.size ? Math.min(100, (bytes / file.size) * 100) : 0);
        return !cancelRef.current;
      });
      // A cancel must not write the batch still pending.
      if (cancelRef.current)
        throw new Error("Import cancelled — nothing was written.");
      await flush();

      if (joinExisting)
        await invoke("pg_query", {
          sql: `RELEASE SAVEPOINT ${SAVEPOINT}`,
          params: [],
          owner,
        });
      else await invoke("pg_commit", { owner });
      // Inside the user's own transaction nothing is committed yet: saying
      // "Imported" there let them close the window and lose it.
      const skipped = blank
        ? ` (${blank.toLocaleString()} blank ${blank === 1 ? "line" : "lines"} skipped)`
        : "";
      p.onDone(
        joinExisting
          ? `Imported ${count.toLocaleString()} rows into ${schema}.${target}${skipped} inside your open transaction — commit it to keep them`
          : `Imported ${count.toLocaleString()} rows into ${schema}.${target}${skipped}`,
      );
      p.onClose();
    } catch (e) {
      setError(String(e));
      p.onError?.(String(e));
      try {
        if (joinExisting) {
          // Undo the import and only the import; their transaction stays usable.
          await invoke("pg_query", {
            sql: `ROLLBACK TO SAVEPOINT ${SAVEPOINT}`,
            params: [],
            owner,
          });
          await invoke("pg_query", {
            sql: `RELEASE SAVEPOINT ${SAVEPOINT}`,
            params: [],
            owner,
          });
        } else {
          await invoke("pg_rollback", { owner });
        }
      } catch {
        /* session may be gone; the original error is what matters */
      }
    } finally {
      setBusy(false);
      p.onBusy?.(false);
    }
  };

  const isProd = p.env === "prod";
  // Where the wizard is: choosing a file, mapping its columns, importing.
  const step = busy ? 3 : table ? 2 : 1;
  const steps = ["File", "Columns", "Import"];

  return (
    // The shared Overlay: focus trap, role="dialog", and an Escape that stops
    // here — the global Escape handler used to close this mid-import and leave
    // the import running with no UI. While busy, closing is refused outright.
    <Overlay center onClose={busy ? () => {} : p.onClose}>
      <div className="modal import" onClick={(e) => e.stopPropagation()}>
        {/* Was the fourth hand-rolled copy of ModalHead, kept because the close
            button has to refuse mid-import. ModalHead now takes that, and its
            title is what names this dialog. */}
        <ModalHead
          title="Import CSV"
          actions={
            <ol className="imp-steps" aria-label="Steps">
              {steps.map((s, i) => (
                <li
                  key={s}
                  className={`imp-step ${i + 1 === step ? "on" : i + 1 < step ? "done" : ""}`}
                  aria-current={i + 1 === step ? "step" : undefined}
                >
                  <span className="imp-step-n" aria-hidden>
                    {i + 1 < step ? "✓" : i + 1}
                  </span>
                  {s}
                </li>
              ))}
            </ol>
          }
          onClose={p.onClose}
          closeDisabled={busy}
        />

        <div className="modal-body">
          {!table && (
            <div className="imp-drop">
              <input
                ref={fileRef}
                type="file"
                accept=".csv,.tsv,.txt"
                style={{ display: "none" }}
                onChange={(e) => e.target.files?.[0] && load(e.target.files[0])}
              />
              <div className="imp-drop-in">
                <div className="imp-big">Choose a CSV or TSV file</div>
                <p className="intel-note">
                  Parsed on your machine — nothing leaves the app until you
                  press Import.
                </p>
                <div className="intel-row" style={{ justifyContent: "center" }}>
                  <button
                    className="btn primary"
                    onClick={() => fileRef.current?.click()}
                  >
                    Choose file…
                  </button>
                  <select
                    className="intel-input"
                    style={{ flex: "0 0 130px" }}
                    value={delimiter}
                    onChange={(e) => setDelimiter(e.target.value)}
                  >
                    <option value=",">Comma ,</option>
                    <option value={"\t"}>Tab</option>
                    <option value=";">Semicolon ;</option>
                    <option value="|">Pipe |</option>
                  </select>
                </div>
              </div>
            </div>
          )}

          {table && (
            <>
              <div className="intel-row imp-summary">
                <span className="imp-file">{fileName}</span>
                <span className="imp-count">
                  {more
                    ? `first ${table.rows.length.toLocaleString()} rows sampled`
                    : `${table.rows.length.toLocaleString()} rows`}
                </span>
                <span className="imp-meta">
                  UTF-8 · {DELIMITERS[delimiter]} · header row · {names.length}{" "}
                  {names.length === 1 ? "column" : "columns"}
                </span>
                <div className="grow" />
                <button
                  className="btn"
                  onClick={() => setTable(null)}
                  disabled={busy}
                >
                  Choose another
                </button>
              </div>

              <div className="intel-row">
                <select
                  className="intel-input"
                  style={{ flex: "0 0 170px" }}
                  value={schema}
                  onChange={(e) => setSchema(e.target.value)}
                >
                  {p.schemas.map((s) => (
                    <option key={s}>{s}</option>
                  ))}
                </select>
                <span className="intel-arrow">.</span>
                <input
                  className="intel-input"
                  spellCheck={false}
                  autoComplete="off"
                  placeholder="new table name"
                  value={target}
                  onChange={(e) => setTarget(e.target.value)}
                />
              </div>

              {isProd && (
                <div className="er-warn">
                  <strong>Production.</strong> This creates a table and writes{" "}
                  {more
                    ? "every row in this file"
                    : `${table.rows.length.toLocaleString()} rows`}{" "}
                  to a live database.
                </div>
              )}

              <div className="imp-cols">
                {names.map((n, i) => (
                  <div key={i} className="imp-col">
                    <span
                      className="imp-src"
                      title={displayCell(table.header[i])}
                    >
                      {displayCell(table.header[i])}
                    </span>
                    <input
                      className="intel-input"
                      spellCheck={false}
                      autoComplete="off"
                      value={n}
                      onChange={(e) =>
                        setNames((a) =>
                          a.map((x, j) => (j === i ? e.target.value : x)),
                        )
                      }
                    />
                    <select
                      className="intel-input"
                      style={{ flex: "0 0 120px" }}
                      value={types[i]}
                      onChange={(e) =>
                        setTypes((a) =>
                          a.map((x, j) =>
                            j === i ? (e.target.value as InferredType) : x,
                          ),
                        )
                      }
                    >
                      {TYPES.map((t) => (
                        <option key={t}>{t}</option>
                      ))}
                    </select>
                  </div>
                ))}
              </div>

              <div className="imp-preview">
                <table>
                  <thead>
                    <tr>
                      {/* The mapping, read across: the file's column over the
                          column it becomes. */}
                      {names.map((n, i) => (
                        <th key={i} scope="col">
                          <span className="imp-from">
                            {displayCell(table.header[i])}
                          </span>
                          <span className="imp-to">→ {n}</span>
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {table.rows.slice(0, PREVIEW_ROWS).map((r, i) => (
                      <tr key={i}>
                        {names.map((_, j) => (
                          <td key={j}>{displayCell(r[j])}</td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>

              <pre className="er-sql">{createSql}</pre>
            </>
          )}
        </div>

        {/* Errors live in the footer, not the scrollable body — an error at the
            bottom of a scrolled body is an error nobody sees. */}
        {/* Not `table && error`: the "no header row" error fires precisely when
            there is no table, so gating on one hid the only message that
            explains why nothing happened. */}
        {error && <div className="er-error imp-error">{error}</div>}

        {table && (
          <div className="modal-foot">
            {busy ? (
              <span className="er-note">
                Read {progress.toFixed(0)}% of the file ·{" "}
                {inserted.toLocaleString()} rows inserted…
              </span>
            ) : (
              <span className="er-note">
                Runs in one transaction — any failure rolls back the whole
                import.
              </span>
            )}
            <div className="grow" />
            <button
              className="btn"
              onClick={() => {
                // Mid-import this stops the read and rolls back; the modal
                // stays open so the outcome is visible rather than vanishing.
                if (busy) cancelRef.current = true;
                else p.onClose();
              }}
            >
              Cancel
            </button>
            <button
              className={`btn ${isProd ? "danger" : "primary"}`}
              onClick={run}
              disabled={busy || !target.trim() || names.some((n) => !n.trim())}
            >
              {busy
                ? "Importing…"
                : more
                  ? "Import all rows"
                  : `Import ${table.rows.length.toLocaleString()} rows`}
            </button>
          </div>
        )}
      </div>
    </Overlay>
  );
}
