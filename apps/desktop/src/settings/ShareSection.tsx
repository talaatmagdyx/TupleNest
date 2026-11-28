import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { ConnectionRecord } from "../ipc/types";
import {
  chosenIndexes,
  defaultChoice,
  type FolderImported,
  type FolderPreview,
  type FolderSetting,
  type FolderStatus,
  type ImportStatus,
  type ProfilesPreview,
  type RowChoice,
} from "../lib/share";

const STATUS: Record<ImportStatus, string> = {
  new: "New",
  exists: "Same name as a saved one",
  invalid: "Cannot be imported",
};

/** The per-row choice in a preview: import (keeping both on a name clash)
 *  or skip. An invalid row says why and offers nothing. */
function ChoiceCell(p: {
  name: string;
  status: ImportStatus;
  error: string | null;
  value: RowChoice;
  onChange: (c: RowChoice) => void;
}) {
  if (p.status === "invalid") {
    return <span className="hmeta">{p.error}</span>;
  }
  return (
    <select
      aria-label={`What to do with ${p.name}`}
      value={p.value}
      onChange={(e) => p.onChange(e.target.value as RowChoice)}
    >
      <option value="import">{p.status === "exists" ? "Keep both (adds “(imported)”)" : "Import"}</option>
      <option value="skip">Skip</option>
    </select>
  );
}

/**
 * Settings → Sharing.
 *
 * Profiles go to and from a JSON file without any password, keychain entry or
 * SSH passphrase; saved queries and notebooks can be kept as plain files in a
 * folder. Every file and folder is chosen in a native panel the backend runs,
 * and an import is held there between its preview and its apply.
 */
