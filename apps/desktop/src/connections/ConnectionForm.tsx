import { useId } from "react";
import type { TestStage } from "../ipc/types";
import { ModalHead, Overlay } from "../overlays/Overlays";
import { ENGINE_CHOICES, type Engine } from "../lib/engine";

/**
 * Attributes for every field holding a machine identifier — hostname, database,
 * role name, key path, fingerprint.
 *
 * Found by using the app: macOS "capitalize words automatically" rewrote a
 * typed `talaatmagdyx` to `Talaatmagdyx` when the field lost focus. PostgreSQL
 * role names are case-sensitive, so the connection then failed at the auth
 * stage — presenting as a credentials problem, with nothing on screen to
 * suggest the OS had edited the text. The same trap applies to a hostname or
 * an SSH key path.
 */
const IDENT = { autoCapitalize: "none", autoCorrect: "off", spellCheck: false } as const;

/**
 * Is this host the local machine, where "prefer" TLS is a defensible dev
 * default? Loopback names/addresses and the empty (not-yet-typed) field only.
 * Everything else is treated as remote, so the prefer warning shows — a false
 * "remote" is a harmless nudge; a false "local" would suppress a real warning,
 * so the set is deliberately conservative.
 */
export function isLocalHost(host: string): boolean {
  const h = host.trim().toLowerCase();
  return (
    h === "" ||
    h === "localhost" ||
    h === "127.0.0.1" ||
    h === "::1" ||
    h === "[::1]" ||
    h.endsWith(".localhost")
  );
}

type Props = {
  /** Which engine the form is for. Absent: PostgreSQL. */
  engine?: Engine;
  onEngine?: (e: Engine) => void;
  /** SQLite: create the file on connect if it does not exist. */
  createFile?: boolean;
  onCreateFile?: (v: boolean) => void;
  /** SQLite: the native file panel (run by the backend) for the path. */
  onChooseFile?: () => void;
  isEdit: boolean;
  profileName: string;
  environment: string;
  readOnly: boolean;
  statementTimeoutSec: number;
  host: string;
  port: number;
  database: string;
  username: string;
  password: string;
  hasSecret: boolean;
  tlsMode: string;
  tlsCaPath: string;
  connected: boolean;
  status: string;
  stages: TestStage[] | null;
  testing: boolean;
  testSummary: string;
  sshEnabled: boolean;
  sshHost: string;
  sshPort: number;
  sshUser: string;
  sshKeyPath: string;
  sshFingerprint: string;
  /** Passphrase for an encrypted key: typed once, then held as a keychain ref. */
  sshPassphrase: string;
  /** A passphrase for this key is already in the keychain. */
  hasSshPassphrase: boolean;
  onSshPassphrase: (v: string) => void;
  onSshEnabled: (v: boolean) => void;
  onSshHost: (v: string) => void;
  onSshPort: (v: number) => void;
  onSshUser: (v: string) => void;
  onSshKeyPath: (v: string) => void;
  onSshFingerprint: (v: string) => void;
  onProfileName: (v: string) => void;
  onEnvironment: (v: string) => void;
  onReadOnly: (v: boolean) => void;
  onStatementTimeoutSec: (v: number) => void;
  onHost: (v: string) => void;
  onPort: (v: number) => void;
  onDatabase: (v: string) => void;
  onUsername: (v: string) => void;
  onPassword: (v: string) => void;
  onTlsMode: (v: string) => void;
  onTlsCaPath: (v: string) => void;
  onSave: () => void;
  onTest: () => void;
  onSaveConnect: () => void;
  onClose: () => void;
};