export function ShareSection(p: { connections: ConnectionRecord[]; onImported: () => void }) {
  const [picked, setPicked] = useState<Set<string>>(() => new Set(p.connections.map((c) => c.id)));
  const [profiles, setProfiles] = useState<ProfilesPreview | null>(null);
  const [profileChoice, setProfileChoice] = useState<Record<number, RowChoice>>({});
  const [folder, setFolder] = useState<FolderSetting | null>(null);
  const [folderPreview, setFolderPreview] = useState<FolderPreview | null>(null);
  const [folderChoice, setFolderChoice] = useState<Record<number, RowChoice>>({});
  const [note, setNote] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    invoke<FolderSetting>("workspace_folder_get")
      .then((s) => setFolder(s ?? { enabled: false, path: null }))
      .catch((e) => setErr(String(e)));
  }, []);

  const run = async (f: () => Promise<void>) => {
    setErr(null);
    setNote(null);
    try {
      await f();
    } catch (e) {
      setErr(String(e));
    }
  };

  const toggle = (id: string) =>
    setPicked((s) => {
      const next = new Set(s);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const exportProfiles = () =>
    run(async () => {
      const ids = p.connections.filter((c) => picked.has(c.id)).map((c) => c.id);
      const out = await invoke<{ path: string; count: number } | null>("profiles_export", { ids });
      if (out) setNote(`Exported ${out.count} profile${out.count === 1 ? "" : "s"}, with no passwords, to ${out.path}`);
    });

  const previewProfiles = () =>
    run(async () => {
      const prev = await invoke<ProfilesPreview | null>("profiles_import_preview");
      if (!prev) return;
      setProfiles(prev);
      setProfileChoice({});
    });

  const applyProfiles = () =>
    run(async () => {
      if (!profiles) return;
      const chosen = chosenIndexes(profiles.rows, profileChoice);
      const made = await invoke<ConnectionRecord[]>("profiles_import_apply", { token: profiles.token, chosen });
      setProfiles(null);
      setNote(
        `Imported ${made.length} profile${made.length === 1 ? "" : "s"}. Each asks for its password the first time you connect.`,
      );
      p.onImported();
    });

  const showStatus = (s: FolderStatus) => {
    setFolder(s.setting);
    const failed = s.errors.length ? ` ${s.errors.length} could not be written: ${s.errors.join("; ")}` : "";
    if (s.setting.enabled) setNote(`Wrote ${s.written} file${s.written === 1 ? "" : "s"} to the folder.${failed}`);
  };

  const chooseFolder = () =>
    run(async () => {
      const s = await invoke<FolderStatus | null>("workspace_folder_choose");
      if (s) showStatus(s);
    });

  const setMirroring = (on: boolean) =>
    run(async () => {
      if (on && !folder?.path) {
        await chooseFolder();
        return;
      }
      showStatus(await invoke<FolderStatus>("workspace_folder_set_enabled", { enabled: on }));
    });

  const previewFolder = () =>
    run(async () => {
      const prev = await invoke<FolderPreview | null>("workspace_folder_import_preview");
      if (!prev) return;
      setFolderPreview(prev);
      setFolderChoice({});
    });

  const applyFolder = () =>
    run(async () => {
      if (!folderPreview) return;
      const chosen = chosenIndexes(folderPreview.rows, folderChoice);
      const out = await invoke<FolderImported>("workspace_folder_import_apply", { token: folderPreview.token, chosen });
      setFolderPreview(null);
      const failed = out.errors.length ? ` Not imported: ${out.errors.join("; ")}` : "";
      setNote(`Imported ${out.queries} saved quer${out.queries === 1 ? "y" : "ies"} and ${out.notebooks} notebook${out.notebooks === 1 ? "" : "s"}.${failed}`);
      p.onImported();
    });

  const profileCount = profiles ? chosenIndexes(profiles.rows, profileChoice).length : 0;
  const folderCount = folderPreview ? chosenIndexes(folderPreview.rows, folderChoice).length : 0;

  return (
    <>
      {err && (
        <div className="error-box" role="alert">
          {err}
        </div>
      )}
      {note && (
        <div className="sd" role="status">
          {note}
        </div>
      )}
      <div className="set-group">
        <h3 className="set-h">Connection profiles</h3>
        <div className="sd" style={{ marginBottom: 8 }}>
          Export writes the profiles you tick to a JSON file: names, hosts, users, TLS and SSH settings, tags. It never
          holds a password, a keychain entry or an SSH key passphrase. Imported profiles have no password; TupleNest asks
          for it the first time you connect. A prod or staging tag comes across as it was.
        </div>
        {p.connections.length === 0 && <div className="sd">No saved connections yet.</div>}
        {p.connections.map((c) => (
          <label key={c.id} className="mcp-row">
            <input type="checkbox" checked={picked.has(c.id)} onChange={() => toggle(c.id)} aria-label={`Export ${c.name}`} />
            <span className="mcp-name">
              {c.name}
              {c.environment && <span className="hmeta"> · {c.environment}</span>}
            </span>
          </label>
        ))}
        <div style={{ display: "flex", gap: 8, margin: "8px 0" }}>
          <button className="btn" disabled={picked.size === 0} onClick={() => void exportProfiles()}>
            Export profiles…
          </button>
          <button className="btn" onClick={() => void previewProfiles()}>
            Import profiles…
          </button>
        </div>
        {profiles && (
          <div role="region" aria-label="Profiles to import">
            <div className="sd">From {profiles.file}:</div>
            {profiles.rows.map((r) => (
              <div key={r.index} className="mcp-row">
                <span className="mcp-name">
                  {r.name}
                  {r.environment && <span className="hmeta"> · {r.environment}</span>}
                  <span className="hmeta"> · {r.target}</span>
                  <span className="hmeta"> · {STATUS[r.status]}</span>
                </span>
                <ChoiceCell
                  name={r.name}
                  status={r.status}
                  error={r.error}
                  value={profileChoice[r.index] ?? defaultChoice(r.status)}
                  onChange={(v) => setProfileChoice((cs) => ({ ...cs, [r.index]: v }))}
                />
              </div>
            ))}
            <div style={{ display: "flex", gap: 8, margin: "8px 0" }}>
              <button className="btn primary" disabled={profileCount === 0} onClick={() => void applyProfiles()}>
                Import {profileCount}
              </button>
              <button className="btn" onClick={() => setProfiles(null)}>
                Cancel
              </button>
            </div>
          </div>
        )}
      </div>
      <div className="set-group">
        <h3 className="set-h">Saved queries and notebooks</h3>
        <label className="mcp-row">
          <input
            type="checkbox"
            checked={folder?.enabled ?? false}
            disabled={folder === null}
            onChange={(e) => void setMirroring(e.target.checked)}
          />
          <span className="mcp-name">Keep saved queries and notebooks in a folder</span>
        </label>
        <div className="sd" style={{ marginBottom: 8 }}>
          On save, each saved query is written to <span className="mono">queries/</span> as a .sql file and each notebook
          to <span className="mono">notebooks/</span> as Markdown. Only text and SQL are written:{" "}
          <strong>a notebook's result rows never are</strong>. One way, app to folder; TupleNest only rewrites files it
          wrote and never deletes any. Nothing is sent over the network: share the folder however you like.
        </div>
        {folder?.path && (
          <div className="sd">
            Folder: <span className="mono">{folder.path}</span>{" "}
            <button className="btn" onClick={() => void chooseFolder()}>
              Change folder…
            </button>
          </div>
        )}
        <div style={{ display: "flex", gap: 8, margin: "8px 0" }}>
          <button className="btn" onClick={() => void previewFolder()}>
            Import from folder…
          </button>
        </div>
        {folderPreview && (
          <div role="region" aria-label="Files to import">
            <div className="sd">From {folderPreview.folder}:</div>
            {folderPreview.rows.length === 0 && <div className="sd">No .sql or .md files in queries/ or notebooks/.</div>}
            {folderPreview.rows.map((r) => (
              <div key={r.index} className="mcp-row">
                <span className="mcp-name">
                  {r.name}
                  <span className="hmeta"> · {r.file}</span>
                  {r.detail && <span className="hmeta"> · {r.detail}</span>}
                  <span className="hmeta"> · {STATUS[r.status]}</span>
                </span>
                <ChoiceCell
                  name={r.name}
                  status={r.status}
                  error={r.error}
                  value={folderChoice[r.index] ?? defaultChoice(r.status)}
                  onChange={(v) => setFolderChoice((cs) => ({ ...cs, [r.index]: v }))}
                />
              </div>
            ))}
            <div style={{ display: "flex", gap: 8, margin: "8px 0" }}>
              <button className="btn primary" disabled={folderCount === 0} onClick={() => void applyFolder()}>
                Import {folderCount}
              </button>
              <button className="btn" onClick={() => setFolderPreview(null)}>
                Cancel
              </button>
            </div>
          </div>
        )}
      </div>
    </>
  );
}