/** Connection editor modal (HUD design, screen "Connection editor"). */
export default function ConnectionForm(p: Props) {
  // A <label> that only sits next to its input is a caption, not a label: a
  // screen reader announces these fields as unlabelled "edit text", and
  // clicking the word does not focus the box. `useId` keeps the pairing unique
  // even if two of these are ever on screen at once.
  const uid = useId();
  const f = (name: string) => `${uid}-${name}`;
  const engine: Engine = p.engine ?? "postgres";
  const sqlite = engine === "sqlite";

  return (
    <Overlay onClose={p.onClose}>
      <div className="modal" style={{ width: 620 }}>
        <ModalHead title={p.isEdit ? "Edit connection" : "New connection"} onClose={p.onClose} />
        <div className="modal-body">
          {/* The design's "Choose a database engine": PostgreSQL or SQLite,
              and every engine gets the same safety rules. */}
          <div className="field">
            <label id={f("engine")}>Database engine</label>
            <div className="engine-grid" role="group" aria-labelledby={f("engine")}>
              {ENGINE_CHOICES.map((c) => {
                const on = c.engine === engine;
                return (
                  <button
                    key={c.code}
                    type="button"
                    className={`engine-card ${on ? "on" : ""}`}
                    aria-pressed={on}
                    disabled={!p.onEngine}
                    onClick={() => p.onEngine?.(c.engine)}
                  >
                    <span className={`engine-badge engine-${c.code.toLowerCase()}`} aria-hidden>
                      {c.code}
                    </span>
                    <span className="engine-meta">
                      <span className="engine-name">{c.name}</span>
                      <span className="engine-status">{c.detail}</span>
                    </span>
                  </button>
                );
              })}
            </div>
          </div>
          <div className="frow">
            <div className="field">
              <label htmlFor={f("name")}>Name</label>
              <input id={f("name")} value={p.profileName} onChange={(e) => p.onProfileName(e.target.value)} />
            </div>
            <div className="field" style={{ flex: "0 0 240px" }}>
              <label id={f("env")}>Environment</label>
              <div className="seg" role="group" aria-labelledby={f("env")}>
                {["dev", "test", "staging", "prod"].map((env) => (
                  <button
                    key={env}
                    className={`${p.environment === env ? "on" : ""} ${env === "prod" ? "prod" : ""}`}
                    onClick={() => p.onEnvironment(env)}
                  >
                    {env}
                  </button>
                ))}
              </div>
            </div>
          </div>
          <div className="section-row">
            <div>
              <div className="st">Read-only connection</div>
              <div className="sd">
                {sqlite ? (
                  <>
                    Opens the file read-only and sets <span className="mono">query_only</span>, so
                    SQLite itself refuses writes — through ATTACH and pragmas too. Statements that
                    would write (including VACUUM INTO) are not run.
                  </>
                ) : (
                  <>
                    Asks PostgreSQL to refuse writes for the whole session, and sends only statements
                    that read. Writes are refused by the server; maintenance commands the server would
                    allow (VACUUM, COPY, DO, CALL) are not sent.
                  </>
                )}
              </div>
            </div>
            {/* Without these it is announced as an unlabelled button, and its
                state — the only thing it conveys — is invisible. */}
            <button
              className={`toggle ${p.readOnly ? "on" : ""}`}
              role="switch"
              aria-checked={p.readOnly}
              aria-label="Read-only connection"
              onClick={() => p.onReadOnly(!p.readOnly)}
            >
              <span className="knob" />
            </button>
          </div>

          {/* Beside read-only because both answer "what may this connection
              do", and both are enforced by the server rather than by us. */}
          <div className="frow">
            <div className="field w160">
              <label htmlFor={f("timeout")}>Query timeout</label>
              <input
                id={f("timeout")}
                className="mono"
                {...IDENT}
                type="number"
                min={0}
                step={1}
                value={p.statementTimeoutSec || ""}
                placeholder="default"
                onChange={(e) => p.onStatementTimeoutSec(Math.max(0, Math.floor(Number(e.target.value) || 0)))}
              />
            </div>
            <div className="field" style={{ alignSelf: "end" }}>
              <div className="sd" style={{ marginBottom: 6 }}>
                {p.statementTimeoutSec > 0 && sqlite ? (
                  <>
                    Any statement still running after <b>{p.statementTimeoutSec}s</b> is interrupted.
                  </>
                ) : p.statementTimeoutSec > 0 ? (
                  <>
                    PostgreSQL cancels any statement still running after{" "}
                    <b>{p.statementTimeoutSec}s</b>. The server's own timer, so it fires even if the
                    app is busy or you have walked away.
                  </>
                ) : (
                  <>
                    Seconds, for this database. Empty uses the default for its environment
                    (Settings › General): 60 s on prod and staging, 5 min elsewhere.
                  </>
                )}
              </div>
            </div>
          </div>

          {sqlite ? (
            <>
              <div className="frow">
                <div className="field">
                  <label htmlFor={f("path")}>Database file</label>
                  <input
                    id={f("path")}
                    className="mono"
                    {...IDENT}
                    placeholder="/Users/me/data/app.db"
                    value={p.database}
                    onChange={(e) => p.onDatabase(e.target.value)}
                  />
                </div>
                {p.onChooseFile && (
                  <div className="field" style={{ flex: "0 0 auto", alignSelf: "end" }}>
                    <button className="btn" type="button" onClick={p.onChooseFile}>
                      Choose…
                    </button>
                  </div>
                )}
              </div>
              <div className="section-row">
                <div>
                  <div className="st">Create a new file</div>
                  <div className="sd">
                    {p.readOnly
                      ? "A read-only connection never creates a file."
                      : "Creates an empty database at this path on connect if there is no file there. Off, a mistyped path is an error, not a new empty database."}
                  </div>
                </div>
                <button
                  className={`toggle ${p.createFile && !p.readOnly ? "on" : ""}`}
                  role="switch"
                  aria-checked={!!p.createFile && !p.readOnly}
                  aria-label="Create a new file"
                  disabled={p.readOnly || !p.onCreateFile}
                  onClick={() => p.onCreateFile?.(!p.createFile)}
                >
                  <span className="knob" />
                </button>
              </div>
              <div className="hint">
                A file on this machine: no server, password, TLS or SSH tunnel. The environment tag,
                read-only flag, confirmation before risky writes and the audit log apply
                as for any connection.
              </div>
            </>
          ) : (
            <>
          <div className="frow">
            <div className="field">
              <label htmlFor={f("host")}>Host</label>
              <input id={f("host")} className="mono" {...IDENT} value={p.host} onChange={(e) => p.onHost(e.target.value)} />
            </div>
            <div className="field w90">
              <label htmlFor={f("port")}>Port</label>
              <input id={f("port")}
                className="mono" {...IDENT}
                type="number"
                value={p.port}
                onChange={(e) => p.onPort(Number(e.target.value) || 5432)}
              />
            </div>
          </div>
          <div className="frow">
            <div className="field">
              <label htmlFor={f("database")}>Database</label>
              <input id={f("database")} className="mono" {...IDENT} value={p.database} onChange={(e) => p.onDatabase(e.target.value)} />
            </div>
            <div className="field">
              <label htmlFor={f("username")}>Username</label>
              <input id={f("username")} className="mono" {...IDENT} value={p.username} onChange={(e) => p.onUsername(e.target.value)} />
            </div>
          </div>
          <div className="field">
            <label htmlFor={f("password")}>Password</label>
            <input id={f("password")}
              type="password"
              placeholder={p.hasSecret ? "password saved in keychain" : "password (optional)"}
              value={p.password}
              onChange={(e) => p.onPassword(e.target.value)}
            />
            <div className="hint">🔒 Stored in the OS keychain — never in config files.</div>
          </div>
          <div className="frow">
            <div className="field" style={{ flex: "0 0 170px" }}>
              <label htmlFor={f("tls")}>TLS mode</label>
              <select id={f("tls")} value={p.tlsMode} onChange={(e) => p.onTlsMode(e.target.value)}>
                <option value="verify-full">verify-full</option>
                <option value="verify-ca">verify-ca</option>
                <option value="prefer">prefer</option>
                <option value="disabled">disabled</option>
              </select>
            </div>
            {(p.tlsMode === "verify-full" || p.tlsMode === "verify-ca") && (
              <div className="field">
                <label htmlFor={f("ca")}>
                  {p.tlsMode === "verify-ca" ? "CA file (required)" : "CA file (optional)"}
                </label>
                <input id={f("ca")}
                  className="mono" {...IDENT}
                  placeholder="/etc/ssl/ca.pem"
                  value={p.tlsCaPath}
                  onChange={(e) => p.onTlsCaPath(e.target.value)}
                />
              </div>
            )}
          </div>
          {(p.environment === "prod" || p.environment === "staging") &&
          (p.tlsMode === "prefer" || p.tlsMode === "disabled") &&
          !p.sshEnabled ? (
            <div className="tls-warn" role="alert">
              This is a <strong>{p.environment}</strong> connection, and{" "}
              <strong>{p.tlsMode}</strong>{" "}
              {p.tlsMode === "disabled"
                ? "sends the password and every row unencrypted."
                : "may fall back to no encryption and never checks the server's identity."}{" "}
              Anyone on the network path can read or change the session. Use <strong>verify-full</strong>, or
              reach the server through an SSH tunnel.
            </div>
          ) : p.tlsMode === "prefer" && !isLocalHost(p.host) && (
            <div className="tls-warn" role="note">
              <strong>prefer</strong> does not guarantee encryption or verify the
              server's identity — a network attacker can strip TLS or impersonate{" "}
              <span className="mono">{p.host || "this host"}</span>. Use{" "}
              <strong>verify-full</strong> for remote and production databases.
            </div>
          )}
          <div className="section-row">
            <span className="st">SSH tunnel</span>
            {/* Without these it is announced as an unlabelled button, and its
                state — the only thing it conveys — is invisible. */}
            <button
              className={`toggle ${p.sshEnabled ? "on" : ""}`}
              role="switch"
              aria-checked={p.sshEnabled}
              aria-label="SSH tunnel"
              onClick={() => p.onSshEnabled(!p.sshEnabled)}
            >
              <span className="knob" />
            </button>
          </div>
          {p.sshEnabled && (
            <>
              <div className="frow">
                <div className="field">
                  <label htmlFor={f("sshhost")}>SSH host</label>
                  <input id={f("sshhost")} className="mono" {...IDENT} placeholder="bastion.internal" value={p.sshHost} onChange={(e) => p.onSshHost(e.target.value)} />
                </div>
                <div className="field w90">
                  <label htmlFor={f("sshport")}>Port</label>
                  <input id={f("sshport")} className="mono" {...IDENT} type="number" value={p.sshPort} onChange={(e) => p.onSshPort(Number(e.target.value) || 22)} />
                </div>
              </div>
              <div className="frow">
                <div className="field">
                  <label htmlFor={f("sshuser")}>SSH user</label>
                  <input id={f("sshuser")} className="mono" {...IDENT} placeholder="deploy" value={p.sshUser} onChange={(e) => p.onSshUser(e.target.value)} />
                </div>
                <div className="field">
                  <label htmlFor={f("sshkey")}>Private key path</label>
                  <input id={f("sshkey")} className="mono" {...IDENT} placeholder="~/.ssh/id_ed25519" value={p.sshKeyPath} onChange={(e) => p.onSshKeyPath(e.target.value)} />
                </div>
              </div>
              <div className="field">
                <label htmlFor={f("sshpass")}>Key passphrase</label>
                <input id={f("sshpass")}
                  type="password"
                  autoComplete="off"
                  placeholder={p.hasSshPassphrase ? "passphrase saved in keychain" : "only if the key is encrypted"}
                  value={p.sshPassphrase}
                  onChange={(e) => p.onSshPassphrase(e.target.value)}
                />
                <div className="hint">🔒 Stored in the OS keychain, like the password. Leave empty for a key without one.</div>
              </div>
              <div className="field">
                <label htmlFor={f("sshfp")}>Host-key SHA256 fingerprint</label>
                <input id={f("sshfp")} className="mono" {...IDENT} placeholder="empty → known_hosts" value={p.sshFingerprint} onChange={(e) => p.onSshFingerprint(e.target.value)} />
              </div>
            </>
          )}
            </>
          )}
          {(p.stages || p.testing) && (
            <div className="test-panel">
              <div className="tp-head">
                <span className="tp-title">Connection test</span>
                <span
                  className="mono" {...IDENT}
                  style={{
                    fontSize: 10.5,
                    fontWeight: 700,
                    color: p.testing
                      ? "var(--tn-warning)"
                      : p.stages && p.stages.every((s) => s.passed)
                        ? "var(--tn-success)"
                        : "var(--tn-danger)",
                  }}
                >
                  {p.testing
                    ? "running…"
                    : p.testSummary ||
                      (p.stages && p.stages.every((s) => s.passed) ? "all stages passed" : "failed")}
                </span>
              </div>
              {(p.stages ?? []).map((s) => (
                <div key={s.name} className="stage-line">
                  <span className={s.passed ? "ok" : "fail"}>{s.passed ? "✓" : "✕"}</span>
                  <span className="sn">{s.name}</span>
                  <span className="ms">{s.durationMs} ms</span>
                  <span className="det">{s.detail ?? ""}</span>
                </div>
              ))}
              {p.testing && (
                <div className="stage-line">
                  <span className="spin" style={{ width: 11, height: 11 }} />
                  <span className="sn muted">testing…</span>
                </div>
              )}
            </div>
          )}
        </div>
        <div className="modal-foot">
          <button className="btn" onClick={p.onTest}>
            Test
          </button>
          <span className="muted" style={{ fontSize: 11, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap", maxWidth: 200 }}>
            {p.status}
          </span>
          <div className="grow" />
          <button className="btn" onClick={p.onClose}>
            Cancel
          </button>
          <button className="btn" onClick={p.onSave}>
            Save
          </button>
          <button className="btn primary" onClick={p.onSaveConnect}>
            Save &amp; Connect
          </button>
        </div>
      </div>
    </Overlay>
  );
}
