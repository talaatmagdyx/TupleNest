//! Phase 0 PoC commands: PostgreSQL connect / test / query / cancel.
//!
//! Security invariants:
//! - The WebView sends a password exactly once (`pg_secret_save`); it is
//!   stored in the OS keychain and only the opaque ref returns to the UI.
//! - Query commands accept the ref; resolution happens here in the backend.
//! - Secrets and full query results never appear in logs.

use std::collections::BTreeMap;
use std::sync::Mutex as StdMutex;

use async_trait::async_trait;
use tokio::sync::Mutex as AsyncMutex;
use tuplenest_credential_store::{CredentialStore, KeychainStore, Secret};
use tuplenest_driver_api::{
    BatchSink, CellValue, ConnectionConfig, DatabaseSession, DriverError, Environment, ExecutionId,
    MetadataRequest, QueryRequest, RowBatch, SecretRef, TlsMode,
};
use tuplenest_driver_postgres::PostgresDriver;
use tuplenest_driver_sqlite::SqliteDriver;

use crate::engine::{CancelHandle, Engine, Session};
use crate::run_settings::{EnvTimeouts, RunSettings, SessionTimeout};

/// Connection parameters as sent from the WebView. Never contains a password.
#[derive(serde::Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PgParams {
    /// "postgres" (the default, and every WebView before engines) or
    /// "sqlite". For SQLite, `database` is the file's path; host, port,
    /// user, password, TLS and SSH do not apply and are never used.
    #[serde(default)]
    pub engine: Option<String>,
    /// SQLite only: create the file if it does not exist yet.
    #[serde(default)]
    pub create: Option<bool>,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    /// Opaque keychain reference from `pg_secret_save`, if auth is needed.
    pub secret_ref: Option<String>,
    /// "disabled" | "prefer" | "verify-ca" | "verify-full" (default).
    pub tls_mode: Option<String>,
    pub tls_ca_path: Option<String>,
    /// dev/test/staging/prod — prod suppresses query text in history.
    pub environment: Option<String>,
    /// Ask the server to refuse writes for the whole session.
    pub read_only: Option<bool>,
    /// Ceiling on a single statement, in milliseconds. 0 (the default) means
    /// no limit — PostgreSQL's own meaning, and the right default for an IDE
    /// where a query that takes an hour may be exactly what was intended.
    pub statement_timeout_ms: Option<u64>,
    /// Optional SSH tunnel; DB traffic then flows through the tunnel.
    pub ssh: Option<SshParams>,
}

/// SSH tunnel parameters (E1.2). Key-file auth; the key may be encrypted.
/// No secrets are stored here: an encrypted key's passphrase lives in the OS
/// keychain, and only its opaque ref is kept, exactly as for the password.
#[derive(serde::Deserialize, serde::Serialize, Clone, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SshParams {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub key_path: String,
    /// Pinned SHA-256 host key fingerprint. Empty → known_hosts policy.
    #[serde(default)]
    pub fingerprint: String,
    /// Keychain ref of the key's passphrase (from `pg_secret_save`), when the
    /// key is encrypted. Absent in profiles saved before passphrases existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passphrase_ref: Option<String>,
}

impl SshParams {
    /// The passphrase ref, if there is a usable one.
    pub fn passphrase_key(&self) -> Option<&str> {
        self.passphrase_ref.as_deref().filter(|k| !k.is_empty())
    }

    /// Do `a` and `b` describe the same tunnel — the same bastion, user, key
    /// and host-key policy? Which keychain entry holds the passphrase does not
    /// change where the connection goes, so it is left out: entering the
    /// passphrase again must not make a saved profile look like a different
    /// connection (its prod tag and read-only flag follow `profile_matches`).
    pub fn same_hop(a: Option<&SshParams>, b: Option<&SshParams>) -> bool {
        let hop = |s: Option<&SshParams>| {
            s.map(|s| SshParams {
                passphrase_ref: None,
                ..s.clone()
            })
        };
        hop(a) == hop(b)
    }

    pub(crate) fn tunnel_config(
        &self,
        target_host: &str,
        target_port: u16,
        passphrase: Option<String>,
    ) -> tuplenest_ssh_core::SshTunnelConfig {
        tuplenest_ssh_core::SshTunnelConfig {
            ssh_host: self.host.clone(),
            ssh_port: self.port,
            username: self.username.clone(),
            auth: tuplenest_ssh_core::SshAuth::KeyFile {
                path: self.key_path.clone(),
                passphrase,
            },
            host_key: if self.fingerprint.trim().is_empty() {
                tuplenest_ssh_core::HostKeyPolicy::KnownHosts
            } else {
                tuplenest_ssh_core::HostKeyPolicy::PinnedFingerprint(
                    self.fingerprint.trim().to_string(),
                )
            },
            target_host: target_host.to_string(),
            target_port,
        }
    }
}

pub(crate) fn parse_tls_mode(s: Option<&str>) -> Result<TlsMode, String> {
    match s.unwrap_or("verify-full") {
        "disabled" => Ok(TlsMode::Disabled),
        "prefer" => Ok(TlsMode::Prefer),
        "verify-ca" => Ok(TlsMode::VerifyCa),
        "verify-full" => Ok(TlsMode::VerifyFull),
        other => Err(format!("unknown tls mode `{other}`")),
    }
}

impl PgParams {
    pub(crate) fn engine(&self) -> Result<Engine, String> {
        Engine::parse(self.engine.as_deref())
    }

    /// These parameters with everything their engine does not use removed.
    /// A SQLite file has no password, server or tunnel: a secret ref or SSH
    /// hop sent with one is dropped here, so no path below can resolve it.
    fn for_engine(mut self) -> Result<Self, String> {
        if self.engine()? == Engine::Sqlite {
            self.secret_ref = None;
            self.ssh = None;
            self.host = String::new();
            self.port = 0;
            self.username = String::new();
            self.tls_mode = None;
            self.tls_ca_path = None;
        }
        Ok(self)
    }

    fn to_config(&self) -> Result<ConnectionConfig, String> {
        self.to_config_endpoint(&self.host, self.port)
    }

    /// Build a config pointed at an override endpoint (the tunnel's local
    /// port) while keeping all other settings.
    fn to_config_endpoint(&self, host: &str, port: u16) -> Result<ConnectionConfig, String> {
        let engine = self.engine()?;
        let mut options = BTreeMap::new();
        if engine == Engine::Sqlite && self.create == Some(true) {
            options.insert(
                tuplenest_driver_sqlite::OPTION_CREATE.to_string(),
                "true".to_string(),
            );
        }
        Ok(ConnectionConfig {
            driver_id: engine.as_str().into(),
            name: match engine {
                Engine::Postgres => format!("{}@{}/{}", self.username, self.host, self.database),
                Engine::Sqlite => self.database.clone(),
            },
            environment: Environment::Dev,
            read_only: self.read_only.unwrap_or(false),
            host: host.to_string(),
            port,
            database: self.database.clone(),
            username: self.username.clone(),
            secret_ref: self.secret_ref.as_deref().map(SecretRef::new),
            tls_mode: parse_tls_mode(self.tls_mode.as_deref())?,
            tls_ca_path: self.tls_ca_path.clone(),
            options,
            // Was hard-coded to 0, which made the driver's statement_timeout
            // support unreachable: the feature existed, was tested against a
            // live server, and could not be switched on from the app.
            default_statement_timeout_ms: self.statement_timeout_ms.unwrap_or(0),
        })
    }
}

pub struct PgState {
    session: AsyncMutex<Option<Session>>,
    cancel: StdMutex<Option<CancelHandle>>,
    /// Metadata cache (E1.3): instant explorer loads + offline browsing.
    cache: StdMutex<tuplenest_metadata_cache::MetadataCache>,
    /// Cache key of the currently connected session.
    cache_key: StdMutex<Option<String>>,
    /// The same key, but only while a session is live: set by `pg_connect`,
    /// cleared on every way a session ends. `cache_key` is deliberately kept
    /// after a disconnect (offline browsing); the assistant must not send the
    /// last database's schema once the user has left it.
    live_key: StdMutex<Option<String>>,
    /// Secret refs written by `pg_secret_save` in this app session — the
    /// password the user just typed into the form. See `authorize_secret`.
    fresh_secrets: StdMutex<std::collections::HashSet<String>>,
    /// Last query's rows, held backend-side for windowed paging.
    result: StdMutex<Option<StoredResult>>,
    /// Environment tag of the connected profile (prod → history text off).
    connected_env: StdMutex<Option<String>>,
    /// Open SSH tunnel backing the current session, if any.
    tunnel: StdMutex<Option<tuplenest_ssh_core::SshTunnel>>,
    /// Which session the slot holds. Bumped (under the session lock) by every
    /// connect and disconnect, so a close watch from an earlier session can
    /// never clear, or report the loss of, the one that replaced it.
    generation: std::sync::atomic::AtomicU64,
    /// The statement timeout the live session was opened with, and where it
    /// came from: what "Run without timeout" puts back afterwards, and what a
    /// timeout error names.
    session_timeout: StdMutex<SessionTimeout>,
    /// A "Run without timeout" left the session's statement timeout
    /// unconfirmed (its restore failed or could not be read back). The next
    /// statement re-applies and checks it first; see `ensure_timeout`.
    timeout_unsure: std::sync::atomic::AtomicBool,
    /// Confirmations the window obtained for statements that ask first
    /// (`pg_approve`); each is used once (see `take_approval`).
    approvals: StdMutex<Vec<Approval>>,
    /// The execution context (an editor tab, `tab:<id>`) whose transaction
    /// is open on this session, if any. The window shows it; the checks are
    /// here (see `check_tx_owner`).
    tx_owner: StdMutex<Option<String>>,
}

impl PgState {
    /// Was this secret ref written by `pg_secret_save` in this app session?
    pub fn is_fresh_secret(&self, key: &str) -> bool {
        self.fresh_secrets
            .lock()
            .map(|s| s.contains(key))
            .unwrap_or(false)
    }

    /// The ref now belongs to a saved profile: from here on it is bound to
    /// that profile's connection, not usable anywhere.
    pub fn bind_secret(&self, key: &str) {
        if let Ok(mut s) = self.fresh_secrets.lock() {
            s.remove(key);
        }
    }

    /// Drops cached metadata for a database nothing points at any more.
    /// `invalidate` existed and was never called, so the cache kept every
    /// schema of every profile ever deleted.
    pub fn forget_cached_metadata(&self, key: &str) {
        if let Ok(cache) = self.cache.lock() {
            let _ = cache.invalidate(key);
        }
    }

    pub fn new(cache: tuplenest_metadata_cache::MetadataCache) -> Self {
        // Earlier builds stored live-only answers (see `cacheable`). Not
        // writing them any more does not remove the ones already on disk.
        match cache.delete_types(&LIVE_ONLY_TYPES) {
            Ok(0) => {}
            Ok(removed) => tracing::info!(
                component = "metadata-cache",
                removed,
                "removed live-only entries stored by an earlier version"
            ),
            Err(e) => tracing::warn!(
                component = "metadata-cache",
                error = %e,
                "could not remove live-only entries"
            ),
        }
        Self {
            session: AsyncMutex::new(None),
            cancel: StdMutex::new(None),
            cache: StdMutex::new(cache),
            cache_key: StdMutex::new(None),
            live_key: StdMutex::new(None),
            fresh_secrets: StdMutex::new(Default::default()),
            result: StdMutex::new(None),
            connected_env: StdMutex::new(None),
            tunnel: StdMutex::new(None),
            generation: std::sync::atomic::AtomicU64::new(0),
            session_timeout: StdMutex::new(SessionTimeout::default()),
            timeout_unsure: std::sync::atomic::AtomicBool::new(false),
            approvals: StdMutex::new(Vec::new()),
            tx_owner: StdMutex::new(None),
        }
    }

    /// Starts a new generation. Call with the session lock held.
    fn next_generation(&self) -> u64 {
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1
    }

    fn current_generation(&self) -> u64 {
        self.generation.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Tauri event the WebView listens for: the live session's connection ended
/// without the app asking (see `watch_session_close`).
pub const CONNECTION_LOST_EVENT: &str = "pg:connection-lost";

/// Payload of [`CONNECTION_LOST_EVENT`].
#[derive(serde::Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionLostEvent {
    /// The generation `pg_connect` returned for this session. The WebView
    /// ignores an event for any other: a reconnect may already be live.
    pub generation: u64,
    /// "Connection lost: …" — the same first line the statement path uses,
    /// so `isConnectionLost` recognises it.
    pub message: String,
    pub sqlstate: Option<String>,
}

/*
 * The connection of generation `generation` ended. If that is still the live
 * session, close it the way a network error on a statement does (session,
 * cancel handle, tunnel — before the slot is released) and say what to tell
 * the WebView.
 *
 * Nothing to report when:
 * - it ended cleanly (`lost` is None): the app dropped it — disconnect,
 *   reconnect, quit;
 * - a connect or disconnect has run since (the generation moved on);
 * - the slot is already empty: a statement hit the dead socket first, and its
 *   "Connection lost:" error already told the WebView.
 *
 * Waiting for the session lock is short: whatever holds it is talking to the
 * same dead socket and fails at once.
 */
async fn on_session_closed(
    state: &PgState,
    generation: u64,
    lost: Option<tuplenest_driver_postgres::ConnectionLost>,
) -> Option<ConnectionLostEvent> {
    let lost = lost?;
    let mut slot = state.session.lock().await;
    if state.current_generation() != generation || slot.is_none() {
        return None;
    }
    *slot = None;
    if let Ok(mut c) = state.cancel.lock() {
        *c = None;
    }
    if let Ok(mut t) = state.tunnel.lock() {
        *t = None;
    }
    if let Ok(mut k) = state.live_key.lock() {
        *k = None;
    }
    drop(slot);
    tracing::warn!(
        component = "pg",
        sqlstate = lost.sqlstate.as_deref().unwrap_or(""),
        "session connection ended by the server or network"
    );
    Some(ConnectionLostEvent {
        generation,
        message: format!(
            "Connection lost: {} — the session was closed. Reconnect to continue; nothing was re-run.",
            lost.message
        ),
        sqlstate: lost.sqlstate,
    })
}

/// Waits on the session's connection in the background and tells the WebView
/// the moment it ends. No query is sent: the driver's connection task already
/// reads the socket, and the server's FATAL (57P01 on a terminate) or the
/// close itself is what wakes this. A network that vanishes without a FIN is
/// caught by the TCP keepalives the driver configures.
fn watch_session_close(
    app: tauri::AppHandle,
    generation: u64,
    watch: tuplenest_driver_postgres::CloseWatch,
) {
    tauri::async_runtime::spawn(async move {
        use tauri::{Emitter, Manager};
        let lost = watch.wait().await;
        let state = app.state::<PgState>();
        if let Some(event) = on_session_closed(&state, generation, lost).await {
            let _ = app.emit(CONNECTION_LOST_EVENT, event);
        }
    });
}

/// Stable, secret-free cache identity for a connection target.
fn cache_key_of(p: &PgParams) -> String {
    match p.engine() {
        Ok(Engine::Sqlite) => sqlite_cache_key(&p.database),
        _ => cache_key(&p.username, &p.host, p.port, &p.database),
    }
}

/// The metadata cache's (and history's) key for a saved profile.
pub fn record_cache_key(r: &tuplenest_workspace_store::ConnectionRecord) -> String {
    match Engine::parse(Some(&r.engine)) {
        Ok(Engine::Sqlite) => sqlite_cache_key(&r.database),
        _ => cache_key(&r.username, &r.host, r.port, &r.database),
    }
}

/// The metadata cache's key for one database as one user.
pub fn cache_key(username: &str, host: &str, port: u16, database: &str) -> String {
    format!("{username}@{host}:{port}/{database}")
}

/// A SQLite file's key: its path, marked so it can never equal a server's.
fn sqlite_cache_key(path: &str) -> String {
    format!("sqlite:{}", path.trim())
}

/// Do two paths name the same file? Equal text, or the same file once
/// resolved (`./a.db` and `/home/me/a.db`). A file that does not exist yet
/// is only ever equal to its own spelling.
fn same_file(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/*
 * May these parameters use this stored secret?
 *
 * The WebView names the secret by reference and also names the host, so a
 * compromised WebView could send a production profile's ref with
 * `host: "attacker"`, `tlsMode: "disabled"` — and a server asking for
 * cleartext auth would receive the password. The ref is honoured only when:
 *  - it was written in this app session (the password the user just typed
 *    into this form), or
 *  - it belongs to a saved profile for the same host, port, database and
 *    user — that profile's own connection.
 * Editing a saved profile's host without re-entering its password therefore
 * asks for the password again, which is exactly the case being prevented.
 */
/*
 * The SSH key passphrase is held to the same rule. It never leaves this
 * machine — it only decrypts the key file — but a saved profile's passphrase
 * would otherwise let a compromised WebView sign in with the user's key to an
 * SSH server of its choosing.
 */
fn authorize_secret(
    app: &crate::AppState,
    state: &PgState,
    params: &PgParams,
) -> Result<(), String> {
    if let Some(key) = params.secret_ref.as_deref() {
        if !may_use_secret(app, state, params, key, |r| {
            r.secret_ref.as_deref() == Some(key)
        })? {
            return Err("The saved password belongs to a different server or user. Enter the password again to use it here.".into());
        }
    }
    if let Some(key) = params.ssh.as_ref().and_then(SshParams::passphrase_key) {
        if !may_use_secret(app, state, params, key, |r| {
            saved_ssh(r).as_ref().and_then(SshParams::passphrase_key) == Some(key)
        })? {
            return Err("The saved SSH key passphrase belongs to a different connection. Enter the passphrase again to use it here.".into());
        }
    }
    Ok(())
}

/// Was `key` written this session, or does a saved profile that is exactly
/// this connection own it (`owns`)?
fn may_use_secret(
    app: &crate::AppState,
    state: &PgState,
    params: &PgParams,
    key: &str,
    owns: impl Fn(&tuplenest_workspace_store::ConnectionRecord) -> bool,
) -> Result<bool, String> {
    if state
        .fresh_secrets
        .lock()
        .map_err(|_| "secret lock poisoned")?
        .contains(key)
    {
        return Ok(true);
    }
    let profiles = app
        .store
        .lock()
        .map_err(|_| "store lock poisoned")?
        .connection_list()
        .map_err(|e| e.to_string())?;
    Ok(profiles
        .iter()
        .any(|r| owns(r) && profile_matches(r, params)))
}

/// A saved profile's SSH settings, or None (none, or a row that does not parse).
pub fn saved_ssh(r: &tuplenest_workspace_store::ConnectionRecord) -> Option<SshParams> {
    r.ssh_json
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|s| serde_json::from_str(s).ok())
}

/// Does this saved profile refer to the keychain entry `key` — as its
/// password, or as its SSH key's passphrase?
pub fn profile_owns_secret(r: &tuplenest_workspace_store::ConnectionRecord, key: &str) -> bool {
    r.secret_ref.as_deref() == Some(key)
        || saved_ssh(r).as_ref().and_then(SshParams::passphrase_key) == Some(key)
}

/*
 * Does `params` describe exactly this saved profile's connection?
 *
 * Not just where (host, port, database, user) but how: the TLS mode, the CA
 * file and the SSH hop. Matching only the address let a compromised WebView
 * keep a profile's host and send its password with `tlsMode: "disabled"`, or
 * through an SSH bastion of its own choosing, to a server that asks for
 * cleartext auth.
 */
pub fn profile_matches(r: &tuplenest_workspace_store::ConnectionRecord, p: &PgParams) -> bool {
    // A different engine is never the same connection; a SQLite profile is
    // its file, and nothing else about it means anything.
    let (Ok(theirs), Ok(ours)) = (Engine::parse(Some(&r.engine)), p.engine()) else {
        return false;
    };
    if theirs != ours {
        return false;
    }
    if ours == Engine::Sqlite {
        return same_file(&r.database, &p.database);
    }
    let tls = |m: Option<&str>| {
        m.filter(|m| !m.is_empty())
            .unwrap_or("verify-full")
            .to_string()
    };
    let ca = |c: Option<&str>| c.filter(|c| !c.trim().is_empty()).map(str::to_string);
    r.host == p.host
        && r.port == p.port
        && r.database == p.database
        && r.username == p.username
        && tls(Some(&r.tls_mode)) == tls(p.tls_mode.as_deref())
        && ca(r.tls_ca_path.as_deref()) == ca(p.tls_ca_path.as_deref())
        && SshParams::same_hop(saved_ssh(r).as_ref(), p.ssh.as_ref())
}

/*
 * A saved profile's environment and read-only flag win over the WebView's.
 *
 * Both came from the WebView alone, and they decide what is protected: prod
 * suppresses query text in history and writes the audit log; read-only is the
 * server-enforced seatbelt. When the connection is exactly a saved profile's,
 * the profile's tag is used, and read-only holds if either side asks for it.
 * An unsaved connection (the form being tested) keeps what it was given.
 */
fn with_profile_policy(app: &crate::AppState, mut params: PgParams) -> PgParams {
    let Ok(store) = app.store.lock() else {
        return params;
    };
    let Ok(profiles) = store.connection_list() else {
        return params;
    };
    // Every profile that is this connection, not the first one found. Two
    // profiles can point at the same database with different tags, and the
    // first in the list used to decide: a session opened from the one tagged
    // prod ran as dev in here — no audit row, its SQL kept in history —
    // while the window showed PRODUCTION.
    let matching: Vec<_> = profiles
        .iter()
        .filter(|r| profile_matches(r, &params))
        .collect();
    if matching.is_empty() {
        return params;
    }
    // The most protective tag among the profiles and what was asked for. The
    // backend cannot tell which of the profiles the window meant, so it takes
    // the one that protects most; the cost of being wrong that way is an
    // extra audit row.
    let strongest = matching
        .iter()
        .filter_map(|r| r.environment.as_deref())
        .chain(params.environment.as_deref())
        .max_by_key(|e| environment_rank(e))
        .map(str::to_owned);
    if strongest.is_some() {
        params.environment = strongest;
    }
    // Read-only holds if it was asked for, or if every profile this could be
    // is read-only. One writable profile for the same connection is a
    // legitimate way to connect, and cannot be told apart from here.
    params.read_only =
        Some(params.read_only.unwrap_or(false) || matching.iter().all(|r| r.read_only));
    params
}

/// How much an environment tag protects: prod most, an unknown tag least.
fn environment_rank(environment: &str) -> u8 {
    match environment {
        "prod" => 4,
        "staging" => 3,
        "test" => 2,
        "dev" => 1,
        _ => 0,
    }
}

pub(crate) fn resolve_password(secret_ref: &Option<String>) -> Result<Option<Secret>, String> {
    match secret_ref {
        None => Ok(None),
        Some(key) => KeychainStore::new()
            .get(&SecretRef::new(key.clone()))
            .map(Some)
            .map_err(|e| e.to_string()),
    }
}

/// The SSH key's passphrase from the keychain, if the profile has one. Off
/// the async workers, like the password: the keychain can stop on a prompt.
async fn resolve_passphrase(ssh: &SshParams) -> Result<Option<String>, String> {
    let key = ssh.passphrase_key().map(str::to_owned);
    let secret = tokio::task::spawn_blocking(move || resolve_password(&key))
        .await
        .map_err(|e| e.to_string())??;
    Ok(secret.map(|s| s.expose().to_owned()))
}

/// Flatten a DriverError into the string the frontend shows.
///
/// This used to be `e.to_string()`, and DriverError's Display is `{title}` —
/// so the driver would carefully collect the SQLSTATE, the server's message,
/// DETAIL, HINT and the constraint name, and this one line would throw all of
/// it away. An unmapped failure reached the user as the two words "Database
/// error", which is the least useful sentence a database tool can say.
///
/// Layout contract: the title stays on line one, alone. `isConnectionLost`
/// in the frontend matches a prefix of the first line, and the status bar
/// shows only the first line; everything below it is the full report for the
/// error box. All fields are sanitized upstream by design (no credentials).
/// A network-category failure means the session is gone. Close it (with its
/// cancel handle and tunnel, before the slot is released) and say "Connection
/// lost:", which the WebView recognises — it used to notice only on Run, so
/// a failed Commit or Begin left it showing a live session and an open
/// transaction that no longer existed.
fn lost_or_error(state: &PgState, slot: &mut Option<Session>, e: &DriverError) -> String {
    let msg = err_to_string(e);
    if !matches!(e.category, tuplenest_driver_api::ErrorCategory::Network) {
        return msg;
    }
    *slot = None;
    if let Ok(mut c) = state.cancel.lock() {
        *c = None;
    }
    if let Ok(mut t) = state.tunnel.lock() {
        *t = None;
    }
    if let Ok(mut k) = state.live_key.lock() {
        *k = None;
    }
    forget_session_context(state);
    tracing::warn!(
        component = "pg",
        "session marked broken after network error"
    );
    format!("Connection lost: {msg} — the session was closed. Reconnect to continue; nothing was re-run.")
}

/// ` [SQLSTATE 23505]` for PostgreSQL; SQLite's extended result code goes
/// in the same place under its own name: ` [SQLITE_CONSTRAINT_UNIQUE]`.
fn native_code_label(code: &str) -> String {
    if code.starts_with("SQLITE_") {
        format!(" [{code}]")
    } else {
        format!(" [SQLSTATE {code}]")
    }
}

pub(crate) fn err_to_string(e: &DriverError) -> String {
    let mut out = e.title.clone();
    if let Some(code) = &e.native_code {
        out.push_str(&native_code_label(code));
    }
    if let Some(msg) = &e.original_message {
        if msg != &e.title {
            out.push('\n');
            out.push_str(msg);
        }
    }
    if !e.explanation.is_empty() {
        out.push('\n');
        out.push_str(&e.explanation);
    }
    for action in &e.suggested_actions {
        out.push_str("\nTry: ");
        out.push_str(action);
    }
    out
}

/// The error form that is safe to WRITE TO DISK (query history).
///
/// Security review PRIV-01: `err_to_string` (what the user sees) includes the
/// server's `original_message` — which for a constraint violation is
/// `Detail: Key (email)=(alice@example.com) already exists.`, i.e. real row
/// values. Persisting that to `tuplenest.db` contradicted PRIVACY.md's promise
/// that row data is memory-only, and it happened even on prod connections.
///
/// This keeps only fields that cannot carry row values: the fixed title (a
/// hardcoded string from `normalize_error`), the SQLSTATE, and the category
/// enum. DETAIL/HINT/CONTEXT are deliberately dropped. The full report still
/// reaches the UI in memory via `err_to_string`; only the disk copy is reduced.
pub(crate) fn persisted_error(e: &DriverError) -> String {
    let mut s = e.title.clone();
    if let Some(code) = &e.native_code {
        s.push_str(&native_code_label(code));
    }
    if let Ok(cat) = serde_json::to_string(&e.category) {
        s.push_str(&format!(" ({})", cat.trim_matches('"')));
    }
    s
}

#[cfg(test)]
mod hostile_json_tests {
    use super::*;

    /// A stored row holds JSON cells exactly as the server sent them, so a
    /// json/jsonb value written by anyone with access to the database reaches
    /// the grid filter, copy and export, which re-read rows as `Value`s.
    /// Before serde_json 1.0.157 this row aborted the app (RUSTSEC-2026-0650).
    #[test]
    fn a_hostile_json_cell_is_not_matched_and_does_not_crash_the_filter() {
        let row = format!("[1, {}]", crate::nested_raw_value_json(100));
        assert!(row.len() < 1_000_000, "{}", row.len());
        assert!(!row_matches(&row, "1"));
        assert!(row_matches(r#"[1, {"a": 2}]"#, "1"));
    }
}

#[cfg(test)]
mod persisted_error_tests {
    use super::*;
    use tuplenest_driver_api::ErrorCategory;

    #[test]
    fn keeps_title_sqlstate_category_but_drops_row_values() {
        // The full display error carries the server DETAIL with a real value.
        let e = DriverError::new(ErrorCategory::ConstraintViolation, "Constraint violation")
            .with_native_code("23505")
            .with_original_message(
                "duplicate key value violates unique constraint \"users_email_key\"\n\
                 Detail: Key (email)=(alice@example.com) already exists.",
            );
        let disk = persisted_error(&e);
        assert_eq!(
            disk,
            "Constraint violation [SQLSTATE 23505] (constraint_violation)"
        );
        // The row value must NOT be in what we persist.
        assert!(
            !disk.contains("alice@example.com"),
            "row value leaked to disk: {disk}"
        );
        assert!(
            !disk.to_lowercase().contains("detail"),
            "DETAIL leaked to disk: {disk}"
        );
    }

    #[test]
    fn works_without_a_sqlstate() {
        let e = DriverError::new(ErrorCategory::Network, "Connection closed")
            .with_original_message("connection reset by peer to db.prod.internal");
        // No native_code; still no message body persisted.
        assert_eq!(persisted_error(&e), "Connection closed (network)");
    }
}

#[cfg(test)]
mod err_to_string_tests {
    use super::*;
    use tuplenest_driver_api::ErrorCategory;

    #[test]
    fn keeps_every_field_the_driver_collected() {
        let e = DriverError::new(ErrorCategory::ConstraintViolation, "Constraint violation")
            .with_native_code("23505")
            .with_original_message(
                "duplicate key value violates unique constraint \"books_pkey\"\n\
                 Detail: Key (id)=(1) already exists.\n\
                 On: table \"books\", constraint \"books_pkey\"",
            );
        let s = err_to_string(&e);
        assert!(
            s.starts_with("Constraint violation [SQLSTATE 23505]\n"),
            "{s}"
        );
        assert!(s.contains("duplicate key value"), "{s}");
        assert!(s.contains("Detail: Key (id)=(1) already exists."), "{s}");
        assert!(s.contains("constraint \"books_pkey\""), "{s}");
    }

    #[test]
    fn title_owns_the_first_line_alone() {
        // The status bar takes line one; the frontend's connection-lost check
        // matches a prefix of it. Multi-line messages must not leak into it.
        let e = DriverError::new(ErrorCategory::Syntax, "Syntax error")
            .with_native_code("42601")
            .with_original_message("syntax error at or near \"selct\"");
        let first = err_to_string(&e);
        let first = first.lines().next().unwrap();
        assert_eq!(first, "Syntax error [SQLSTATE 42601]");
    }

    #[test]
    fn no_duplicate_when_message_equals_title() {
        let e = DriverError::new(ErrorCategory::Network, "Connection closed")
            .with_original_message("Connection closed");
        assert_eq!(err_to_string(&e), "Connection closed");
    }

    #[test]
    fn suggested_actions_render_as_try_lines() {
        let e = DriverError::new(ErrorCategory::Network, "Connection closed")
            .with_original_message("connection reset by peer")
            .with_suggested_action("Reconnect and retry if the statement is safe to re-run");
        let s = err_to_string(&e);
        assert!(
            s.ends_with("Try: Reconnect and retry if the statement is safe to re-run"),
            "{s}"
        );
    }
}

/// Stores a password — or an SSH key's passphrase — in the OS keychain;
/// returns the opaque reference key. Besides `connection_save`, the ONLY
/// command that ever sees a secret, and it does not log it.
#[tauri::command]
pub fn pg_secret_save(
    app: tauri::State<'_, crate::AppState>,
    state: tauri::State<'_, PgState>,
    password: String,
    reuse_ref: Option<String>,
) -> Result<String, String> {
    // Only a ref written this session may be overwritten. A saved profile's
    // ref is never touched here: the password goes into a new entry, and
    // `connection_save` swaps it in (deleting the old one) when the profile
    // is saved. That keeps saved passwords out of reach of anything that can
    // call this command, and keeps the new password unbound — fresh — only
    // until its profile is saved.
    let reuse = reuse_ref.filter(|k| {
        !k.is_empty()
            && state
                .fresh_secrets
                .lock()
                .map(|s| s.contains(k))
                .unwrap_or(false)
    });
    let key = save_secret(password, reuse)?;
    // On disk too, so an entry whose profile is never saved can be removed
    // the next time the app starts: see `sweep_pending_secrets`.
    if let Ok(store) = app.store.lock() {
        remember_pending_secret(&store, &key);
    }
    state
        .fresh_secrets
        .lock()
        .map_err(|_| "secret lock poisoned")?
        .insert(key.clone());
    Ok(key)
}

/// The setting that lists keychain entries no saved profile owns yet.
const PENDING_SECRETS: &str = "pending_secret_refs";

/// Notes a keychain entry that was just written for a password in the form.
fn remember_pending_secret(store: &tuplenest_workspace_store::Store, key: &str) {
    let mut pending: Vec<String> = store
        .setting_get(PENDING_SECRETS)
        .ok()
        .flatten()
        .unwrap_or_default();
    if pending.iter().any(|k| k == key) {
        return;
    }
    pending.push(key.to_owned());
    if let Err(e) = store.setting_set(PENDING_SECRETS, &pending) {
        tracing::warn!(component = "credentials", error = %e, "could not note a pending secret");
    }
}

/// Removes keychain entries left by passwords that were typed and tested but
/// whose profile was never saved. Returns how many went.
///
/// Testing a connection stores the typed password in the keychain. Saving the
/// profile adopts that entry; closing the form, or the app, without saving
/// left it there for good — the keychain cannot be listed, so nothing could
/// find it again. Each entry is now written down when it is made. After the
/// next start, any that no saved profile refers to is deleted. An entry a
/// profile has adopted is kept.
///
/// Run after a start, not when the form closes: a password in the form may be
/// carrying a live, unsaved connection, and only a new start is certain to
/// have none.
///
/// **The store is not locked while the keychain is called.** A keychain call
/// can stop on a system prompt for as long as the user leaves it there: macOS
/// asks before one program touches an entry another made, and an unsigned
/// build can count as another program than the build before it. This used to
/// run inside the lock, before the window existed, and such a prompt left the
/// app with no window at all. It is now called from a background thread, and
/// holds the lock only to read the list and to write it back.
pub fn sweep_pending_secrets(
    store: &StdMutex<tuplenest_workspace_store::Store>,
    keychain: &dyn CredentialStore,
) -> usize {
    // Read: which noted entries does no profile own?
    let unowned: Vec<String> = {
        let Ok(store) = store.lock() else { return 0 };
        let pending: Vec<String> = match store.setting_get(PENDING_SECRETS) {
            Ok(Some(p)) => p,
            _ => return 0,
        };
        if pending.is_empty() {
            return 0;
        }
        // Without the profile list there is no telling which entries are owned.
        let Ok(profiles) = store.connection_list() else {
            return 0;
        };
        pending
            .into_iter()
            .filter(|key| !profiles.iter().any(|p| profile_owns_secret(p, key)))
            .collect()
    };

    // Delete, with the store free for everything else.
    let deleted: Vec<String> = unowned
        .into_iter()
        .filter(|key| keychain.delete(&SecretRef::new(key.clone())).is_ok())
        .collect();

    // Write back: drop what was deleted and what a profile has adopted. Read
    // again rather than reuse the first list — a password tested while the
    // keychain was being asked has added to it.
    let Ok(store) = store.lock() else {
        return deleted.len();
    };
    let pending: Vec<String> = store
        .setting_get(PENDING_SECRETS)
        .ok()
        .flatten()
        .unwrap_or_default();
    let profiles = store.connection_list().unwrap_or_default();
    let keep: Vec<String> = pending
        .into_iter()
        .filter(|key| {
            !deleted.contains(key) && !profiles.iter().any(|p| profile_owns_secret(p, key))
        })
        .collect();
    if let Err(e) = store.setting_set(PENDING_SECRETS, &keep) {
        tracing::warn!(component = "credentials", error = %e, "could not update the pending-secret list");
    }
    deleted.len()
}

fn save_secret(password: String, reuse_ref: Option<String>) -> Result<String, String> {
    let store = KeychainStore::new();
    // Reuse the ref the form already holds instead of minting a new keychain
    // entry every time. Previously each Test/connect of a typed password
    // created a fresh tn-secret-* entry that nothing referenced unless the
    // profile was later saved — orphans that accumulated forever, since the
    // keyring crate offers no way to enumerate and sweep them. Reusing bounds a
    // whole test-then-save session (or repeated tests while editing a profile)
    // to a single entry. (Security review CRED-01.)
    match reuse_ref.filter(|k| !k.is_empty()) {
        Some(key) => {
            let r = SecretRef::new(key.clone());
            store
                .replace(&r, Secret::new(password))
                .map_err(|e| e.to_string())?;
            Ok(key)
        }
        None => store
            .set(Secret::new(password))
            .map(|r| r.key().to_string())
            .map_err(|e| e.to_string()),
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestStageOut {
    name: String,
    passed: bool,
    duration_ms: u64,
    detail: Option<String>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestReportOut {
    server_version: Option<String>,
    stages: Vec<TestStageOut>,
}

fn stage_out(s: tuplenest_driver_api::TestStage) -> TestStageOut {
    TestStageOut {
        name: s.name,
        passed: matches!(s.status, tuplenest_driver_api::TestStageStatus::Passed),
        duration_ms: s.duration_ms,
        detail: s.detail,
    }
}

/// Staged connection test (E1.2): DNS → TCP → [ssh] via connection-core /
/// ssh-core, then auth + server version via the driver. Stops at the first
/// failure. With SSH configured the network probe targets the SSH host and
/// the driver connects through a temporary tunnel.
#[tauri::command]
pub async fn pg_test(
    app: tauri::State<'_, crate::AppState>,
    state: tauri::State<'_, PgState>,
    params: PgParams,
) -> Result<TestReportOut, String> {
    let params = params.for_engine()?;
    if params.engine()? == Engine::Sqlite {
        // A file: no network to probe, no tunnel, no password.
        let report = tuplenest_driver_api::DatabaseDriver::test(&SqliteDriver, params.to_config()?)
            .await
            .map_err(|e| err_to_string(&e))?;
        return Ok(TestReportOut {
            server_version: report.server_version,
            stages: report.stages.into_iter().map(stage_out).collect(),
        });
    }
    authorize_secret(&app, &state, &params)?;
    let (probe_host, probe_port) = match &params.ssh {
        Some(ssh) => (ssh.host.clone(), ssh.port),
        None => (params.host.clone(), params.port),
    };
    let probe = tuplenest_connection_core::probe(
        &probe_host,
        probe_port,
        std::time::Duration::from_secs(5),
    )
    .await;
    let mut stages: Vec<TestStageOut> = probe.stages.into_iter().map(stage_out).collect();

    if !probe.reachable {
        return Ok(TestReportOut {
            server_version: None,
            stages,
        });
    }

    // Optional SSH stage: open a throwaway tunnel, timed.
    let mut tunnel = None;
    if let Some(ssh) = &params.ssh {
        let passphrase = resolve_passphrase(ssh).await?;
        let started = std::time::Instant::now();
        match tuplenest_ssh_core::open_tunnel(ssh.tunnel_config(
            &params.host,
            params.port,
            passphrase,
        ))
        .await
        {
            Ok(t) => {
                stages.push(TestStageOut {
                    name: "ssh".into(),
                    passed: true,
                    duration_ms: started.elapsed().as_millis() as u64,
                    detail: Some(format!("{}@{}:{}", ssh.username, ssh.host, ssh.port)),
                });
                tunnel = Some(t);
            }
            Err(e) => {
                stages.push(TestStageOut {
                    name: "ssh".into(),
                    passed: false,
                    duration_ms: started.elapsed().as_millis() as u64,
                    detail: Some(e.to_string()),
                });
                return Ok(TestReportOut {
                    server_version: None,
                    stages,
                });
            }
        }
    }

    let config = match &tunnel {
        Some(t) => params.to_config_endpoint("127.0.0.1", t.local_port())?,
        None => params.to_config()?,
    };
    // The keychain can block — on a permission prompt, for as long as the
    // user takes — so it runs off the async workers.
    let secret_ref = params.secret_ref.clone();
    let password = tauri::async_runtime::spawn_blocking(move || resolve_password(&secret_ref))
        .await
        .map_err(|e| e.to_string())??;
    let report = PostgresDriver
        .test_with_password(&config, password.as_ref().map(|s| s.expose()))
        .await
        .map_err(|e| err_to_string(&e))?;
    stages.extend(report.stages.into_iter().map(|mut s| {
        // In the combined report the driver's "connect" stage is the
        // authenticated session open, i.e. the auth stage.
        if s.name == "connect" {
            s.name = "auth".into();
        }
        stage_out(s)
    }));
    Ok(TestReportOut {
        server_version: report.server_version,
        stages,
    })
}

/// What the backend settled on for a session it has just opened.
///
/// The window asks for an environment; the backend may decide on a more
/// protective one (see `with_profile_policy`). Reporting it back is what
/// keeps the two from disagreeing: the banner, the pill and the statement
/// guard in the window follow the same tag the audit log and history do.
#[derive(serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Connected {
    engine: Engine,
    environment: Option<String>,
    read_only: bool,
    /// Identifies this session in a later [`CONNECTION_LOST_EVENT`].
    generation: u64,
}

#[tauri::command]
pub async fn pg_connect(
    handle: tauri::AppHandle,
    app: tauri::State<'_, crate::AppState>,
    state: tauri::State<'_, PgState>,
    params: PgParams,
) -> Result<Connected, String> {
    let params = params.for_engine()?;
    authorize_secret(&app, &state, &params)?;
    let params = with_profile_policy(&app, params);
    let (params, timeout) = with_timeout_default(&app, params);
    let (session, tunnel) = open_session(&params).await?;
    install_session(handle, &state, &params, session, tunnel, timeout).await
}

/*
 * The statement timeout a session opens with: the connection's own when it
 * has one, else the default for its environment (Settings › General), else
 * the built-in one, so every query has a limit. On PostgreSQL the driver's
 * `SET statement_timeout` at connect, so the server cancels; on SQLite the
 * driver's own timer. After `with_profile_policy`, so the environment is
 * the saved profile's.
 */
fn with_timeout_default(app: &crate::AppState, mut params: PgParams) -> (PgParams, SessionTimeout) {
    let defaults: EnvTimeouts = RunSettings::load(&app.store).timeouts;
    let mut timeout = crate::run_settings::resolve(
        params.statement_timeout_ms,
        params.environment.as_deref(),
        &defaults,
    );
    // SQLite's limit is the driver's timer, not a server's, and it has no
    // "Run without timeout"; the error says so.
    timeout.sqlite = params.engine() == Ok(Engine::Sqlite);
    params.statement_timeout_ms = Some(timeout.ms);
    (params, timeout)
}

/// Opens the session `params` describe, on its engine.
async fn open_session(
    params: &PgParams,
) -> Result<(Session, Option<tuplenest_ssh_core::SshTunnel>), String> {
    if params.engine()? == Engine::Sqlite {
        let session = SqliteDriver
            .connect_concrete(params.to_config()?)
            .await
            .map_err(|e| err_to_string(&e))?;
        return Ok((session.into(), None));
    }
    // The keychain can block — on a permission prompt, for as long as the
    // user takes — so it runs off the async workers.
    let secret_ref = params.secret_ref.clone();
    let password = tauri::async_runtime::spawn_blocking(move || resolve_password(&secret_ref))
        .await
        .map_err(|e| e.to_string())??;

    // E1.2: with SSH configured, open the tunnel first and point the
    // driver at its local end. The tunnel lives as long as the session.
    let (tunnel, config) = match &params.ssh {
        Some(ssh) => {
            let passphrase = resolve_passphrase(ssh).await?;
            let tunnel = tuplenest_ssh_core::open_tunnel(ssh.tunnel_config(
                &params.host,
                params.port,
                passphrase,
            ))
            .await
            .map_err(|e| format!("SSH tunnel: {e}"))?;
            let config = params.to_config_endpoint("127.0.0.1", tunnel.local_port())?;
            (Some(tunnel), config)
        }
        None => (None, params.to_config()?),
    };

    let session = PostgresDriver
        .connect_concrete_with_password(config, password.as_ref().map(|s| s.expose()))
        .await
        .map_err(|e| err_to_string(&e))?;
    Ok((session.into(), tunnel))
}

/// Puts a freshly opened session in the slot, with everything that belongs
/// to it, and says what the backend settled on.
async fn install_session(
    handle: tauri::AppHandle,
    state: &PgState,
    params: &PgParams,
    mut session: Session,
    tunnel: Option<tuplenest_ssh_core::SshTunnel>,
    timeout: SessionTimeout,
) -> Result<Connected, String> {
    // Only PostgreSQL has a connection that can end by itself.
    let close_watch = match &mut session {
        Session::Postgres(s) => s.take_close_watch(),
        Session::Sqlite(_) => None,
    };
    let engine = session.engine();
    // Take the session slot first, then publish the new cancel handle. The
    // other order pointed Cancel at the new, idle backend while the old
    // session's query was still running (and still holding the lock).
    let mut slot = lock_session(state).await?;
    *slot = Some(session);
    // Under the lock, so the watch below can only ever act on this session.
    let generation = state.next_generation();
    if let Some(watch) = close_watch {
        watch_session_close(handle, generation, watch);
    }
    // All of it published before the slot is released: a metadata request
    // queued behind this connect must see the new cache key, not file the
    // new database's schema under the old profile's. The previous result
    // belongs to the old database; paging it now would show its rows.
    *state.cancel.lock().map_err(|_| "cancel lock poisoned")? =
        slot.as_ref().map(|s| s.cancel_handle());
    *state.tunnel.lock().map_err(|_| "tunnel lock poisoned")? = tunnel;
    *state.cache_key.lock().map_err(|_| "key lock poisoned")? = Some(cache_key_of(params));
    *state.live_key.lock().map_err(|_| "key lock poisoned")? = Some(cache_key_of(params));
    *state
        .connected_env
        .lock()
        .map_err(|_| "env lock poisoned")? = params.environment.clone();
    *state
        .session_timeout
        .lock()
        .map_err(|_| "timeout lock poisoned")? = timeout;
    state
        .timeout_unsure
        .store(false, std::sync::atomic::Ordering::SeqCst);
    forget_session_context(state);
    let old = state
        .result
        .lock()
        .map_err(|_| "result lock poisoned")?
        .take();
    drop(slot);
    if let Some(old) = old {
        drop(old);
        crate::trim::release_free_memory();
    }
    // A SQLite path is the user's file system: not written to the log.
    if engine == Engine::Postgres {
        tracing::info!(
            component = "pg",
            host = %params.host,
            db = %params.database,
            tunneled = params.ssh.is_some(),
            "session opened"
        );
    } else {
        tracing::info!(component = "pg", engine = engine.as_str(), "session opened");
    }
    Ok(Connected {
        engine,
        environment: params.environment.clone(),
        read_only: params.read_only.unwrap_or(false),
        generation,
    })
}

#[tauri::command]
pub async fn pg_disconnect(state: tauri::State<'_, PgState>) -> Result<(), String> {
    let mut slot = lock_session(&state).await?;
    *slot = None;
    // An intentional close: whatever the old session's watch sees from here
    // on is not news.
    state.next_generation();
    // Cleared while the session slot is still held. After it is released, a
    // reconnect waiting on the lock can install its own cancel handle and
    // tunnel — and a late clear here would drop them.
    *state.cancel.lock().map_err(|_| "cancel lock poisoned")? = None;
    let old = state
        .result
        .lock()
        .map_err(|_| "result lock poisoned")?
        .take();
    // Dropping the tunnel closes the SSH session.
    *state.tunnel.lock().map_err(|_| "tunnel lock poisoned")? = None;
    *state.live_key.lock().map_err(|_| "key lock poisoned")? = None;
    forget_session_context(&state);
    drop(slot);
    if let Some(old) = old {
        drop(old);
        crate::trim::release_free_memory();
    }
    tracing::info!(component = "pg", "session closed");
    Ok(())
}

fn json_to_param(v: serde_json::Value) -> tuplenest_driver_api::ParamValue {
    use tuplenest_driver_api::ParamValue as P;
    match v {
        serde_json::Value::Null => P::Null,
        serde_json::Value::Bool(b) => P::Bool(b),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                P::Int(i)
            } else {
                P::Float(n.as_f64().unwrap_or(0.0))
            }
        }
        serde_json::Value::String(s) => P::Text(s),
        other => P::Json(other),
    }
}

/// `Number.MAX_SAFE_INTEGER`: the largest integer a JavaScript number holds exactly.
const JS_MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// One cell as the JSON value the WebView receives, built as a tree.
///
/// This was the storing path (cell → `Value` → text). Rows are now written by
/// [`write_cell`] without the tree; this stays as the definition of the format
/// that one is tested against, byte for byte.
#[cfg(test)]
fn cell_to_json(cell: CellValue) -> serde_json::Value {
    match cell {
        CellValue::Null => serde_json::Value::Null,
        CellValue::Bool(b) => b.into(),
        // JavaScript numbers are doubles: past 2^53 an int8 is silently
        // rounded (9007199254740993 arrives as …992), in the grid, in exports
        // and in the WHERE of a row edit. Send those as exact text.
        CellValue::Int(i) if i.unsigned_abs() > JS_MAX_SAFE_INTEGER => i.to_string().into(),
        CellValue::Int(i) => i.into(),
        // JSON has no NaN or Infinity. Mapping them to null showed (and
        // exported) a real value as NULL; PostgreSQL's own spelling is exact.
        CellValue::Float(f) => serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .unwrap_or_else(|| {
                if f.is_nan() {
                    "NaN".into()
                } else if f > 0.0 {
                    "Infinity".into()
                } else {
                    "-Infinity".into()
                }
            }),
        CellValue::Text(t) => t.into(),
        CellValue::Bytes(b) => format!("\\x{}", hex(&b)).into(),
        CellValue::Json(v) => v.get().into(),
        CellValue::Other(o) => o.rendered.into(),
    }
}

/// Appends one cell to `out` as the JSON value the WebView receives.
///
/// The same bytes as serializing `cell_to_json(cell)`, without building the
/// `Value`: that was a 32-byte node per cell and a fresh `String` for every
/// text, bytea and big integer, all thrown away one line later.
fn write_cell(out: &mut Vec<u8>, cell: &CellValue) {
    match cell {
        CellValue::Null => out.extend_from_slice(b"null"),
        CellValue::Bool(true) => out.extend_from_slice(b"true"),
        CellValue::Bool(false) => out.extend_from_slice(b"false"),
        // JavaScript numbers are doubles: past 2^53 an int8 is silently
        // rounded (9007199254740993 arrives as …992), in the grid, in exports
        // and in the WHERE of a row edit. Send those as exact text. Digits and
        // a sign need no escaping.
        CellValue::Int(i) if i.unsigned_abs() > JS_MAX_SAFE_INTEGER => {
            out.push(b'"');
            write_json(out, i);
            out.push(b'"');
        }
        CellValue::Int(i) => write_json(out, i),
        // JSON has no NaN or Infinity. Mapping them to null showed (and
        // exported) a real value as NULL; PostgreSQL's own spelling is exact.
        CellValue::Float(f) if f.is_finite() => write_json(out, f),
        CellValue::Float(f) => out.extend_from_slice(if f.is_nan() {
            b"\"NaN\"".as_slice()
        } else if *f > 0.0 {
            b"\"Infinity\""
        } else {
            b"\"-Infinity\""
        }),
        // serde_json's own string writer, so escaping is its escaping.
        CellValue::Text(t) => write_json(out, t.as_str()),
        // `\x…` — the backslash escaped, hex digits as they are.
        CellValue::Bytes(b) => {
            out.reserve(b.len() * 2 + 5);
            out.extend_from_slice(b"\"\\\\x");
            push_hex(out, b);
            out.push(b'"');
        }
        // As a string holding the document, not as the document. Spliced in
        // as a value it was parsed by the page's `JSON.parse`, which rounds
        // numbers past 2^53, keeps one of a duplicated key, moves integer-like
        // keys to the front, and turns a JSON `null` into the same thing as a
        // SQL NULL. The text is what the server sent; it stays that.
        CellValue::Json(j) => write_json(out, j.get()),
        CellValue::Other(o) => write_json(out, o.rendered.as_str()),
    }
}

/// serde_json's compact form of one scalar, appended to `out`.
fn write_json<T: serde::Serialize + ?Sized>(out: &mut Vec<u8>, value: &T) {
    serde_json::to_writer(&mut *out, value).expect("numbers and strings always serialize");
}

/// Appends a row to `out` as a JSON array of its cells: `[1,"a",null]`.
pub(crate) fn write_row(out: &mut Vec<u8>, row: &[CellValue]) {
    out.push(b'[');
    for (i, cell) in row.iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        write_cell(out, cell);
    }
    out.push(b']');
}

/// Appends lowercase hex. No per-byte `format!`: that was one heap allocation
/// per byte, and a 5 MB bytea cost five million of them (measured 51× slower).
fn push_hex(out: &mut Vec<u8>, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    out.reserve(bytes.len() * 2);
    for b in bytes {
        out.push(DIGITS[(b >> 4) as usize]);
        out.push(DIGITS[(b & 0x0f) as usize]);
    }
}

#[cfg(test)]
fn hex(bytes: &[u8]) -> String {
    let mut out = Vec::new();
    push_hex(&mut out, bytes);
    String::from_utf8(out).expect("hex digits are ASCII")
}

/// Backend-held result of the last query: the WebView pages windows out of
/// this store (`pg_rows`) instead of receiving the full row set over IPC.
pub struct StoredResult {
    columns: Vec<(String, String)>,
    /// Each row kept as its finished JSON array (`[1,"a",null]`), so a page
    /// is the rows' bytes joined, not re-serialized. A `Vec<serde_json::Value>`
    /// cost 32 bytes per cell even for NULL, plus an allocation per string.
    /// The rows sit in deflated blocks of a few KB (the wide benchmark packs
    /// ~7x), and past 16 MB of those in RAM the rest go to an anonymous temp
    /// file — see `tuplenest_result_stream`.
    store: tuplenest_result_stream::RowStore,
    /// The last sort asked for — (column, descending) — and its row order.
    /// Kept so paging a sorted grid sorts once, not once per page.
    order: Option<(usize, bool, Vec<u32>)>,
    /// The last quick filter (lower-cased) and the rows it matches, in server
    /// order. Kept for the same reason as `order`: a filtered grid pages
    /// through it, and scanning the store once per page would be wasted work.
    filter: Option<(String, Vec<u32>)>,
    /// Cells the driver cut, or replaced by a placeholder, because they were
    /// too large (`ExecutionSummary::cells_truncated`). While any are here
    /// the rows are display text, and nothing exports or copies them.
    cells_truncated: u64,
}

/// How the grid wants its rows ordered.
#[derive(serde::Deserialize)]
pub struct SortSpec {
    column: usize,
    desc: bool,
}

impl StoredResult {
    /// The row order for `sort`, computed on first use.
    ///
    /// The rows stay where they are, in server order; a sorted page reads its
    /// 1,000 rows through this order, and the store groups them by block so
    /// each block is decompressed once per page. Rewriting the blocks in
    /// sorted order instead would make a sorted page as cheap as an unsorted
    /// one, but costs a second compressed copy (or an external merge) on
    /// every new sort — more memory and a slower first sort, to win
    /// milliseconds on later pages that are already fast.
    fn order_for(&mut self, sort: &SortSpec) -> Result<&[u32], String> {
        let fresh = matches!(&self.order, Some((c, d, _)) if *c == sort.column && *d == sort.desc);
        if !fresh {
            let numeric = self
                .columns
                .get(sort.column)
                .is_some_and(|(_, t)| crate::sort::is_numeric_type(t));
            // The order being replaced goes first, not after the new one is
            // built beside it.
            self.order = None;
            // One cell per row, parsed out of the row's text. Transient: only
            // the 4-byte indexes are kept.
            let mut keys: Vec<crate::sort::Key> = Vec::with_capacity(self.store.stored());
            self.store
                .for_each(|_, row| {
                    let cell = crate::sort::cell_at(row, sort.column);
                    keys.push(crate::sort::Key::of_column(cell, numeric));
                })
                .map_err(|e| e.to_string())?;
            let order = crate::sort::order(&keys, numeric, sort.desc);
            // One key per row, text keys each their own allocation: megabytes
            // on a full store, and nothing uses them after this.
            drop(keys);
            crate::trim::release_free_memory();
            self.order = Some((sort.column, sort.desc, order));
        }
        Ok(self
            .order
            .as_ref()
            .map(|(_, _, o)| o.as_slice())
            .unwrap_or(&[]))
    }

    /// The rows the quick filter `needle` (already lower-cased, not empty)
    /// matches, in server order, computed on first use.
    fn matches_for(&mut self, needle: &str) -> Result<&[u32], String> {
        let fresh = matches!(&self.filter, Some((n, _)) if n == needle);
        if !fresh {
            self.filter = None;
            let mut hits = Vec::new();
            self.store
                .for_each(|i, row| {
                    if row_matches(row, needle) {
                        hits.push(i as u32);
                    }
                })
                .map_err(|e| e.to_string())?;
            hits.shrink_to_fit();
            self.filter = Some((needle.to_owned(), hits));
        }
        Ok(self
            .filter
            .as_ref()
            .map(|(_, m)| m.as_slice())
            .unwrap_or(&[]))
    }

    /// Store indexes of view rows `[offset, offset + limit)`, where the view
    /// is the result sorted by `sort` and narrowed by `filter`. `None` when
    /// there is neither, and the view is the store itself.
    fn view_ids(
        &mut self,
        offset: usize,
        limit: usize,
        sort: Option<&SortSpec>,
        filter: Option<&str>,
    ) -> Result<Option<Vec<usize>>, String> {
        let slice = |ids: &[u32]| -> Vec<usize> {
            let start = offset.min(ids.len());
            let end = offset.saturating_add(limit).min(ids.len());
            ids[start..end].iter().map(|&i| i as usize).collect()
        };
        match (sort, filter) {
            (None, None) => Ok(None),
            (Some(sort), None) => Ok(Some(slice(self.order_for(sort)?))),
            (None, Some(needle)) => Ok(Some(slice(self.matches_for(needle)?))),
            (Some(sort), Some(needle)) => {
                // Membership as a bitmap, then the sorted order walked through
                // it: both cached orders are reused, nothing is sorted again.
                let mut keep = vec![false; self.store.stored()];
                for &i in self.matches_for(needle)? {
                    if let Some(k) = keep.get_mut(i as usize) {
                        *k = true;
                    }
                }
                Ok(Some(
                    self.order_for(sort)?
                        .iter()
                        .filter(|&&i| keep.get(i as usize) == Some(&true))
                        .skip(offset)
                        .take(limit)
                        .map(|&i| i as usize)
                        .collect(),
                ))
            }
        }
    }
}

/// A quick filter as the store compares it: trimmed and lower-cased, or none.
fn filter_needle(filter: Option<&str>) -> Option<String> {
    filter
        .map(str::trim)
        .filter(|f| !f.is_empty())
        .map(str::to_lowercase)
}

/// A cell as the grid shows it (`cellText`): NULL as `null`, text as it is,
/// numbers as JavaScript writes them, JSON compact.
fn display_text(v: &serde_json::Value) -> std::borrow::Cow<'_, str> {
    match v {
        serde_json::Value::Null => "null".into(),
        serde_json::Value::String(s) => s.as_str().into(),
        other => {
            let mut out = String::new();
            crate::export::js_json(&mut out, other, None);
            out.into()
        }
    }
}

/// Does any cell of a stored row contain `needle` (lower-cased), ignoring
/// case? Compared against the text the grid shows, so what matches is what
/// the user can see in the row.
pub(crate) fn row_matches(row: &str, needle: &str) -> bool {
    let Ok(cells) = serde_json::from_str::<Vec<serde_json::Value>>(row) else {
        return false;
    };
    cells.iter().any(|c| {
        let text = display_text(c);
        // Most cells are ASCII; lower-casing them needs no Unicode tables.
        if text.is_ascii() {
            text.to_ascii_lowercase().contains(needle)
        } else {
            text.to_lowercase().contains(needle)
        }
    })
}

/// Hard cap on rows kept for scrolling. A plain read stops at it on the
/// server (`QueryRequest::row_limit`) and the total is reported as unknown;
/// anything else (a write's RETURNING, EXPLAIN, SHOW…) is still drained and
/// counted, with the rows past the cap dropped and the result marked truncated.
///
/// 20,000: more than anyone scrolls through, and what a sort or a chart
/// walks every time it runs. It was 50,000; every row kept is decoded,
/// written, deflated and held, and a first sort holds a key per row besides.
const RESULT_STORE_CAP: usize = 20_000;

/// Hard cap on *memory* kept for scrolling, whichever comes first.
///
/// The row cap alone was not a memory bound, only a bound on rows: 100,000
/// rows of a `jsonb` column holding 10 MB documents is a terabyte, and nothing
/// stopped it. Wide rows are exactly the case where a user has no intuition
/// for how much they just asked for.
///
/// 128 MB of row text — counted uncompressed, as the rows were asked for,
/// not as they happen to pack: comfortably more than any result someone
/// reads. Compressed, and spilled to disk past 16 MB, it costs far less RAM.
const RESULT_STORE_BYTES: usize = 128 * 1024 * 1024;

/// Streams batches into a bounded RowStore.
struct StoreSink<'a> {
    inner: StdMutex<StoredResult>,
    /// The result the grid is paging now, which this one replaces — released
    /// by the first batch that carries rows. See `pg_query`.
    previous: Option<&'a StdMutex<Option<StoredResult>>>,
}

impl<'a> StoreSink<'a> {
    fn new(previous: Option<&'a StdMutex<Option<StoredResult>>>, cap: usize) -> Self {
        Self {
            inner: StdMutex::new(StoredResult {
                columns: Vec::new(),
                store: tuplenest_result_stream::RowStore::with_budget(cap, RESULT_STORE_BYTES),
                order: None,
                filter: None,
                cells_truncated: 0,
            }),
            previous,
        }
    }
}

#[async_trait]
impl BatchSink for StoreSink<'_> {
    fn wants_rows(&self) -> bool {
        self.inner
            .lock()
            .map(|i| !i.store.is_full())
            .unwrap_or(false)
    }

    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        let mut inner = self.inner.lock().expect("sink lock");
        // The driver names the columns from the first row, so a batch with
        // columns is a batch with rows: this statement returns a row set.
        if inner.columns.is_empty() && !batch.columns.is_empty() {
            inner.columns = batch
                .columns
                .iter()
                .map(|c| (c.name.clone(), c.db_type.clone()))
                .collect();
        }
        // That row set replaces the grid's, so the old one goes now, before a
        // row of the new one is stored, not when the stream ends. Taken under
        // its lock and freed after it. `try_lock`, because a first sort of
        // the old result can hold that lock for a few hundred milliseconds
        // and the stream should not stand still for it: the next batch asks
        // again (and finds nothing to take every time after the first).
        if !batch.columns.is_empty() {
            let old = self
                .previous
                .and_then(|p| p.try_lock().ok().and_then(|mut slot| slot.take()));
            if let Some(old) = old {
                drop(old);
                crate::trim::release_free_memory();
            }
        }
        let mut buf = Vec::new();
        for row in batch.rows {
            // Past the cap the row is only counted. Converting it first was
            // all the work of storing it, for a row thrown away (a 1M-row
            // query converted 900k rows it then dropped).
            if inner.store.is_full() {
                inner.store.skip();
                continue;
            }
            // Each cell is written straight into one reused buffer, which the
            // store copies into its open block.
            buf.clear();
            write_row(&mut buf, &row);
            let text = std::str::from_utf8(&buf).expect("serde_json writes UTF-8");
            inner.store.push(text);
        }
        Ok(())
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryResultOut {
    columns: Vec<ColumnOut>,
    /// Rows seen from the server (including any dropped past the cap).
    total_rows: u64,
    /// False when the read stopped at the cap with more rows on the server:
    /// `total_rows` is then the cap, a lower bound, not the total.
    total_known: bool,
    /// Rows available for paging via `pg_rows`.
    stored_rows: usize,
    truncated: bool,
    rows_affected: Option<u64>,
    elapsed_ms: u64,
    /// Cells shown cut or as a placeholder because they were too large:
    /// display text, not the data. The grid says so and does not edit them.
    cells_truncated: u64,
    /// The disk refused part of the result (spill file): the store kept the
    /// rows before that and stopped, so the result is partial.
    spill_failed: bool,
    /// A detached run's rows (the first page of them), handed back inline
    /// because they were never put where `pg_rows` could page them.
    #[serde(skip_serializing_if = "Option::is_none")]
    rows: Option<Box<serde_json::value::RawValue>>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ColumnOut {
    name: String,
    db_type: String,
}

/// Does this statement opt out of query history? A `-- tuplenest:no-history`
/// line comment anywhere in the SQL suppresses the history row (e.g. before a
/// `ALTER ROLE … PASSWORD …`). It does NOT suppress the prod audit log — that
/// is an accountability record and must not be silenceable by a comment.
pub(crate) fn opts_out_of_history(sql: &str) -> bool {
    sql.to_ascii_lowercase().contains("tuplenest:no-history")
}

/// Best-effort redaction of secret literals before SQL is written to disk.
///
/// `tuplenest_telemetry::redact_text` already handles `password=…` and
/// connection-string URLs, but SQL's own shapes use a keyword, then
/// whitespace, then a literal (`PASSWORD 'x'`, `IDENTIFIED BY 'x'`,
/// `ENCRYPTED PASSWORD 'x'`), or pass the secret to a function
/// (`crypt('x', …)`, `pgp_sym_decrypt(col, 'key')`). This scrubs those, then
/// defers to redact_text.
///
/// The literal is read the way PostgreSQL reads it. Looking for the next
/// quote character was not enough: `'it''s-secret'` ended at the doubled
/// quote and left `s-secret` in the file, and `$$secret$$`, `E'secret'` and a
/// comment between the keyword and the literal were not recognised at all.
///
/// Still best-effort, not a guarantee: a secret passed some other way — a
/// bind parameter is the right one — is not seen here. On a production
/// connection the statement is always written to the audit log, so this is
/// the only thing standing between a typed password and that file.
///
/// Audit TN-037: SQL can also sit inside a literal — a `DO $$ … $$` or
/// function body, or the string given to `EXECUTE` — where a password is
/// written `PASSWORD ''x''`. A literal that is not itself a secret is read
/// again as SQL (its quoting undone), and `format('… PASSWORD %L', 'x')`,
/// whose secret is a later argument, has every argument after the format
/// string scrubbed. Crypto-function calls are only recognised at the top
/// level: inside a string, `crypt('x')` is as likely to be prose.
pub(crate) fn redact_sql(sql: &str) -> String {
    tuplenest_telemetry::redact_text(&scrub_sql(sql, 0))
}

/// How deep literals inside literals are read again as SQL. Past this, a
/// literal is hidden whole: more is hidden, not less.
const MAX_LITERAL_DEPTH: usize = 16;

/// After these words a literal is a secret.
const SECRET_MARKERS: [&str; 2] = ["password", "identified by"];

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `redact_sql` without the telemetry pass; `depth` is how many literals
/// `sql` is nested in.
fn scrub_sql(sql: &str, depth: usize) -> String {
    // Inside a call to one of these, every literal is treated as one: the
    // password or key is an argument, and which argument varies.
    const FUNCTIONS: [&str; 11] = [
        "pgp_sym_encrypt_bytea",
        "pgp_sym_decrypt_bytea",
        "pgp_sym_encrypt",
        "pgp_sym_decrypt",
        "pgp_pub_decrypt",
        "encrypt_iv",
        "decrypt_iv",
        "encrypt",
        "decrypt",
        "crypt",
        "hmac",
    ];
    let bytes = sql.as_bytes();
    let lower = sql.to_ascii_lowercase();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    'scan: while i < sql.len() {
        let starts_word = i == 0 || !is_word_byte(bytes[i - 1]);
        if starts_word {
            for m in SECRET_MARKERS {
                if !lower[i..].starts_with(m) {
                    continue;
                }
                let at = skip_trivia(sql, i + m.len());
                if let Some((open, end)) = literal_at(sql, at) {
                    out.push_str(&sql[i..open]);
                    push_redacted(&mut out, &sql[open..end]);
                    i = end;
                    continue 'scan;
                }
            }
            // `format('… PASSWORD %L', 'x')`: the secret is a later argument.
            if lower[i..].starts_with("format") {
                let paren = skip_trivia(sql, i + "format".len());
                if bytes.get(paren) == Some(&b'(') {
                    let first = skip_trivia(sql, paren + 1);
                    if let Some((_, end)) = literal_at(sql, first) {
                        if formats_a_secret(&sql[first..end]) {
                            out.push_str(&sql[i..first]);
                            push_literal(&mut out, &sql[first..end], depth);
                            i = push_args_redacted(sql, end, &mut out);
                            continue 'scan;
                        }
                    }
                }
            }
            for f in FUNCTIONS {
                if depth > 0 || !lower[i..].starts_with(f) {
                    continue;
                }
                let paren = skip_trivia(sql, i + f.len());
                if bytes.get(paren) != Some(&b'(') {
                    continue;
                }
                out.push_str(&sql[i..=paren]);
                i = push_args_redacted(sql, paren + 1, &mut out);
                continue 'scan;
            }
        }
        // Anything else is copied as it is, comments included. A literal is
        // copied with any secret set by the SQL inside it scrubbed.
        let after_trivia = skip_trivia(sql, i);
        if after_trivia > i {
            out.push_str(&sql[i..after_trivia]);
            i = after_trivia;
        } else if let Some((_, end)) = literal_at(sql, i) {
            push_literal(&mut out, &sql[i..end], depth);
            i = end;
        } else {
            let ch = sql[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// Copies the arguments of a call that starts at `i` (just past its `(`),
/// every literal among them redacted. Returns the index past its `)`.
fn push_args_redacted(sql: &str, mut i: usize, out: &mut String) -> usize {
    let bytes = sql.as_bytes();
    let mut depth = 1;
    while i < sql.len() && depth > 0 {
        let after_trivia = skip_trivia(sql, i);
        if after_trivia > i {
            out.push_str(&sql[i..after_trivia]);
            i = after_trivia;
        } else if let Some((open, end)) = literal_at(sql, i) {
            out.push_str(&sql[i..open]);
            push_redacted(out, &sql[open..end]);
            i = end;
        } else {
            match bytes[i] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            let ch = sql[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    i
}

/// A string literal's text, as PostgreSQL reads it.
struct Unquoted<'a> {
    /// `'`, `E'`, `U&'` or `$tag$`.
    open: &'a str,
    /// The closing quote or tag; empty when the literal is not closed.
    close: &'a str,
    text: String,
    dollar: bool,
}

/// Undoes the quoting of a literal `literal_at` found: `''` (and `\'` in an
/// `E'…'` string) become `'`; other backslash escapes are kept as they are.
/// `None` for a `"…"` identifier.
fn unquote(literal: &str) -> Option<Unquoted<'_>> {
    if let Some(rest) = literal.strip_prefix('$') {
        let tag = &literal[..rest.find('$')? + 2];
        let closed = literal.len() >= 2 * tag.len() && literal.ends_with(tag);
        let body_end = if closed {
            literal.len() - tag.len()
        } else {
            literal.len()
        };
        return Some(Unquoted {
            open: tag,
            close: if closed { tag } else { "" },
            text: literal[tag.len()..body_end].to_owned(),
            dollar: true,
        });
    }
    let q = literal.find('\'')?;
    if literal[..q].contains('"') {
        return None;
    }
    let escapes = matches!(literal.as_bytes().first(), Some(b'e' | b'E'));
    let mut text = String::new();
    let mut closed = false;
    let mut chars = literal[q + 1..].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if escapes => match chars.next() {
                Some('\'') => text.push('\''),
                Some(n) => {
                    text.push('\\');
                    text.push(n);
                }
                None => text.push('\\'),
            },
            '\'' if chars.peek() == Some(&'\'') => {
                chars.next();
                text.push('\'');
            }
            '\'' => {
                closed = true;
                break;
            }
            _ => text.push(c),
        }
    }
    Some(Unquoted {
        open: &literal[..=q],
        close: if closed { "'" } else { "" },
        text,
        dollar: false,
    })
}

/// A literal that is not itself a secret, copied with any secret set by the
/// SQL inside it scrubbed. Copied byte for byte when there is none.
fn push_literal(out: &mut String, literal: &str, depth: usize) {
    let Some(u) = unquote(literal) else {
        out.push_str(literal);
        return;
    };
    let inner = if depth >= MAX_LITERAL_DEPTH {
        "[REDACTED]".to_owned()
    } else {
        scrub_sql(&u.text, depth + 1)
    };
    if inner == u.text {
        out.push_str(literal);
        return;
    }
    out.push_str(u.open);
    if u.dollar {
        out.push_str(&inner);
    } else {
        out.push_str(&inner.replace('\'', "''"));
    }
    out.push_str(u.close);
}

/// Is this `format(…)` string one that puts a secret where an argument
/// goes — `PASSWORD` (or `IDENTIFIED BY`) followed by a `%` placeholder?
fn formats_a_secret(literal: &str) -> bool {
    let Some(u) = unquote(literal) else {
        return false;
    };
    let lower = u.text.to_ascii_lowercase();
    SECRET_MARKERS.iter().any(|m| {
        lower.match_indices(m).any(|(k, _)| {
            let starts_word = k == 0 || !is_word_byte(lower.as_bytes()[k - 1]);
            starts_word && lower.as_bytes().get(skip_trivia(&lower, k + m.len())) == Some(&b'%')
        })
    })
}

/// The index after any whitespace and comments at `i`. Block comments nest,
/// as PostgreSQL's do.
fn skip_trivia(sql: &str, mut i: usize) -> usize {
    let bytes = sql.as_bytes();
    loop {
        let rest = &sql[i..];
        if rest.starts_with("--") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let (mut depth, mut k) = (1, i + 2);
            while k < bytes.len() && depth > 0 {
                if bytes[k..].starts_with(b"/*") {
                    depth += 1;
                    k += 2;
                } else if bytes[k..].starts_with(b"*/") {
                    depth -= 1;
                    k += 2;
                } else {
                    k += 1;
                }
            }
            // Either the end of the text or just past an ASCII `*/`.
            i = k.min(bytes.len());
        } else if bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        } else {
            return i;
        }
    }
}

/// If a literal starts at `i`, where its opening quote is and where it ends.
///
/// `'…'` with doubled quotes, `E'…'` with backslash escapes, `U&'…'`, `"…"`
/// and `$tag$…$tag$`. An unterminated literal runs to the end of the text:
/// when in doubt, more is hidden, not less.
fn literal_at(sql: &str, i: usize) -> Option<(usize, usize)> {
    let bytes = sql.as_bytes();
    let (open, escapes) = match (bytes.get(i)?, bytes.get(i + 1), bytes.get(i + 2)) {
        (b'e' | b'E', Some(b'\''), _) => (i + 1, true),
        (b'u' | b'U', Some(b'&'), Some(b'\'')) => (i + 2, false),
        (b'\'' | b'"' | b'$', _, _) => (i, false),
        _ => return None,
    };
    let quote = bytes[open];
    if quote == b'$' {
        // `$tag$`: a tag is letters, digits and underscores, and may be empty.
        let tag_end = open + 1 + sql[open + 1..].find('$')?;
        let tag = &sql[open..=tag_end];
        if !tag[1..tag.len() - 1]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return None;
        }
        let end = sql[tag_end + 1..]
            .find(tag)
            .map_or(sql.len(), |k| tag_end + 1 + k + tag.len());
        return Some((open, end));
    }
    let mut k = open + 1;
    while k < bytes.len() {
        // A backslash escape (in an E'…' string) or a doubled quote: two
        // bytes that are part of the literal, not its end.
        let escaped = escapes && bytes[k] == b'\\';
        let doubled = bytes[k] == quote && bytes.get(k + 1) == Some(&quote);
        if escaped || doubled {
            k += 2;
        } else if bytes[k] == quote {
            return Some((open, k + 1));
        } else {
            k += 1;
        }
    }
    Some((open, sql.len()))
}

/// `literal` with its contents replaced, keeping its quoting so the statement
/// still reads as SQL.
fn push_redacted(out: &mut String, literal: &str) {
    if let Some(rest) = literal.strip_prefix('$') {
        let tag = &literal[..=rest.find('$').map_or(0, |k| k + 1)];
        out.push_str(tag);
        out.push_str("[REDACTED]");
        out.push_str(tag);
    } else {
        let quote = &literal[..1];
        out.push_str(quote);
        out.push_str("[REDACTED]");
        out.push_str(quote);
    }
}

#[cfg(test)]
mod redact_sql_tests {
    use super::*;

    #[test]
    fn scrubs_create_role_password_literal() {
        let out = redact_sql("CREATE ROLE app PASSWORD 'hunter2'");
        assert!(!out.contains("hunter2"), "{out}");
        assert!(out.contains("PASSWORD '[REDACTED]'"), "{out}");
    }

    #[test]
    fn scrubs_alter_user_and_identified_by() {
        assert!(!redact_sql("ALTER USER x PASSWORD 'p@ss'").contains("p@ss"));
        assert!(!redact_sql("... IDENTIFIED BY \"sekret\"").contains("sekret"));
    }

    // Audit TN-013: every spelling PostgreSQL accepts for the literal. The
    // values are made up; `planted` is the text that must not survive.
    #[test]
    fn scrubs_the_whole_literal_however_it_is_quoted() {
        for (sql, planted) in [
            ("ALTER ROLE app PASSWORD 'it''s-secret-tail'", "secret-tail"),
            ("ALTER ROLE app PASSWORD $$dollar-secret$$", "dollar-secret"),
            (
                "ALTER ROLE app PASSWORD $pw$tagged-secret$pw$",
                "tagged-secret",
            ),
            ("ALTER ROLE app PASSWORD E'escape\\'-secret'", "-secret"),
            (
                "ALTER ROLE app PASSWORD e'lower-escape-secret'",
                "lower-escape-secret",
            ),
            (
                "ALTER ROLE app PASSWORD U&'unicode-secret'",
                "unicode-secret",
            ),
            (
                "ALTER ROLE app PASSWORD /* c */ 'comment-secret'",
                "comment-secret",
            ),
            (
                "ALTER ROLE app PASSWORD /* a /* b */ c */ 'nested-secret'",
                "nested-secret",
            ),
            (
                "ALTER ROLE app PASSWORD -- why\n 'line-comment-secret'",
                "line-comment-secret",
            ),
            (
                "ALTER ROLE app PASSWORD\n\t'newline-secret'",
                "newline-secret",
            ),
            (
                "ALTER ROLE app WITH ENCRYPTED PASSWORD 'encrypted-secret' VALID UNTIL 'infinity'",
                "encrypted-secret",
            ),
            ("CREATE USER u IDENTIFIED BY 'mysql-secret'", "mysql-secret"),
            (
                "ALTER ROLE app PASSWORD 'never-closed-secret",
                "never-closed-secret",
            ),
            (
                "ALTER ROLE app PASSWORD $$never-closed-dollar",
                "never-closed-dollar",
            ),
            (
                "ALTER ROLE \"näme\" PASSWORD 'sécret-ünïcode'",
                "sécret-ünïcode",
            ),
            (
                "alter role a password 'one-secret'; alter role b password 'two-secret'",
                "two-secret",
            ),
        ] {
            let out = redact_sql(sql);
            assert!(
                !out.contains(planted),
                "{sql:?} left {planted:?} in {out:?}"
            );
            assert!(out.contains("[REDACTED]"), "{sql:?} -> {out:?}");
        }
    }

    #[test]
    fn keeps_the_statement_readable_around_the_literal() {
        assert_eq!(
            redact_sql("ALTER ROLE app PASSWORD 'it''s' VALID UNTIL '2030-01-01'"),
            "ALTER ROLE app PASSWORD '[REDACTED]' VALID UNTIL '2030-01-01'"
        );
        assert_eq!(
            redact_sql("ALTER ROLE app PASSWORD $pw$x$pw$;"),
            "ALTER ROLE app PASSWORD $pw$[REDACTED]$pw$;"
        );
        assert_eq!(
            redact_sql("ALTER ROLE app PASSWORD /* c */ E'x'"),
            "ALTER ROLE app PASSWORD /* c */ E'[REDACTED]'"
        );
    }

    #[test]
    fn scrubs_secrets_passed_to_crypto_functions() {
        for (sql, planted) in [
            ("SELECT crypt('hunter2', gen_salt('bf'))", "hunter2"),
            (
                "UPDATE u SET pw = crypt ( 'spaced-secret' , pw )",
                "spaced-secret",
            ),
            (
                "SELECT pgp_sym_decrypt(card, 'aes-key-123') FROM cards",
                "aes-key-123",
            ),
            (
                "SELECT pgp_sym_encrypt('4111 1111', $k$dollar-key$k$)",
                "dollar-key",
            ),
            (
                "SELECT encode(hmac('payload', 'hmac-key', 'sha256'), 'hex')",
                "hmac-key",
            ),
            ("SELECT decrypt(data, 'raw-key'::bytea, 'aes')", "raw-key"),
            (
                "SELECT pgp_sym_decrypt(col, coalesce(k, 'fallback-key')) FROM t",
                "fallback-key",
            ),
        ] {
            let out = redact_sql(sql);
            assert!(
                !out.contains(planted),
                "{sql:?} left {planted:?} in {out:?}"
            );
        }
        // The call is still recognisable, and what follows it is untouched.
        assert_eq!(
            redact_sql("SELECT crypt('a', gen_salt('bf')), name FROM t WHERE x = 'kept'"),
            "SELECT crypt('[REDACTED]', gen_salt('[REDACTED]')), name FROM t WHERE x = 'kept'"
        );
    }

    #[test]
    fn does_not_redact_what_is_not_a_secret() {
        for sql in [
            "SELECT * FROM users WHERE id = 1",
            "SELECT password_hash, passwords FROM users",
            "ALTER ROLE app PASSWORD NULL",
            "SELECT 'the word password is here' AS note",
            "SELECT 1 -- change the password 'later'",
            "SELECT 'call crypt(''x'') some time' AS note",
            "SELECT decrypted, encrypt_count, mycrypt('visible') FROM t",
            "SELECT $$ the word password, in a body $$",
            "COMMENT ON COLUMN users.password IS 'bcrypt hash'",
            // TN-037: literals are read again as SQL, and left byte for byte
            // when there is nothing in them to scrub.
            "DO $$ BEGIN RAISE NOTICE 'hello, it''s %', now(); END $$",
            "DO $$ BEGIN PERFORM password FROM users WHERE id = 1; END $$",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS $fn$ SELECT 1 $fn$",
            "SELECT format('%s has %L', name, 'it''s') FROM t",
            "SELECT format('password reset for %s', name) FROM t",
            "SELECT E'it\\'s a \\n line', U&'d\\0061t\\+000061'",
            "DO $$ BEGIN EXECUTE 'SELECT ''password'' AS word'; END $$",
            "",
        ] {
            assert_eq!(redact_sql(sql), sql, "{sql:?}");
        }
    }

    // Audit TN-037: SQL inside a literal — a DO or function body, or the
    // string given to EXECUTE — is SQL too.
    #[test]
    fn scrubs_a_password_set_from_inside_a_do_block() {
        for (sql, planted) in [
            (
                "DO $$ BEGIN EXECUTE 'ALTER ROLE app PASSWORD ''do-secret'''; END $$",
                "do-secret",
            ),
            (
                "DO $body$ BEGIN ALTER ROLE app PASSWORD 'static-secret'; END $body$",
                "static-secret",
            ),
        ] {
            let out = redact_sql(sql);
            assert!(
                !out.contains(planted),
                "{sql:?} left {planted:?} in {out:?}"
            );
        }
    }

    #[test]
    fn scrubs_passwords_nested_in_literals() {
        for (sql, planted) in [
            ("SELECT $$ password 'inside-a-body' $$", "inside-a-body"),
            // Two levels of EXECUTE: the quotes double at each.
            (
                "DO $$ BEGIN EXECUTE 'EXECUTE ''ALTER ROLE a PASSWORD ''''deep-secret'''''''; END $$",
                "deep-secret",
            ),
            // A doubled quote inside the secret itself.
            (
                "DO $$ BEGIN EXECUTE 'ALTER ROLE a PASSWORD ''it''''s-tail'''; END $$",
                "s-tail",
            ),
            // E'' strings, outside and inside.
            (
                "DO $$ BEGIN EXECUTE E'ALTER ROLE a PASSWORD \\'e-secret\\''; END $$",
                "e-secret",
            ),
            (
                "DO $$ BEGIN EXECUTE E'ALTER ROLE a PASSWORD ''e-doubled-secret'''; END $$",
                "e-doubled-secret",
            ),
            (
                "DO $$ BEGIN EXECUTE 'ALTER ROLE a PASSWORD E''inner-e-secret'''; END $$",
                "inner-e-secret",
            ),
            // Not a DO block: a plain string holding the statement.
            (
                "SELECT 'ALTER ROLE a PASSWORD ''string-secret'''",
                "string-secret",
            ),
            // $fn$ tags, and one dollar body inside another.
            (
                "CREATE FUNCTION f() RETURNS void LANGUAGE plpgsql AS $fn$ BEGIN ALTER ROLE a PASSWORD 'fn-secret'; END $fn$",
                "fn-secret",
            ),
            (
                "DO $outer$ BEGIN EXECUTE $q$ALTER ROLE a PASSWORD 'q-secret'$q$; END $outer$",
                "q-secret",
            ),
            (
                "DO $$ BEGIN EXECUTE 'ALTER ROLE a PASSWORD $p$tagged-inner$p$'; END $$",
                "tagged-inner",
            ),
            // The secret is a later argument to format().
            (
                "DO $$ BEGIN EXECUTE format('ALTER ROLE %I PASSWORD %L', 'app', 'fmt-secret'); END $$",
                "fmt-secret",
            ),
            (
                "SELECT format('ALTER ROLE app WITH PASSWORD %L', 'fmt-top-secret')",
                "fmt-top-secret",
            ),
            (
                "DO $$ BEGIN EXECUTE FORMAT ( E'ALTER ROLE app PASSWORD %s' , quote_literal('fmt-q-secret')); END $$",
                "fmt-q-secret",
            ),
            (
                "DO $$ BEGIN EXECUTE format($f$ALTER ROLE app PASSWORD %1$L$f$, 'fmt-dollar-secret'); END $$",
                "fmt-dollar-secret",
            ),
            // A PASSWORD word in a comment or a column name does not stop
            // the rest of the body from being read.
            (
                "DO $$ BEGIN -- rotate the password\n EXECUTE 'ALTER ROLE a PASSWORD ''after-comment-secret'''; END $$",
                "after-comment-secret",
            ),
            (
                "DO $$ BEGIN /* password */ EXECUTE 'ALTER ROLE a PASSWORD ''after-block-secret'''; END $$",
                "after-block-secret",
            ),
            (
                "DO $$ BEGIN PERFORM password FROM t; EXECUTE 'ALTER ROLE a PASSWORD ''after-column-secret'''; END $$",
                "after-column-secret",
            ),
            (
                "DO $$ BEGIN EXECUTE 'ALTER ROLE a PASSWORD ''unclosed-inner-secret; END $$",
                "unclosed-inner-secret",
            ),
        ] {
            let out = redact_sql(sql);
            assert!(
                !out.contains(planted),
                "{sql:?} left {planted:?} in {out:?}"
            );
            assert!(out.contains("[REDACTED]"), "{sql:?} -> {out:?}");
        }
    }

    #[test]
    fn keeps_a_do_block_readable_around_the_secret() {
        assert_eq!(
            redact_sql("DO $$ BEGIN EXECUTE 'ALTER ROLE app PASSWORD ''x'''; END $$"),
            "DO $$ BEGIN EXECUTE 'ALTER ROLE app PASSWORD ''[REDACTED]'''; END $$"
        );
        assert_eq!(
            redact_sql(
                "DO $$ BEGIN PERFORM password FROM t; -- password\n ALTER ROLE a PASSWORD 'x'; RAISE NOTICE 'done'; END $$"
            ),
            "DO $$ BEGIN PERFORM password FROM t; -- password\n ALTER ROLE a PASSWORD '[REDACTED]'; RAISE NOTICE 'done'; END $$"
        );
        // Every argument after the format string goes, the role name too:
        // which one holds the secret is not worked out.
        assert_eq!(
            redact_sql("SELECT format('ALTER ROLE %I PASSWORD %L', 'app', 'x'), 'kept'"),
            "SELECT format('ALTER ROLE %I PASSWORD %L', '[REDACTED]', '[REDACTED]'), 'kept'"
        );
    }

    #[test]
    fn deeply_nested_bodies_are_hidden_not_followed() {
        let tags: Vec<String> = (0..500).map(|n| format!("$t{n}$")).collect();
        let sql = format!(
            "{}ALTER ROLE a PASSWORD 'deepest-secret'{}",
            tags.concat(),
            tags.iter().rev().cloned().collect::<String>()
        );
        let out = redact_sql(&sql);
        assert!(!out.contains("deepest-secret"), "{out}");
    }

    #[test]
    fn never_panics_on_hostile_text() {
        for sql in [
            "password",
            "password '",
            "password $",
            "password $a",
            "password E",
            "password U&",
            "crypt(",
            "crypt('",
            "crypt((((",
            "/* password 'x",
            "pässwörd 'x' password 'ÿ",
            "password\u{0}'x'",
            "$$$$ password $$ 'x'",
            "DO $$ '",
            "'password ''",
            "E'\\",
            "E'password \\",
            "format(",
            "format('password %",
            "format('password %', ",
            "$a$ $b$ password $c$",
            "'é''password ''ü",
        ] {
            let _ = redact_sql(sql);
        }
    }

    #[test]
    fn defers_to_telemetry_for_kv_and_urls() {
        assert!(!redact_sql("copy from 'postgresql://u:pw@h/db'").contains("pw"));
    }

    #[test]
    fn leaves_ordinary_sql_alone() {
        let sql = "SELECT * FROM users WHERE id = 1";
        assert_eq!(redact_sql(sql), sql);
    }

    #[test]
    fn no_history_directive_detected_case_insensitively() {
        assert!(opts_out_of_history(
            "-- TupleNest:No-History\nALTER ROLE x PASSWORD 'y'"
        ));
        assert!(!opts_out_of_history("SELECT 1"));
    }
}

/// How a failed statement is recorded in history: `cancelled` only when it
/// was cancelled.
///
/// This was a search for the letters "cancel" anywhere in the error's text.
/// A statement stopped by `statement_timeout` matched (the server's message
/// is "canceling statement due to statement timeout"), and so did a COMMIT
/// refused because its transaction had failed, whose explanation mentions
/// that a statement may have been cancelled. Both are errors.
pub(crate) fn history_status(e: &tuplenest_driver_api::DriverError) -> &'static str {
    if e.category == tuplenest_driver_api::ErrorCategory::Cancelled {
        "cancelled"
    } else {
        "error"
    }
}

impl PgState {
    /// A saved profile's new environment tag, applied to the live session if
    /// it is that profile's. Confirmations given under the old tag are
    /// dropped; the transaction and its owner are left as they are.
    pub fn retag_if_connected(&self, keys: &[Option<String>], env: Option<String>) {
        let live = self.cache_key.lock().ok().and_then(|k| k.clone());
        if live.is_none() || !keys.iter().any(|k| k.is_some() && *k == live) {
            return;
        }
        if let Ok(mut e) = self.connected_env.lock() {
            if *e == env {
                return;
            }
            *e = env;
        }
        if let Ok(mut a) = self.approvals.lock() {
            a.clear();
        }
    }
}

/// Who the live session is, for the records: its key and its environment tag.
fn session_identity(state: &PgState) -> (String, Option<String>) {
    let connection_key = state
        .cache_key
        .lock()
        .ok()
        .and_then(|k| k.clone())
        .unwrap_or_else(|| "<unknown>".into());
    let env = state.connected_env.lock().ok().and_then(|e| e.clone());
    (connection_key, env)
}

/// Statements on these are written to the audit log before they run, from
/// the window as from MCP (`mcp::server::is_audited`). History drops the SQL
/// text only on prod.
fn is_audited(env: Option<&str>) -> bool {
    matches!(env, Some("prod" | "staging"))
}

/// Writes the production audit row for a statement that is about to run.
///
/// Before, not after, and its failure is the statement's failure. The row
/// used to be written once the statement had finished, on a background
/// thread, with the result of the write thrown away. So a statement that was
/// still running when the app was killed or crashed — the long, heavy ones —
/// left no trace of having been sent, and a store that could not be written
/// (a full disk, a locked or damaged file) meant production statements ran
/// unrecorded with nothing said. An accountability record that can be
/// skipped silently is not one: if it cannot be written, the statement is
/// not sent.
///
/// The row says the statement was *submitted*. How it ended is in the
/// history row, which carries no SQL on production.
fn audit_before_run(
    store: &StdMutex<tuplenest_workspace_store::Store>,
    connection_key: &str,
    env: &str,
    sql: &str,
) -> Result<(), String> {
    const NOT_RUN: &str = "Not run: this statement could not be recorded in the audit log";
    let store = store.lock().map_err(|_| {
        tracing::error!(
            component = "audit",
            "store lock poisoned; statement refused"
        );
        format!("{NOT_RUN} (the local store is unavailable). Restart TupleNest and try again.")
    })?;
    store
        .audit_add(connection_key, Some(env), &redact_sql(sql))
        .map_err(|e| {
            tracing::error!(component = "audit", error = %e, "audit write failed; statement refused");
            format!("{NOT_RUN} ({e}). Nothing was sent to the database.")
        })
}

/// Production and staging (TN-033): the audit row, before the statement is
/// sent. It is kept even under the no-history directive — an accountability
/// record, not user history, and not something a comment can switch off. SQL
/// is redacted of secret literals but otherwise kept in full.
async fn audit_if_audited(
    app: &tauri::AppHandle,
    state: &PgState,
    sql: &str,
) -> Result<(), String> {
    let (connection_key, env) = session_identity(state);
    if let Some(env) = env.filter(|e| is_audited(Some(e))) {
        let (app, sql) = (app.clone(), sql.to_string());
        tauri::async_runtime::spawn_blocking(move || {
            use tauri::Manager;
            audit_before_run(
                &app.state::<crate::AppState>().store,
                &connection_key,
                &env,
                &sql,
            )
        })
        .await
        .map_err(|e| format!("Not run: the audit log write did not complete ({e})."))??;
    }
    Ok(())
}

/// The SQL a history row keeps. Redacted of secret literals; prod history
/// omits it entirely. (The `-- tuplenest:no-history` directive drops the
/// whole row, which the caller decides.) A dry run is marked, and on prod the
/// marker is all its row holds, so the row still says it was one.
fn history_sql_text(sql: &str, is_prod: bool, dry_run: bool) -> Option<String> {
    match (is_prod, dry_run) {
        (true, false) => None,
        (true, true) => Some(crate::guard::DRY_RUN_MARKER.to_string()),
        (false, true) => Some(crate::guard::dry_run_record(&redact_sql(sql))),
        (false, false) => Some(redact_sql(sql)),
    }
}

/// Records an execution in query history (E1.5). Prod-tagged connections
/// store no SQL text. History failures never fail the query itself.
#[allow(clippy::too_many_arguments)]
fn record_history(
    app: &tauri::AppHandle,
    state: &PgState,
    sql: &str,
    status: &str,
    error_text: Option<String>,
    rows_returned: u64,
    rows_affected: Option<u64>,
    duration_ms: u64,
    dry_run: bool,
) {
    let (connection_key, env) = session_identity(state);
    let is_prod = env.as_deref() == Some("prod");
    let no_history = opts_out_of_history(sql);
    let sql_text = history_sql_text(sql, is_prod, dry_run);
    let entry = tuplenest_workspace_store::HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        connection_key,
        sql_text,
        status: status.to_string(),
        error_text,
        rows_returned,
        rows_affected,
        started_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0),
        duration_ms,
        favorite: false,
        actor: None,
    };
    let app = app.clone();
    // SQLite writes are blocking disk I/O (a sync per commit), and the store
    // lock is shared with every other command. Run on the async runtime they
    // held a worker thread — and the query's reply — until the disk answered.
    // On the blocking pool the reply goes out at once.
    tauri::async_runtime::spawn_blocking(move || {
        use tauri::Manager;
        let state = app.state::<crate::AppState>();
        let Ok(store) = state.store.lock() else {
            return;
        };
        // The no-history directive suppresses only the history row (timing,
        // counts, status) that carries no value without its SQL. It records
        // nothing rather than a contentless row.
        if !no_history {
            if let Err(e) = store.history_add(&entry, 1_000) {
                tracing::warn!(component = "history", error = %e, "failed to record history");
            }
        }
        // The production audit row is not written here: see
        // `audit_before_run`, which writes it before the statement is sent.
    });
}

/// Runs SQL on the active session. Rows stream into the backend store;
/// the WebView pages them with `pg_rows`.
///
/// `detached`: the statement's rows are returned inline (first page) and the
/// stored result the grid is paging is left alone. EXPLAIN runs this way, so
/// looking at a plan does not wipe the result it was asked about.
///
/// `max_rows` (detached runs only) keeps fewer rows than the grid's cap: a
/// notebook cell keeps 200, a dashboard chart 1,000.
///
/// `no_timeout`: "Run without timeout". The session's statement timeout is
/// set to 0 for this one statement and put back after it (see
/// [`lift_timeout`]). PostgreSQL only.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn pg_query(
    app: tauri::AppHandle,
    state: tauri::State<'_, PgState>,
    sql: String,
    params: Option<Vec<serde_json::Value>>,
    detached: Option<bool>,
    max_rows: Option<usize>,
    no_timeout: Option<bool>,
    approval: Option<String>,
    owner: Option<String>,
) -> Result<QueryResultOut, String> {
    run_query(
        &app,
        &state,
        sql,
        params,
        detached.unwrap_or(false),
        max_rows,
        no_timeout.unwrap_or(false),
        approval.as_deref(),
        owner.as_deref(),
    )
    .await
}

/// Rows a dashboard chart keeps from one run.
pub const READ_ROW_CAP: usize = 1_000;

/// Runs a statement that must only read — a dashboard chart's saved query —
/// detached, with at most [`READ_ROW_CAP`] rows. Anything the read-only
/// classification (`guard::write_reason`) calls a write is refused here, not
/// only when it is pinned: the WebView sends the SQL every time.
///
/// Otherwise the normal path: the prod audit row first, then history.
#[tauri::command]
pub async fn pg_query_read(
    app: tauri::AppHandle,
    state: tauri::State<'_, PgState>,
    sql: String,
    max_rows: Option<usize>,
) -> Result<QueryResultOut, String> {
    if let Some(why) = crate::guard::write_reason(&sql) {
        return Err(format!(
            "Not run: only a query that reads can be charted. {why}"
        ));
    }
    let cap = max_rows.unwrap_or(READ_ROW_CAP).min(READ_ROW_CAP);
    // No owner: a dashboard waits while a tab's transaction is open.
    run_query(&app, &state, sql, None, true, Some(cap), false, None, None).await
}

/// Rows of an app-internal statement (a `SET`), thrown away.
struct DiscardRows;

#[async_trait]
impl BatchSink for DiscardRows {
    async fn deliver(&self, _: RowBatch) -> Result<(), Box<DriverError>> {
        Ok(())
    }
}

async fn set_statement_timeout(session: &mut Session, ms: u64) -> Result<(), Box<DriverError>> {
    let request = QueryRequest {
        execution_id: ExecutionId::new(),
        sql: format!("SET statement_timeout = {ms}"),
        params: vec![],
        row_limit: 0,
    };
    session.execute(request, &DiscardRows).await.map(|_| ())
}

/*
 * "Run without timeout": the session's timeout off for one statement.
 *
 * `SET statement_timeout = 0` before it and the session's own value after
 * it, under the one session lock the statement runs under, so nothing else
 * can run in between with the limit off. Returns the value to put back, or
 * None when the session has no timeout to lift. Plain `SET`, not `SET
 * LOCAL`: outside a transaction LOCAL would last only for the SET itself.
 * Inside one, a statement that fails leaves the transaction unable to run
 * the SET that puts it back; its ROLLBACK then restores the value the
 * session had before the transaction, which is the same one.
 */
async fn lift_timeout(session: &mut Session, ms: u64, sql: &str) -> Result<Option<u64>, String> {
    if session.engine() != Engine::Postgres {
        return Err("Not run: Run without timeout is for PostgreSQL connections.".into());
    }
    // A statement that opens or ends a transaction would carry the lifted
    // setting across that boundary: after `BEGIN` the restore lands inside
    // the new transaction, and its ROLLBACK leaves the session at no limit.
    if is_transaction_control(sql) {
        return Err(
            "Not run: Run without timeout is for one statement, not for BEGIN, COMMIT, \
             ROLLBACK or a SAVEPOINT. Run it normally."
                .into(),
        );
    }
    if ms == 0 {
        return Ok(None);
    }
    set_statement_timeout(session, 0).await.map_err(|e| {
        format!(
            "Not run: the statement timeout could not be lifted. {}",
            err_to_string(&e)
        )
    })?;
    Ok(Some(ms))
}

/// Puts the session's timeout back after a lifted statement and reads it
/// back from the server. False when that cannot be confirmed: the caller
/// marks the timeout unsure, and the statement that already ran still
/// reports its own outcome.
async fn restore_timeout(session: &mut Session, ms: u64) -> bool {
    if let Err(e) = set_statement_timeout(session, ms).await {
        tracing::warn!(
            component = "pg",
            error = %e.title,
            "could not restore statement_timeout after a run without timeout"
        );
        return false;
    }
    match effective_timeout_ms(session).await {
        Some(now) if now == ms => true,
        other => {
            tracing::warn!(
                component = "pg",
                expected_ms = ms,
                read_back = ?other,
                "statement_timeout did not read back as restored"
            );
            false
        }
    }
}

/// The session's statement timeout as the server reports it, in ms.
async fn effective_timeout_ms(session: &mut Session) -> Option<u64> {
    let sink = FirstInt::default();
    let request = QueryRequest {
        execution_id: ExecutionId::new(),
        sql: "SELECT setting::int8 FROM pg_settings WHERE name = 'statement_timeout'".into(),
        params: vec![],
        row_limit: 1,
    };
    session.execute(request, &sink).await.ok()?;
    let v = *sink.0.lock().ok()?;
    v.and_then(|n| u64::try_from(n).ok())
}

/// The first integer cell of a result.
#[derive(Default)]
struct FirstInt(StdMutex<Option<i64>>);

#[async_trait::async_trait]
impl BatchSink for FirstInt {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        if let Some(tuplenest_driver_api::CellValue::Int(n)) =
            batch.rows.first().and_then(|r| r.first())
        {
            if let Ok(mut v) = self.0.lock() {
                v.get_or_insert(*n);
            }
        }
        Ok(())
    }
}

/*
 * Before a statement, when an earlier "Run without timeout" could not
 * confirm the restore: re-apply the session's timeout and read it back.
 * Until that succeeds nothing runs but a ROLLBACK (inside a failed
 * transaction the SET itself is refused, and the ROLLBACK is what lets it
 * through). Never fails the statement that already ran.
 */
async fn ensure_timeout(state: &PgState, session: &mut Session, sql: &str) -> Result<(), String> {
    use std::sync::atomic::Ordering;
    if !state.timeout_unsure.load(Ordering::SeqCst) {
        return Ok(());
    }
    let ms = state
        .session_timeout
        .lock()
        .map(|t| t.ms)
        .unwrap_or_default();
    if restore_timeout(session, ms).await {
        // Inside a transaction a ROLLBACK would undo this SET, so the limit
        // is in place for now but stays unconfirmed: the next statement
        // re-applies it, until one finds no transaction open.
        if matches!(session.server_in_transaction().await, Ok(false)) {
            state.timeout_unsure.store(false, Ordering::SeqCst);
        }
        return Ok(());
    }
    if is_rollback(sql) {
        return Ok(());
    }
    Err(format!(
        "Not run: this connection's statement timeout ({ms} ms) could not be restored after a \
         run without timeout, and nothing runs without a known limit. If a transaction has \
         failed, roll it back; otherwise reconnect."
    ))
}

/// BEGIN, START TRANSACTION, COMMIT, END, ROLLBACK, ABORT, SAVEPOINT,
/// RELEASE or PREPARE TRANSACTION, after comments.
fn is_transaction_control(sql: &str) -> bool {
    let masked = crate::guard::mask_literals(sql);
    let mut words = masked.split_whitespace().map(|w| w.to_ascii_lowercase());
    match words.next().as_deref().map(|w| w.trim_end_matches(';')) {
        Some(
            "begin" | "start" | "commit" | "end" | "rollback" | "abort" | "savepoint" | "release",
        ) => true,
        Some("prepare") => words.next().as_deref() == Some("transaction"),
        _ => false,
    }
}

/// A ROLLBACK or ABORT of the whole transaction (not ROLLBACK TO).
fn is_rollback(sql: &str) -> bool {
    let masked = crate::guard::mask_literals(sql);
    let words: Vec<String> = masked
        .split_whitespace()
        .take(3)
        .map(|w| w.trim_end_matches(';').to_ascii_lowercase())
        .collect();
    matches!(
        words.first().map(String::as_str),
        Some("rollback" | "abort")
    ) && !words.iter().skip(1).any(|w| w == "to" || w == "prepared")
}

/// A confirmation for one statement, from `pg_approve`.
struct Approval {
    token: String,
    sql: String,
    params: String,
    dry_run: bool,
    generation: u64,
    env: Option<String>,
    issued: std::time::Instant,
}

/// How long a confirmation stays usable: long enough for the window to send
/// the statement, too short to be kept for later.
const APPROVAL_TTL: std::time::Duration = std::time::Duration::from_secs(120);

/// What a statement sent without its confirmation is refused with. The
/// window recognises the prefix and asks, as if it had asked itself.
pub const NEEDS_CONFIRMATION: &str = "Needs confirmation:";

/// The session is gone or replaced: what was confirmed for it, and whose
/// transaction it held, go with it.
fn forget_session_context(state: &PgState) {
    if let Ok(mut a) = state.approvals.lock() {
        a.clear();
    }
    if let Ok(mut o) = state.tx_owner.lock() {
        *o = None;
    }
}

fn params_key(params: &Option<Vec<serde_json::Value>>) -> String {
    serde_json::to_string(params).unwrap_or_default()
}

/*
 * A confirmation for one statement that asks first (see
 * `guard::needs_confirmation`): issued after the user answered the window's
 * dialog, bound to the exact SQL and parameters, to dry run or run, to this
 * session (its generation) and its environment, and used once within
 * `APPROVAL_TTL`. None when the statement does not ask, so the window need
 * not know the policy to use it.
 *
 * It stops the app's own paths from running such a statement unasked, and a
 * dry run's confirmation from running it for real. It is not proof against
 * a compromised WebView, which could call this itself: the database role is
 * that boundary.
 */
#[tauri::command]
pub async fn pg_approve(
    state: tauri::State<'_, PgState>,
    sql: String,
    params: Option<Vec<serde_json::Value>>,
    dry_run: Option<bool>,
) -> Result<Option<String>, String> {
    let guard = state.session.lock().await;
    guard.as_ref().ok_or("not connected")?;
    let dry_run = dry_run.unwrap_or(false);
    let (_, env) = session_identity(&state);
    if !crate::guard::needs_confirmation(&sql, env.as_deref(), dry_run) {
        return Ok(None);
    }
    let token = ExecutionId::new().to_string();
    let mut approvals = state
        .approvals
        .lock()
        .map_err(|_| "approval lock poisoned")?;
    approvals.retain(|a| a.issued.elapsed() < APPROVAL_TTL);
    // A script confirms one statement at a time; a few dozen outstanding
    // is already more than any path in the window asks for at once.
    if approvals.len() >= 256 {
        approvals.remove(0);
    }
    approvals.push(Approval {
        token: token.clone(),
        sql,
        params: params_key(&params),
        dry_run,
        generation: state.current_generation(),
        env,
        issued: std::time::Instant::now(),
    });
    Ok(Some(token))
}

/// Uses up the confirmation `token` if it is for exactly this statement on
/// this session; true when it was.
fn take_approval(
    state: &PgState,
    token: Option<&str>,
    sql: &str,
    params: &str,
    dry_run: bool,
    env: Option<&str>,
) -> bool {
    let Some(token) = token else { return false };
    let Ok(mut approvals) = state.approvals.lock() else {
        return false;
    };
    let Some(i) = approvals.iter().position(|a| a.token == token) else {
        return false;
    };
    let a = approvals.remove(i);
    a.sql == sql
        && a.params == params
        && a.dry_run == dry_run
        && a.generation == state.current_generation()
        && a.env.as_deref() == env
        && a.issued.elapsed() < APPROVAL_TTL
}

/// Refuses a statement that asks first unless it carries its confirmation.
fn check_confirmed(
    state: &PgState,
    sql: &str,
    params: &str,
    dry_run: bool,
    approval: Option<&str>,
) -> Result<(), String> {
    let (_, env) = session_identity(state);
    if !crate::guard::needs_confirmation(sql, env.as_deref(), dry_run)
        || take_approval(state, approval, sql, params, dry_run, env.as_deref())
    {
        return Ok(());
    }
    Err(format!(
        "{NEEDS_CONFIRMATION} on this connection this statement asks before it runs, and it \
         came without that confirmation. Nothing was run."
    ))
}

/// Is `owner` an editor tab (`tab:<id>`), rather than a notebook or another
/// part of the app?
fn is_editor_tab(owner: &str) -> bool {
    owner.starts_with("tab:")
}

/*
 * Transaction ownership. A transaction belongs to the editor tab that began
 * it (Begin, a typed BEGIN, or a dry run whose rollback failed). Tabs share
 * one session, as psql's do, so another tab may still run an ordinary
 * statement in it — but not end it, start another, or dry-run in it. A
 * notebook or a dashboard runs nothing while a tab's transaction is open:
 * its statement would land in that transaction, and one that failed would
 * abort the tab's work.
 */
fn check_tx_owner(
    state: &PgState,
    caller: Option<&str>,
    sql: &str,
    dry_run: bool,
) -> Result<(), String> {
    let Some(owner) = state.tx_owner.lock().ok().and_then(|o| o.clone()) else {
        return Ok(());
    };
    if caller == Some(owner.as_str()) {
        return Ok(());
    }
    let tab = caller.is_some_and(is_editor_tab);
    if tab && !dry_run && !is_transaction_control(sql) {
        return Ok(());
    }
    Err(if tab {
        "Not run: the open transaction belongs to another tab. Commit or roll it back from \
         that tab first."
            .into()
    } else {
        "Not run: a transaction is open in an editor tab. This runs again once that \
         transaction is committed or rolled back."
            .into()
    })
}

/// After a statement that may have opened or ended a transaction, take the
/// server's word for it: a transaction now open belongs to whoever opened
/// it; none open means no owner.
async fn resync_tx_owner(state: &PgState, session: &Session, caller: Option<&str>) {
    let Ok(open) = session.server_in_transaction().await else {
        return;
    };
    if let Ok(mut owner) = state.tx_owner.lock() {
        if !open {
            *owner = None;
        } else if owner.is_none() {
            *owner = caller.map(str::to_owned);
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_query(
    app: &tauri::AppHandle,
    state: &PgState,
    sql: String,
    params: Option<Vec<serde_json::Value>>,
    detached: bool,
    max_rows: Option<usize>,
    no_timeout: bool,
    approval: Option<&str>,
    owner: Option<&str>,
) -> Result<QueryResultOut, String> {
    let cap = match max_rows {
        Some(n) if detached => n.clamp(1, RESULT_STORE_CAP),
        _ => RESULT_STORE_CAP,
    };
    // The previous result is kept until a new row set replaces it. Clearing
    // it up front freed memory a little sooner, but every statement — a row
    // edit's UPDATE, a SAVEPOINT, an import's INSERT, a failed EXPLAIN — then
    // emptied the store the grid was still paging, so its rows came back
    // empty, sort blanked it and export wrote a header-only file.
    //
    // "Replaces" is decided by the first row, not by the last. A statement
    // that returns no rows, or fails before its first one, never touches the
    // old result. One that has started returning rows is going to replace it
    // (or fail, and the WebView then shows the error instead of a grid), so
    // the sink releases the old result as its first rows arrive. Holding it
    // until the stream ended meant two full store budgets alive at once for
    // as long as the new query streamed.
    //
    // Between that first batch and the end there is no stored result:
    // `pg_rows` answers "no result", as it does before the first query, and
    // if the statement then fails it stays that way.

    let started_wall = std::time::Instant::now();
    let mut guard = state.session.lock().await;
    let session = guard.as_mut().ok_or("not connected")?;

    let timeout = state
        .session_timeout
        .lock()
        .map(|t| t.clone())
        .unwrap_or_default();
    // The confirmation is used up first, so one refused for another reason
    // cannot be held and sent again.
    check_confirmed(state, &sql, &params_key(&params), false, approval)?;
    check_tx_owner(state, owner, &sql, false)?;
    ensure_timeout(state, session, &sql).await?;
    let lifted = if no_timeout {
        lift_timeout(session, timeout.ms, &sql).await?
    } else {
        None
    };
    if let Err(e) = audit_if_audited(app, state, &sql).await {
        if let Some(ms) = lifted {
            if !restore_timeout(session, ms).await {
                state
                    .timeout_unsure
                    .store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
        return Err(e);
    }

    let sink = StoreSink::new(if detached { None } else { Some(&state.result) }, cap);
    // JSON param values from the WebView → typed ParamValue. Text is the
    // safe default; the server casts as needed for the placeholder's type.
    let bound: Vec<tuplenest_driver_api::ParamValue> = params
        .unwrap_or_default()
        .into_iter()
        .map(json_to_param)
        .collect();
    let request = QueryRequest {
        execution_id: ExecutionId::new(),
        sql: sql.clone(),
        params: bound,
        // No more than the store keeps: a plain read past it stops at the
        // cap instead of streaming every row only to count them.
        row_limit: cap as u64,
    };
    let outcome = session.execute(request, &sink).await;
    // Also on error: a COMMIT that fails (an aborted transaction, a deferred
    // constraint) has still ended the transaction.
    // And after any error inside a transaction: SQLite ends one itself on
    // some errors (interrupt, a full disk), and its owner would go stale.
    let in_owned_tx = state.tx_owner.lock().is_ok_and(|o| o.is_some());
    if is_transaction_control(&sql) || (outcome.is_err() && in_owned_tx) {
        resync_tx_owner(state, session, owner).await;
    }
    if let Some(ms) = lifted {
        // A session that has gone is dropped below; there is nothing to set.
        let gone = matches!(&outcome, Err(e) if matches!(e.category, tuplenest_driver_api::ErrorCategory::Network));
        if !gone && !restore_timeout(session, ms).await {
            // The statement's own outcome stands; the next one re-checks.
            state
                .timeout_unsure
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let summary = match outcome {
        Ok(summary) => summary,
        Err(e) => {
            // Rows stored before the failure are thrown away with the sink.
            let partial = sink.inner.into_inner().map(|i| i.store.stored() > 0);
            if partial.unwrap_or(true) {
                crate::trim::release_free_memory();
            }
            // E1.1: a network-category failure means the session is broken.
            // Mark it dead so nothing can silently re-run on a half-open
            // connection; the user must reconnect explicitly.
            let broken = matches!(e.category, tuplenest_driver_api::ErrorCategory::Network);
            // Persist the reduced form (no DETAIL/row values); show the full
            // report in memory. Compute the disk copy before `e` is consumed.
            let persisted = persisted_error(&e);
            let mut msg = err_to_string(&e);
            // Which limit it ran into, and the way round it.
            if e.category == tuplenest_driver_api::ErrorCategory::StatementTimeout
                && lifted.is_none()
            {
                if let Some(note) = crate::run_settings::timeout_note(&timeout) {
                    msg.push('\n');
                    msg.push_str(&note);
                }
            }
            let status = history_status(&e);
            record_history(
                app,
                state,
                &sql,
                status,
                Some(persisted),
                0,
                None,
                started_wall.elapsed().as_millis() as u64,
                false,
            );
            if broken {
                *guard = None; // session
                               // Before releasing the slot, for the same reason as Disconnect.
                *state.cancel.lock().map_err(|_| "cancel lock poisoned")? = None;
                *state.tunnel.lock().map_err(|_| "tunnel lock poisoned")? = None;
                drop(guard);
                tracing::warn!(
                    component = "pg",
                    "session marked broken after network error"
                );
                return Err(format!(
                    "Connection lost: {msg} — the session was closed. Reconnect to continue; nothing was re-run."
                ));
            }
            return Err(msg);
        }
    };
    let mut stored = sink.inner.into_inner().map_err(|_| "sink lock poisoned")?;
    // The result is complete: seal its last block, drop the compressor and
    // give back what the indexes grew past — then hand those pages, and the
    // batches' freed buffers, back to the OS.
    stored.store.shrink_to_fit();
    crate::trim::release_free_memory();
    record_history(
        app,
        state,
        &sql,
        "success",
        None,
        summary.rows_returned.max(stored.store.total_seen()),
        summary.rows_affected,
        summary.duration_ms,
        false,
    );
    tracing::info!(
        component = "pg",
        rows = summary.rows_returned.max(stored.store.total_seen()),
        duration_ms = summary.duration_ms,
        "query finished" // NOTE: query text is deliberately not logged
    );
    if stored.store.spill_failed() {
        tracing::warn!(
            component = "pg",
            kept = stored.store.stored(),
            "result spill file could not be written; result is partial"
        );
    }
    stored.cells_truncated = summary.cells_truncated;
    let out = result_out(&stored, &summary);
    if detached {
        // The grid's result stays where it is; this one is handed back and
        // dropped with `stored`.
        let n = stored.store.stored();
        let rows = page(&mut stored, 0, n.max(1), None)?;
        return Ok(QueryResultOut {
            rows: Some(rows),
            ..out
        });
    }
    install_result(state, stored)?;
    Ok(out)
}

/// What the WebView is told about a finished result.
fn result_out(
    stored: &StoredResult,
    summary: &tuplenest_driver_api::ExecutionSummary,
) -> QueryResultOut {
    QueryResultOut {
        columns: stored
            .columns
            .iter()
            .map(|(name, db_type)| ColumnOut {
                name: name.clone(),
                db_type: db_type.clone(),
            })
            .collect(),
        // The driver stops handing rows over once the store is full, so the
        // store has not seen them all; the driver has counted them — unless
        // it stopped reading at the cap, and then no one knows the total.
        total_rows: summary.rows_returned.max(stored.store.total_seen()),
        total_known: !summary.more_rows,
        stored_rows: stored.store.stored(),
        truncated: summary.more_rows
            || stored.store.truncated()
            || summary.rows_returned > stored.store.stored() as u64,
        rows_affected: summary.rows_affected,
        elapsed_ms: summary.duration_ms,
        cells_truncated: summary.cells_truncated,
        spill_failed: stored.store.spill_failed(),
        rows: None,
    }
}

/// A row set becomes the result the grid pages; a statement without one
/// leaves the old result where it is.
fn install_result(state: &PgState, stored: StoredResult) -> Result<(), String> {
    if !stored.columns.is_empty() {
        // Normally empty: the sink took the old result with the first rows.
        // Not if a long first sort held its lock through every batch.
        let old = state
            .result
            .lock()
            .map_err(|_| "result lock poisoned")?
            .replace(stored);
        if let Some(old) = old {
            drop(old);
            crate::trim::release_free_memory();
        }
    }
    Ok(())
}

/// What became of a dry run that failed, said with the error: each case is
/// stated as what is known, never as a rollback that was not confirmed.
fn dry_run_outcome(e: &DriverError, lost: bool) -> &'static str {
    if e.title == tuplenest_driver_api::dry_run::DRY_RUN_NOT_ROLLED_BACK {
        "Rollback NOT confirmed: the dry run's changes may still be in the open transaction. \
         Nothing else runs on this connection, Commit included, until it is rolled back."
    } else if e.title == tuplenest_driver_api::dry_run::UNRESOLVED_TITLE {
        "Nothing was run."
    } else if lost {
        "The dry run was not committed: the server rolls back an open transaction when its \
         connection ends."
    } else if e.category == tuplenest_driver_api::ErrorCategory::Cancelled {
        "The dry run was cancelled and rolled back."
    } else {
        "The dry run failed and was rolled back: nothing was changed."
    }
}

/// Rows a dry run keeps to show. Enough to check what the change does; the
/// count is the server's, of every row.
pub const DRY_RUN_ROW_CAP: usize = 100;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunOut {
    #[serde(flatten)]
    result: QueryResultOut,
    dry_run: DryRunInfo,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DryRunInfo {
    verb: tuplenest_driver_api::DmlVerb,
    scope: tuplenest_driver_api::DryRunScope,
    rows: tuplenest_driver_api::DryRunRows,
}

/*
 * Dry run of one INSERT, UPDATE, DELETE or MERGE: it runs, its rows (with
 * `RETURNING *` added when it has no RETURNING) go to the result store
 * capped at `DRY_RUN_ROW_CAP`, and it is rolled back — to a savepoint when a
 * transaction is open, otherwise the transaction begun for it. All in the
 * driver's `dry_run`, one call under the session lock, so a window reload
 * cannot come between the write and its rollback. Cancel is `pg_cancel`, as
 * for any statement.
 *
 * Otherwise it is a statement like any other, because it really executes:
 * the audit row on prod and staging comes first and is marked
 * `-- tuplenest:dry-run`, and history marks it too. The guard is the
 * WebView's, as it is for Run. Read-only connections are refused.
 */
#[tauri::command]
pub async fn pg_dry_run(
    app: tauri::AppHandle,
    state: tauri::State<'_, PgState>,
    sql: String,
    params: Option<Vec<serde_json::Value>>,
    approval: Option<String>,
    owner: Option<String>,
) -> Result<DryRunOut, String> {
    let shape = crate::guard::dry_run_shape(&sql).map_err(|why| format!("Not run: {why}"))?;
    let started_wall = std::time::Instant::now();
    let mut guard = state.session.lock().await;
    let session = guard.as_mut().ok_or("not connected")?;
    if session.is_read_only() {
        return Err(err_to_string(
            &tuplenest_driver_api::dry_run::read_only_refusal(),
        ));
    }
    // A dry run inside a transaction sets a savepoint in it: only the tab
    // that owns it may. And its confirmation is a dry run's, never a run's.
    check_confirmed(
        &state,
        &sql,
        &params_key(&params),
        true,
        approval.as_deref(),
    )?;
    check_tx_owner(&state, owner.as_deref(), &sql, true)?;
    ensure_timeout(&state, session, &sql).await?;
    audit_if_audited(&app, &state, &crate::guard::dry_run_record(&sql)).await?;

    let sink = StoreSink::new(Some(&state.result), DRY_RUN_ROW_CAP);
    let request = tuplenest_driver_api::DryRunRequest {
        query: QueryRequest {
            execution_id: ExecutionId::new(),
            sql: shape.statement.clone(),
            params: params
                .unwrap_or_default()
                .into_iter()
                .map(json_to_param)
                .collect(),
            row_limit: DRY_RUN_ROW_CAP as u64,
        },
        verb: shape.verb,
        with_returning: shape.with_returning,
    };
    let summary = match session.dry_run(request, &sink).await {
        Ok(summary) => summary,
        Err(e) => {
            drop(sink);
            crate::trim::release_free_memory();
            record_history(
                &app,
                &state,
                &sql,
                history_status(&e),
                Some(persisted_error(&e)),
                0,
                None,
                started_wall.elapsed().as_millis() as u64,
                true,
            );
            if e.title == tuplenest_driver_api::dry_run::DRY_RUN_NOT_ROLLED_BACK {
                tracing::error!(component = "pg", "dry run was not rolled back");
                // What is left open is this tab's to roll back.
                if let Ok(mut o) = state.tx_owner.lock() {
                    if o.is_none() {
                        *o = owner.clone();
                    }
                }
            } else if state.tx_owner.lock().is_ok_and(|o| o.is_some()) {
                // A failed dry run inside the tab's transaction: the server
                // may have ended that transaction (SQLite does on some errors).
                if let Some(session) = guard.as_ref() {
                    resync_tx_owner(&state, session, owner.as_deref()).await;
                }
            }
            // A lost connection: the server rolls back what it held open
            // when the connection ends, and the session is closed here as
            // for any statement.
            let lost = matches!(e.category, tuplenest_driver_api::ErrorCategory::Network);
            let mut msg = lost_or_error(&state, &mut guard, &e);
            msg.push('\n');
            msg.push_str(dry_run_outcome(&e, lost));
            return Err(msg);
        }
    };
    let mut stored = sink.inner.into_inner().map_err(|_| "sink lock poisoned")?;
    stored.store.shrink_to_fit();
    crate::trim::release_free_memory();
    let execution = &summary.execution;
    record_history(
        &app,
        &state,
        &sql,
        "success",
        None,
        execution.rows_returned.max(stored.store.total_seen()),
        execution.rows_affected,
        execution.duration_ms,
        true,
    );
    tracing::info!(
        component = "pg",
        rows = execution.rows_affected.unwrap_or(0),
        duration_ms = execution.duration_ms,
        "dry run finished and rolled back"
    );
    stored.cells_truncated = execution.cells_truncated;
    let result = result_out(&stored, execution);
    install_result(&state, stored)?;
    Ok(DryRunOut {
        result,
        dry_run: DryRunInfo {
            verb: shape.verb,
            scope: summary.scope,
            rows: summary.rows,
        },
    })
}

/// Pages a window of rows out of the last query's backend store, in the
/// server's order or sorted by one column.
///
/// Async so a first sort (~100-150 ms on a full store) runs off the
/// main thread instead of freezing the window.
#[tauri::command]
pub async fn pg_rows(
    state: tauri::State<'_, PgState>,
    offset: usize,
    limit: usize,
    sort: Option<SortSpec>,
    filter: Option<String>,
) -> Result<Box<serde_json::value::RawValue>, String> {
    let mut guard = state.result.lock().map_err(|_| "result lock poisoned")?;
    let stored = guard.as_mut().ok_or("no result")?;
    page_view(stored, offset, limit, sort.as_ref(), filter.as_deref())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilterOut {
    /// Stored rows with a cell containing the text.
    matches: usize,
    /// Stored rows looked at: every one.
    total: usize,
}

/// The grid's quick filter: how many stored rows have a cell containing
/// `filter`, ignoring case. The grid then pages the matches with `pg_rows`
/// and the same `filter`.
///
/// Over the backend's store, not the rows in the WebView: those are a few
/// blocks of a result of up to 20,000 rows, and a filter over them would
/// miss everything scrolled past.
#[tauri::command]
pub async fn pg_rows_filter(
    state: tauri::State<'_, PgState>,
    filter: String,
) -> Result<FilterOut, String> {
    let mut guard = state.result.lock().map_err(|_| "result lock poisoned")?;
    let stored = guard.as_mut().ok_or("no result")?;
    filter_count(stored, &filter)
}

fn filter_count(stored: &mut StoredResult, filter: &str) -> Result<FilterOut, String> {
    let total = stored.store.stored();
    let matches = match filter_needle(Some(filter)) {
        None => total,
        Some(needle) => stored.matches_for(&needle)?.len(),
    };
    Ok(FilterOut { matches, total })
}

/// What a "Copy as…" on a selection of grid rows asks for.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRowsSpec {
    kind: crate::export::CopyKind,
    mode: crate::export::Mode,
    /// View rows `[start, end)`, in the grid's order: sorted and filtered.
    start: usize,
    end: usize,
    sort: Option<SortSpec>,
    filter: Option<String>,
    /// The INSERT target as it is to be written, already quoted.
    table: Option<String>,
    /// "sqlite" for SQLite's literals; anything else is PostgreSQL.
    engine: Option<String>,
}

/// The selected rows as one document for the clipboard, at most `cap` of
/// them. Returns the text and how many rows it holds.
pub fn copy_rows(
    state: &PgState,
    spec: &CopyRowsSpec,
    cap: usize,
) -> Result<(String, usize), String> {
    let mut guard = state.result.lock().map_err(|_| "result lock poisoned")?;
    let stored = guard.as_mut().ok_or("no result")?;
    refuse_cut_cells(stored)?;
    copy_rows_from(stored, spec, cap)
}

fn copy_rows_from(
    stored: &mut StoredResult,
    spec: &CopyRowsSpec,
    cap: usize,
) -> Result<(String, usize), String> {
    use crate::export::{CopyKind, Dialect, Kind};
    let limit = spec.end.saturating_sub(spec.start).min(cap);
    let needle = filter_needle(spec.filter.as_deref());
    let rows = match stored.view_ids(spec.start, limit, spec.sort.as_ref(), needle.as_deref())? {
        None => stored.store.window(spec.start, limit),
        Some(ids) => stored.store.gather(&ids),
    }
    .map_err(|e| e.to_string())?;
    let parsed: Vec<Vec<serde_json::Value>> = rows
        .iter()
        .map(|r| serde_json::from_str(r).unwrap_or_default())
        .collect();
    drop(rows);
    let names: Vec<String> = stored.columns.iter().map(|(n, _)| n.clone()).collect();
    let mut out = String::new();
    match spec.kind {
        CopyKind::Csv | CopyKind::Md => {
            let kind = if spec.kind == CopyKind::Csv {
                Kind::Csv
            } else {
                Kind::Md
            };
            out.push_str(&crate::export::prefix(kind, &names, spec.mode));
            crate::export::rows(
                &mut out,
                kind,
                &names,
                &[],
                parsed.iter().map(Vec::as_slice),
                true,
                spec.mode,
            );
        }
        CopyKind::Insert => {
            let types: Vec<String> = stored.columns.iter().map(|(_, t)| t.clone()).collect();
            let dialect = if spec.engine.as_deref() == Some("sqlite") {
                Dialect::Sqlite
            } else {
                Dialect::Postgres
            };
            let table = spec
                .table
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or(crate::export::INSERT_PLACEHOLDER);
            crate::export::insert_rows(
                &mut out,
                table,
                &names,
                &types,
                parsed.iter().map(Vec::as_slice),
                dialect,
            );
        }
    }
    Ok((out, parsed.len()))
}

/// Rows `[offset, offset + limit)` of the stored result, in the server's
/// order, formatted for an export file. The header comes with the first page
/// and the closing bracket with the last (`offset + limit >= total`, or a
/// short page). Returns the text and how many rows it holds.
pub fn export_page(
    state: &PgState,
    kind: crate::export::Kind,
    mode: crate::export::Mode,
    offset: usize,
    limit: usize,
    total: usize,
) -> Result<(String, usize), String> {
    let mut guard = state.result.lock().map_err(|_| "result lock poisoned")?;
    let stored = guard.as_mut().ok_or("no result")?;
    refuse_cut_cells(stored)?;
    let names: Vec<String> = stored.columns.iter().map(|(n, _)| n.clone()).collect();
    // json and jsonb cells are stored as the document's text. A JSON export
    // nests them, so it needs to know which strings are documents.
    let documents: Vec<bool> = stored
        .columns
        .iter()
        .map(|(_, t)| t == "json" || t == "jsonb")
        .collect();
    // One page of rows parsed at a time; the rest stay as stored text.
    let page: Vec<Vec<serde_json::Value>> = stored
        .store
        .window(offset, limit)
        .map_err(|e| e.to_string())?
        .iter()
        .map(|r| serde_json::from_str(r).unwrap_or_default())
        .collect();
    let n = page.len();
    let mut out = if offset == 0 {
        crate::export::prefix(kind, &names, mode)
    } else {
        String::new()
    };
    crate::export::rows(
        &mut out,
        kind,
        &names,
        &documents,
        page.iter().map(Vec::as_slice),
        offset == 0,
        mode,
    );
    if offset + limit >= total || n < limit {
        out.push_str(crate::export::suffix(kind, offset + n > 0));
    }
    Ok((out, n))
}

/*
 * A result with cut cells is not exported or copied: the cut text, or the
 * "too large to show" placeholder, would be written as if it were the value
 * — into a file, a CSV, or an INSERT that would then store it. Refused
 * whole, with what to do instead, rather than written with a quiet mark.
 */
fn refuse_cut_cells(stored: &StoredResult) -> Result<(), String> {
    match stored.cells_truncated {
        0 => Ok(()),
        n => Err(format!(
            "Not exported: {n} value{s} in this result {were} too large to keep whole and \
             {are} shown cut (or as a placeholder), so an export or a copy would write \
             {them} as if {they} were the data. Select narrower values (for example \
             left(column, 1000)), or export the table with COPY or pg_dump.",
            s = if n == 1 { "" } else { "s" },
            were = if n == 1 { "was" } else { "were" },
            are = if n == 1 { "is" } else { "are" },
            them = if n == 1 { "it" } else { "them" },
            they = if n == 1 { "it" } else { "they" },
        )),
    }
}

/// The first `limit` rows as one document, for the clipboard.
pub fn export_document(
    state: &PgState,
    kind: crate::export::Kind,
    mode: crate::export::Mode,
    limit: usize,
) -> Result<(String, usize), String> {
    export_page(state, kind, mode, 0, limit, limit)
}

/// One bar: a label and the sum of its values.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct ChartBar {
    label: String,
    v: f64,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartOut {
    /// Rows the bars were computed from: every stored row.
    rows: usize,
    bars: Vec<ChartBar>,
}

/// Sum `value` per `label` over the stored result, biggest first.
///
/// The chart used to copy up to 50,000 rows into the WebView to add them up
/// there; this reads one cell of each, and only the bars cross the bridge —
/// over every stored row, not a sample. The rules are the old
/// ones: NULL values skipped as SQL's SUM does, NULL labels kept as "null".
#[tauri::command]
pub async fn pg_chart(
    state: tauri::State<'_, PgState>,
    label: usize,
    value: usize,
    max_bars: usize,
) -> Result<ChartOut, String> {
    let mut guard = state.result.lock().map_err(|_| "result lock poisoned")?;
    let stored = guard.as_mut().ok_or("no result")?;
    chart(stored, label, value, max_bars)
}

fn chart(
    stored: &mut StoredResult,
    label: usize,
    value: usize,
    max_bars: usize,
) -> Result<ChartOut, String> {
    use std::collections::HashMap;
    let rows = stored.store.stored();
    // Each label is held once, as the map's key, with its first-seen position
    // and running sum. A second copy per bar doubled a high-cardinality chart.
    let mut at: HashMap<String, (usize, f64)> = HashMap::new();
    stored
        .store
        .for_each(|_, row| {
            let v = match crate::sort::cell_at(row, value) {
                serde_json::Value::Number(n) => n.as_f64(),
                serde_json::Value::String(s) => s.trim().parse::<f64>().ok(),
                _ => None,
            };
            let Some(v) = v.filter(|v| v.is_finite()) else {
                return;
            };
            let name = match crate::sort::cell_at(row, label) {
                serde_json::Value::Null => "null".to_owned(),
                serde_json::Value::String(s) => s,
                other => other.to_string(),
            };
            let next = at.len();
            at.entry(name).or_insert((next, 0.0)).1 += v;
        })
        .map_err(|e| e.to_string())?;
    let mut seen: Vec<(usize, ChartBar)> = at
        .into_iter()
        .map(|(label, (i, v))| (i, ChartBar { label, v }))
        .collect();
    seen.sort_unstable_by_key(|(i, _)| *i);
    let mut bars: Vec<ChartBar> = seen.into_iter().map(|(_, b)| b).collect();
    // Stable: equal sums keep first-seen order, as the grid's Map did.
    bars.sort_by(|a, b| b.v.partial_cmp(&a.v).unwrap_or(std::cmp::Ordering::Equal));
    bars.truncate(max_bars);
    Ok(ChartOut { rows, bars })
}

fn page(
    stored: &mut StoredResult,
    offset: usize,
    limit: usize,
    sort: Option<&SortSpec>,
) -> Result<Box<serde_json::value::RawValue>, String> {
    page_view(stored, offset, limit, sort, None)
}

/// A page of the view: sorted by `sort`, narrowed to the rows matching the
/// quick `filter`.
fn page_view(
    stored: &mut StoredResult,
    offset: usize,
    limit: usize,
    sort: Option<&SortSpec>,
    filter: Option<&str>,
) -> Result<Box<serde_json::value::RawValue>, String> {
    let limit = limit.min(1_000);
    let needle = filter_needle(filter);
    let rows = match stored.view_ids(offset, limit, sort, needle.as_deref())? {
        None => stored.store.window(offset, limit),
        Some(ids) => stored.store.gather(&ids),
    }
    .map_err(|e| e.to_string())?;
    // Joined straight from the store: the rows are already JSON. The same
    // bytes serde_json wrote for a slice of the rows as `RawValue`s.
    let mut out = String::with_capacity(rows.iter().map(|r| r.len() + 1).sum::<usize>() + 2);
    out.push('[');
    for (i, row) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(row);
    }
    out.push(']');
    drop(rows);
    serde_json::value::RawValue::from_string(out).map_err(|e| e.to_string())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataOut {
    pub payload: serde_json::Value,
    /// True when served from the local cache rather than the live server.
    pub cached: bool,
    /// Unix seconds of the cache write, when `cached`.
    pub fetched_at: Option<i64>,
}

/// Whether a request's answer may be kept on disk.
///
/// Only the shape of the database: names, columns, keys, types. Everything
/// else is a live fact — and some of it is other people's data.
/// `pg_stat_statements` returns the text of statements run by every
/// application on the server, a search stores the term that was typed, and
/// sizes and usage counters are numbers people act on. The comments in
/// `cache_scope` have always said these are never cached; the code cached all
/// of them, on production connections too, and served the stale copy when the
/// live request failed.
///
/// An allowlist, so a request added later is live-only until someone decides
/// otherwise.
fn cacheable(request: &MetadataRequest) -> bool {
    matches!(
        request,
        MetadataRequest::ServerInfo
            | MetadataRequest::ListSchemas
            | MetadataRequest::ListObjects { .. }
            | MetadataRequest::DescribeObject { .. }
            | MetadataRequest::Relationships { .. }
            | MetadataRequest::ListPartitions { .. }
            | MetadataRequest::ListConstraints { .. }
            | MetadataRequest::ListTypes { .. }
            | MetadataRequest::ListRoutines { .. }
    )
}

/// The cache's names for the requests that are not `cacheable`. Rows of these
/// types were written by earlier builds and are removed at startup.
pub const LIVE_ONLY_TYPES: [&str; 8] = [
    "activity",
    "indexes",
    "details",
    "index_health",
    "table_health",
    "top_queries",
    "search",
    "partition_overview",
];

/// (object_type, schema_scope, name_scope) addressing for a request.
fn cache_scope(request: &MetadataRequest) -> (&'static str, String, String) {
    match request {
        MetadataRequest::ServerInfo => ("server", String::new(), String::new()),
        MetadataRequest::ListSchemas => ("schema", String::new(), String::new()),
        MetadataRequest::ListObjects { schema } => ("object", schema.clone(), String::new()),
        MetadataRequest::DescribeObject { schema, name } => {
            ("columns", schema.clone(), name.clone())
        }
        // Live-only requests are never cached.
        MetadataRequest::ServerActivity => ("activity", String::new(), String::new()),
        MetadataRequest::Relationships { schema } => ("rels", schema.clone(), String::new()),
        MetadataRequest::ListPartitions { schema, table } => {
            ("partitions", schema.clone(), table.clone())
        }
        // Index usage counters are live numbers — caching them would show
        // "never scanned" for an index that is being scanned right now.
        MetadataRequest::ListIndexes { schema, table } => {
            ("indexes", schema.clone(), table.clone())
        }
        MetadataRequest::ListConstraints { schema, table } => {
            ("constraints", schema.clone(), table.clone())
        }
        // Sizes and usage counters are live facts; a cached copy would be a lie
        // with a timestamp on it.
        MetadataRequest::ObjectDetails { schema, name, .. } => {
            ("details", schema.clone(), name.clone())
        }
        MetadataRequest::ListTypes { schema } => ("types", schema.clone(), String::new()),
        MetadataRequest::ListRoutines { schema } => ("routines", schema.clone(), String::new()),
        // Every one of these reads a live counter, a live size, or the current
        // contents of the database. Caching any of them would hand the user a
        // stale number wearing the costume of a fresh one — and these are
        // exactly the numbers people act on.
        MetadataRequest::IndexHealth { schema } => (
            "index_health",
            schema.clone().unwrap_or_default(),
            String::new(),
        ),
        MetadataRequest::TableHealth { schema } => (
            "table_health",
            schema.clone().unwrap_or_default(),
            String::new(),
        ),
        MetadataRequest::TopQueries { .. } => ("top_queries", String::new(), String::new()),
        MetadataRequest::SearchObjects { term, .. } => ("search", term.clone(), String::new()),
        MetadataRequest::PartitionOverview { schema, table } => {
            ("partition_overview", schema.clone(), table.clone())
        }
    }
}

fn read_cache(
    state: &PgState,
    key: &str,
    request: &MetadataRequest,
) -> Result<Option<MetadataOut>, String> {
    if !cacheable(request) {
        return Ok(None);
    }
    let cache = state.cache.lock().map_err(|_| "cache lock poisoned")?;
    let (object_type, schema, name) = cache_scope(request);
    let out = match request {
        MetadataRequest::ListSchemas | MetadataRequest::ListObjects { .. } => {
            let entries = cache
                .list(key, object_type, &schema)
                .map_err(|e| e.to_string())?;
            if entries.is_empty() {
                None
            } else {
                let fetched_at = entries.iter().map(|e| e.fetched_at).min();
                let items: Result<Vec<serde_json::Value>, _> = entries
                    .iter()
                    .map(|e| serde_json::from_str(&e.payload_json))
                    .collect();
                Some(MetadataOut {
                    payload: serde_json::Value::Array(items.map_err(|e| e.to_string())?),
                    cached: true,
                    fetched_at,
                })
            }
        }
        _ => cache
            .get(key, object_type, &schema, &name)
            .map_err(|e| e.to_string())?
            .map(|entry| {
                Ok::<_, String>(MetadataOut {
                    payload: serde_json::from_str(&entry.payload_json)
                        .map_err(|e| e.to_string())?,
                    cached: true,
                    fetched_at: Some(entry.fetched_at),
                })
            })
            .transpose()?,
    };
    Ok(out)
}

fn write_cache(
    state: &PgState,
    key: &str,
    request: &MetadataRequest,
    payload: &serde_json::Value,
) -> Result<(), String> {
    if !cacheable(request) {
        return Ok(());
    }
    let mut cache = state.cache.lock().map_err(|_| "cache lock poisoned")?;
    let (object_type, schema, name) = cache_scope(request);
    match request {
        MetadataRequest::ListSchemas => {
            // Payload is an array of schema-name strings.
            let entries: Vec<(String, String)> = payload
                .as_array()
                .unwrap_or(&vec![])
                .iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(|s| (s.to_string(), serde_json::json!(s).to_string()))
                })
                .collect();
            cache
                .replace_list(key, object_type, &schema, &entries)
                .map_err(|e| e.to_string())
        }
        MetadataRequest::ListObjects { .. } => {
            // Payload is an array of {name, kind, comment} objects.
            let entries: Vec<(String, String)> = payload
                .as_array()
                .unwrap_or(&vec![])
                .iter()
                .filter_map(|v| v["name"].as_str().map(|n| (n.to_string(), v.to_string())))
                .collect();
            cache
                .replace_list(key, object_type, &schema, &entries)
                .map_err(|e| e.to_string())
        }
        _ => cache
            .put(key, object_type, &schema, &name, &payload.to_string())
            .map_err(|e| e.to_string()),
    }
}

/// Metadata for the explorer tree (E1.3). Live when connected — with
/// write-through to the cache — falling back to cached data on live errors.
#[tauri::command]
pub async fn pg_metadata(
    state: tauri::State<'_, PgState>,
    request: MetadataRequest,
) -> Result<MetadataOut, String> {
    let guard = state.session.lock().await;
    // Read under the session lock: taken before it, a request queued behind
    // a reconnect cached the new database's schema under the old key.
    let key = state
        .cache_key
        .lock()
        .map_err(|_| "key lock poisoned")?
        .clone();
    let session = guard.as_ref().ok_or("not connected")?;
    match session.metadata(request.clone()).await {
        Ok(response) => {
            if let Some(key) = &key {
                // Cache failures must never break live metadata.
                if let Err(e) = write_cache(&state, key, &request, &response.payload) {
                    tracing::warn!(component = "metadata-cache", error = %e, "write-through failed");
                }
            }
            Ok(MetadataOut {
                payload: response.payload,
                cached: false,
                fetched_at: None,
            })
        }
        Err(live_err) => {
            if let Some(key) = &key {
                if let Some(cached) = read_cache(&state, key, &request)? {
                    tracing::warn!(
                        component = "metadata-cache",
                        "serving stale cache after live failure"
                    );
                    return Ok(cached);
                }
            }
            Err(err_to_string(&live_err))
        }
    }
}

/// What the data dictionary export starts from: the live session's database,
/// read with the explorer's own requests (`ServerInfo`, `ListSchemas`,
/// `ListObjects`). Live only: a dictionary of a cached, possibly stale
/// catalog would be a document that looks current and is not.
pub(crate) struct DictionaryListing {
    /// The session these names came from; `dictionary_describe` refuses any
    /// other, so a reconnect mid-export cannot splice two databases.
    pub generation: u64,
    pub engine: Engine,
    pub database: String,
    /// Schema, and its `ListObjects` payload, in the server's order.
    pub schemas: Vec<(String, Vec<serde_json::Value>)>,
}

pub(crate) fn is_live(state: &PgState) -> bool {
    state.live_key.lock().map(|k| k.is_some()).unwrap_or(false)
}

pub(crate) async fn dictionary_listing(
    state: &PgState,
    only: Option<&str>,
) -> Result<DictionaryListing, String> {
    let mut guard = state.session.lock().await;
    let generation = state.current_generation();
    let session = guard.as_ref().ok_or("not connected")?;
    let engine = session.engine();
    let info = match session.metadata(MetadataRequest::ServerInfo).await {
        Ok(r) => r.payload,
        Err(e) => return Err(lost_or_error(state, &mut guard, &e)),
    };
    let all: Vec<String> = match session.metadata(MetadataRequest::ListSchemas).await {
        Ok(r) => serde_json::from_value(r.payload).unwrap_or_default(),
        Err(e) => return Err(lost_or_error(state, &mut guard, &e)),
    };
    let wanted: Vec<String> = match only {
        Some(s) if all.iter().any(|a| a == s) => vec![s.to_string()],
        Some(s) => return Err(format!("There is no schema named {s} on this connection.")),
        None => all,
    };
    let mut schemas = Vec::with_capacity(wanted.len());
    for schema in wanted {
        match session
            .metadata(MetadataRequest::ListObjects {
                schema: schema.clone(),
            })
            .await
        {
            Ok(r) => schemas.push((
                schema,
                serde_json::from_value(r.payload).unwrap_or_default(),
            )),
            Err(e) => return Err(lost_or_error(state, &mut guard, &e)),
        }
    }
    let database = info["database"].as_str().unwrap_or_default();
    // A SQLite database is named by its file, not the path to it.
    let database = match engine {
        Engine::Sqlite => std::path::Path::new(database)
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_else(|| database.to_string()),
        Engine::Postgres => database.to_string(),
    };
    Ok(DictionaryListing {
        generation,
        engine,
        database,
        schemas,
    })
}

/// One page of the dictionary's structure, from the session the listing
/// came from.
pub(crate) async fn dictionary_describe(
    state: &PgState,
    generation: u64,
    schema: &str,
    names: &[String],
) -> Result<Vec<tuplenest_driver_api::DictTable>, String> {
    let mut guard = state.session.lock().await;
    if state.current_generation() != generation || guard.is_none() {
        return Err("The connection changed during the export, so it was stopped.".into());
    }
    let session = guard.as_ref().ok_or("not connected")?;
    match session.dictionary_tables(schema, names).await {
        Ok(t) => Ok(t),
        Err(e) => Err(lost_or_error(state, &mut guard, &e)),
    }
}

/// Live server activity for the monitoring panel (Phase 6). Not cached.
#[tauri::command]
pub async fn pg_activity(state: tauri::State<'_, PgState>) -> Result<serde_json::Value, String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_ref().ok_or("not connected")?;
    match session.metadata(MetadataRequest::ServerActivity).await {
        Ok(r) => Ok(r.payload),
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

/// Foreign-key relationships for the ER view (Phase 2).
#[tauri::command]
pub async fn pg_relationships(
    state: tauri::State<'_, PgState>,
    schema: String,
) -> Result<serde_json::Value, String> {
    let guard = state.session.lock().await;
    let session = guard.as_ref().ok_or("not connected")?;
    session
        .metadata(MetadataRequest::Relationships { schema })
        .await
        .map(|r| r.payload)
        .map_err(|e| err_to_string(&e))
}

/// Cancel (soft) or terminate (hard) a backend by pid from the monitor.
#[tauri::command]
pub async fn pg_admin_backend(
    app: tauri::AppHandle,
    state: tauri::State<'_, PgState>,
    pid: i32,
    backend_start: i64,
    terminate: bool,
    confirm: Option<String>,
) -> Result<bool, String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_ref().ok_or("not connected")?;
    let (_, env) = session_identity(&state);
    admin_confirmed(env.as_deref(), pid, terminate, confirm.as_deref())?;
    // Not inside an open transaction: there `pg_stat_activity` is the
    // snapshot from the transaction's start, so the session check could pass
    // for one that has since ended and whose process id was reused; and a
    // refusal (no privilege) would abort the transaction's work.
    match session.server_in_transaction().await {
        Ok(false) => {}
        Ok(true) => {
            return Err(
                "Not run: a transaction is open on this connection. Commit or roll it back, \
                 then cancel or terminate the session."
                    .into(),
            )
        }
        Err(e) => return Err(lost_or_error(&state, &mut guard, &e)),
    }
    // Written before it is sent, on prod and staging, as any statement is.
    audit_if_audited(&app, &state, &admin_record(pid, backend_start, terminate)).await?;
    let session = guard.as_ref().ok_or("not connected")?;
    let done = match session.admin_backend(pid, backend_start, terminate).await {
        Ok(done) => done,
        Err(e) => return Err(lost_or_error(&state, &mut guard, &e)),
    };
    match done {
        Some(done) => Ok(done),
        None => Err(format!(
            "Process {pid} is no longer the session you chose: it ended, or its process id \
             now belongs to another session. Nothing was done; refresh the list."
        )),
    }
}

/// Terminating a backend on prod or staging needs its process id typed:
/// it ends someone's session and rolls back their work. Checked here, not
/// only in the dialog, so no other caller can skip it. Cancel stops one
/// statement and asks for nothing more.
fn admin_confirmed(
    env: Option<&str>,
    pid: i32,
    terminate: bool,
    confirm: Option<&str>,
) -> Result<(), String> {
    let guarded = matches!(env, Some("prod" | "staging"));
    if terminate && guarded && confirm.map(str::trim) != Some(pid.to_string().as_str()) {
        return Err(format!(
            "Not run: terminating a session on {} needs its process id typed to confirm.",
            env.unwrap_or_default()
        ));
    }
    Ok(())
}

/// The audit row for an admin call: what is sent, and which session it is for.
fn admin_record(pid: i32, backend_start: i64, terminate: bool) -> String {
    let call = if terminate {
        "pg_terminate_backend"
    } else {
        "pg_cancel_backend"
    };
    format!("SELECT {call}({pid}) -- session started {backend_start} µs after the epoch")
}

/// Roles for the users-and-roles page. Read-only: nothing here changes a
/// grant; the page shows GRANT/REVOKE text to copy.
#[tauri::command]
pub async fn pg_roles(state: tauri::State<'_, PgState>) -> Result<serde_json::Value, String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_ref().ok_or("not connected")?;
    match session.list_roles().await {
        Ok(v) => Ok(v),
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

/// One role's table privileges in `schema` (the current schema when None).
#[tauri::command]
pub async fn pg_role_privileges(
    state: tauri::State<'_, PgState>,
    role: String,
    schema: Option<String>,
) -> Result<serde_json::Value, String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_ref().ok_or("not connected")?;
    match session.role_privileges(&role, schema.as_deref()).await {
        Ok(v) => Ok(v),
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

/// The schema digest the assistant may send: names and types of the live
/// session's database, from the metadata cache, at most `cap` characters.
/// Empty when no session is live. `details` is the "Keys, indexes and table
/// sizes" setting. See `assistant::context` for what is read.
pub fn assistant_schema(state: &PgState, sql_hint: &str, cap: usize, details: bool) -> String {
    let Some(key) = state.live_key.lock().ok().and_then(|k| k.clone()) else {
        return String::new();
    };
    let Ok(cache) = state.cache.lock() else {
        return String::new();
    };
    let objects = crate::assistant::context::read_schema(&cache, &key, details);
    let digest = crate::assistant::context::schema_digest(&objects, sql_hint, cap);
    // The assistant is told it writes PostgreSQL; a SQLite session says
    // otherwise, first thing in what it is shown of the database.
    if key.starts_with("sqlite:") {
        return format!("Engine: SQLite. Write SQLite SQL, not PostgreSQL.\n{digest}");
    }
    digest
}

/// The live session's environment tag, for the assistant's rules by
/// environment: `None` when no session is live, `Some(None)` for a live
/// session with no tag. Read from `connected_env`, the value the audit uses,
/// which `pg_connect` set from the saved profile (`with_profile_policy`); never
/// from anything the WebView sends with a question. `connected_env` outlives
/// a disconnect, so `live_key` decides whether there is a session at all.
pub fn assistant_environment(state: &PgState) -> Option<Option<String>> {
    state.live_key.lock().ok()?.as_ref()?;
    Some(state.connected_env.lock().ok().and_then(|e| e.clone()))
}

impl PgState {
    /// Tests elsewhere in the crate: a live session with this tag, without
    /// connecting anything.
    #[cfg(test)]
    pub(crate) fn pretend_live(&self, key: Option<&str>, env: Option<&str>) {
        *self.live_key.lock().unwrap() = key.map(String::from);
        *self.connected_env.lock().unwrap() = env.map(String::from);
    }
}

#[cfg(test)]
mod assistant_schema_tests {
    use super::*;

    #[test]
    fn the_assistant_environment_is_the_live_sessions_own() {
        let state =
            PgState::new(tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap());
        assert_eq!(assistant_environment(&state), None);
        state.pretend_live(Some("k"), Some("prod"));
        assert_eq!(assistant_environment(&state), Some(Some("prod".into())));
        state.pretend_live(Some("k"), None);
        assert_eq!(assistant_environment(&state), Some(None));
        // After a disconnect the tag is still there, for the audit; the
        // assistant is not connected to anything any more.
        state.pretend_live(None, Some("prod"));
        assert_eq!(assistant_environment(&state), None);
    }

    #[test]
    fn nothing_is_read_without_a_live_session() {
        let mut cache = tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap();
        cache
            .replace_list("k", "schema", "", &[("public".into(), "\"public\"".into())])
            .unwrap();
        cache
            .replace_list(
                "k",
                "object",
                "public",
                &[("t".into(), r#"{"name":"t","kind":"table"}"#.into())],
            )
            .unwrap();
        let state = PgState::new(cache);
        // Offline browsing keeps cache_key; the assistant must not use it.
        *state.cache_key.lock().unwrap() = Some("k".into());
        assert_eq!(assistant_schema(&state, "", 1000, true), "");
        *state.live_key.lock().unwrap() = Some("k".into());
        assert_eq!(
            assistant_schema(&state, "", 1000, false),
            "table public.t\n"
        );
    }

    #[test]
    fn a_sqlite_session_sends_its_keys_and_indexes_only_with_the_setting() {
        let mut cache = tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap();
        let key = "sqlite:/data/app.db";
        cache
            .replace_list(key, "schema", "", &[("main".into(), "\"main\"".into())])
            .unwrap();
        cache
            .replace_list(
                key,
                "object",
                "main",
                &[(
                    "orders".into(),
                    r#"{"name":"orders","kind":"table"}"#.into(),
                )],
            )
            .unwrap();
        // As the SQLite driver describes a table: no estimate or size.
        cache
            .put(
                key,
                "columns",
                "main",
                "orders",
                r#"{"columns":[{"name":"id","dbType":"INTEGER","primaryKey":true}],
                    "indexes":[{"name":"orders_by_customer","def":"CREATE INDEX orders_by_customer ON orders(customer_id)"},
                               {"name":"sqlite_autoindex_orders_1","def":null}],
                    "rowsEstimate":null,"totalSize":null,"comment":null}"#,
            )
            .unwrap();
        cache
            .put(
                key,
                "constraints",
                "main",
                "orders",
                r#"[{"name":"orders_fk_0","kind":"foreign key","definition":"FOREIGN KEY (customer_id) REFERENCES customers(id)"}]"#,
            )
            .unwrap();
        let state = PgState::new(cache);
        *state.live_key.lock().unwrap() = Some(key.into());
        assert_eq!(
            assistant_schema(&state, "", 1000, false),
            "Engine: SQLite. Write SQLite SQL, not PostgreSQL.\ntable main.orders(id INTEGER)\n"
        );
        assert_eq!(
            assistant_schema(&state, "", 1000, true),
            "Engine: SQLite. Write SQLite SQL, not PostgreSQL.\ntable main.orders(id INTEGER)\n  \
             primary key (id)\n  FOREIGN KEY (customer_id) REFERENCES customers(id)\n  \
             CREATE INDEX orders_by_customer ON orders(customer_id)\n"
        );
    }

    #[test]
    fn a_sqlite_session_tells_the_assistant_its_dialect() {
        let mut cache = tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap();
        let key = "sqlite:/data/app.db";
        cache
            .replace_list(key, "schema", "", &[("main".into(), "\"main\"".into())])
            .unwrap();
        cache
            .replace_list(
                key,
                "object",
                "main",
                &[("t".into(), r#"{"name":"t","kind":"table"}"#.into())],
            )
            .unwrap();
        let state = PgState::new(cache);
        *state.live_key.lock().unwrap() = Some(key.into());
        assert_eq!(
            assistant_schema(&state, "", 1000, false),
            "Engine: SQLite. Write SQLite SQL, not PostgreSQL.\ntable main.t\n"
        );
    }
}

/// Cache-only metadata: renders the explorer for a saved profile before —
/// or without — connecting. Never touches the network.
#[tauri::command]
pub fn pg_metadata_cached(
    state: tauri::State<'_, PgState>,
    params: PgParams,
    request: MetadataRequest,
) -> Result<Option<MetadataOut>, String> {
    read_cache(&state, &cache_key_of(&params), &request)
}

// --- Transactions (E1.4) ----------------------------------------------------

#[tauri::command]
pub async fn pg_begin(
    state: tauri::State<'_, PgState>,
    owner: Option<String>,
) -> Result<(), String> {
    // A transaction with no owner would let a notebook or a dashboard run
    // inside it: whoever begins one names itself.
    let owner =
        Some(owner.ok_or("Not run: a transaction needs an owner (the tab that begins it).")?);
    let mut guard = state.session.lock().await;
    let session = guard.as_mut().ok_or("not connected")?;
    check_tx_owner(&state, owner.as_deref(), "BEGIN", false)?;
    match session
        .begin(tuplenest_driver_api::TransactionOptions::default())
        .await
    {
        Ok(_) => {
            if let Ok(mut o) = state.tx_owner.lock() {
                *o = owner;
            }
            Ok(())
        }
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

/// Whether the server has a transaction open on this session — including one
/// the user began by typing `BEGIN`, which `pg_begin` never saw.
#[tauri::command]
pub async fn pg_in_transaction(state: tauri::State<'_, PgState>) -> Result<bool, String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_ref().ok_or("not connected")?;
    match session.server_in_transaction().await {
        Ok(v) => Ok(v),
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

#[tauri::command]
pub async fn pg_commit(
    state: tauri::State<'_, PgState>,
    owner: Option<String>,
) -> Result<(), String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_mut().ok_or("not connected")?;
    check_tx_owner(&state, owner.as_deref(), "COMMIT", false)?;
    let ended = session.commit().await;
    // A failed COMMIT usually ends the transaction too: ask the server.
    resync_tx_owner(&state, session, owner.as_deref()).await;
    match ended {
        Ok(()) => Ok(()),
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

#[tauri::command]
pub async fn pg_rollback(
    state: tauri::State<'_, PgState>,
    owner: Option<String>,
) -> Result<(), String> {
    let mut guard = state.session.lock().await;
    let session = guard.as_mut().ok_or("not connected")?;
    check_tx_owner(&state, owner.as_deref(), "ROLLBACK", false)?;
    let ended = session.rollback().await;
    resync_tx_owner(&state, session, owner.as_deref()).await;
    match ended {
        Ok(()) => Ok(()),
        Err(e) => Err(lost_or_error(&state, &mut guard, &e)),
    }
}

/*
 * The session slot, for replacing or dropping it.
 *
 * `pg_query` holds the session lock for the whole query, so Disconnect (or a
 * reconnect) used to wait until a long query finished by itself — minutes, on
 * a big table. If the lock is busy, cancel what holds it first. The cancel is
 * bounded: it dials the server, which after a network loss may never answer.
 */
async fn lock_session<'a>(
    state: &'a PgState,
) -> Result<tokio::sync::MutexGuard<'a, Option<Session>>, String> {
    if let Ok(guard) = state.session.try_lock() {
        return Ok(guard);
    }
    // Cancel, then wait a bounded time — and again: tokio's mutex is FIFO, so
    // a query queued behind the running one gets the lock first and must be
    // cancelled too; and a cancel that lands before the statement reaches the
    // server does nothing. Three rounds, then say so rather than hang (a
    // half-open socket used to block here until the OS gave up on TCP).
    let step = std::time::Duration::from_secs(5);
    for _ in 0..3 {
        let handle = state
            .cancel
            .lock()
            .map_err(|_| "cancel lock poisoned")?
            .clone();
        if let Some(h) = handle {
            let _ = tokio::time::timeout(step, h.cancel()).await;
        }
        if let Ok(guard) = tokio::time::timeout(step, state.session.lock()).await {
            return Ok(guard);
        }
    }
    Err("The running query did not stop after three cancel requests. Try again, or restart the app if the server is unreachable.".into())
}

/// Cancels the in-flight query: PostgreSQL's wire-protocol cancel key, or
/// SQLite's `sqlite3_interrupt`. Does not
/// require the session lock, so it works while `pg_query` is blocked.
#[tauri::command]
pub async fn pg_cancel(state: tauri::State<'_, PgState>) -> Result<(), String> {
    let handle = state
        .cancel
        .lock()
        .map_err(|_| "cancel lock poisoned")?
        .clone()
        .ok_or("not connected")?;
    handle.cancel().await.map_err(|e| err_to_string(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_state() -> PgState {
        PgState::new(tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap())
    }

    fn terminated() -> tuplenest_driver_postgres::ConnectionLost {
        tuplenest_driver_postgres::ConnectionLost {
            sqlstate: Some("57P01".into()),
            message: "the server ended this session".into(),
        }
    }

    #[tokio::test]
    async fn a_clean_close_is_never_reported() {
        let state = empty_state();
        let g = state.next_generation();
        assert_eq!(on_session_closed(&state, g, None).await, None);
    }

    #[tokio::test]
    async fn a_loss_after_disconnect_or_reconnect_is_not_reported() {
        let state = empty_state();
        let old = state.next_generation();
        state.next_generation(); // disconnect / reconnect since
        assert_eq!(
            on_session_closed(&state, old, Some(terminated())).await,
            None
        );
    }

    #[tokio::test]
    async fn a_loss_a_statement_already_reported_is_not_reported_twice() {
        // `lost_or_error` emptied the slot and its error said "Connection lost:".
        let state = empty_state();
        let g = state.next_generation();
        assert_eq!(on_session_closed(&state, g, Some(terminated())).await, None);
    }

    fn live_config() -> tuplenest_driver_api::ConnectionConfig {
        let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.into());
        tuplenest_driver_api::ConnectionConfig {
            driver_id: "postgres".into(),
            name: "t".into(),
            environment: tuplenest_driver_api::Environment::Dev,
            read_only: false,
            host: env("TUPLENEST_TEST_PG_HOST", "localhost"),
            port: env("TUPLENEST_TEST_PG_PORT", "5432").parse().unwrap(),
            database: env("TUPLENEST_TEST_PG_DB", "postgres"),
            username: std::env::var("TUPLENEST_TEST_PG_USER")
                .or_else(|_| std::env::var("USER"))
                .unwrap_or_else(|_| "postgres".into()),
            secret_ref: None,
            tls_mode: tuplenest_driver_api::TlsMode::Disabled,
            tls_ca_path: None,
            options: Default::default(),
            default_statement_timeout_ms: 0,
        }
    }

    /// One statement on `session`; its first text cell, if any.
    async fn first_text(
        session: &mut Session,
        sql: &str,
    ) -> Result<Option<String>, Box<DriverError>> {
        struct FirstText(StdMutex<Option<String>>);
        #[async_trait]
        impl BatchSink for FirstText {
            async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
                if let Some(CellValue::Text(t)) = batch.rows.first().and_then(|r| r.first()) {
                    *self.0.lock().unwrap() = Some(t.clone());
                }
                Ok(())
            }
        }
        let sink = FirstText(StdMutex::new(None));
        let request = QueryRequest {
            execution_id: ExecutionId::new(),
            sql: sql.into(),
            params: vec![],
            row_limit: 0,
        };
        session.execute(request, &sink).await?;
        let text = sink.0.lock().unwrap().clone();
        Ok(text)
    }

    /// Savepoints and AND CHAIN: the owner follows the server's own state,
    /// and a timeout restored inside the transaction stays unconfirmed until
    /// nothing can undo it — ROLLBACK TO SAVEPOINT undoes the SET, COMMIT AND
    /// CHAIN keeps a transaction open.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires live PostgreSQL (TUPLENEST_TEST_PG_*)"]
    async fn savepoints_and_chained_transactions_keep_owner_and_timeout_honest() {
        use std::sync::atomic::Ordering::SeqCst;
        let pw = std::env::var("TUPLENEST_TEST_PG_PASSWORD").ok();
        let mut cfg = live_config();
        cfg.default_statement_timeout_ms = 200;
        let mut session: Session = tuplenest_driver_postgres::PostgresDriver
            .connect_concrete_with_password(cfg, pw.as_deref())
            .await
            .unwrap()
            .into();
        let state = empty_state();
        *state.session_timeout.lock().unwrap() = SessionTimeout {
            ms: 200,
            ..Default::default()
        };
        async fn show(s: &mut Session) -> Option<String> {
            first_text(s, "SHOW statement_timeout").await.unwrap()
        }

        // Owner across AND CHAIN.
        first_text(&mut session, "BEGIN").await.unwrap();
        resync_tx_owner(&state, &session, Some("tab:a")).await;
        for sql in ["COMMIT AND CHAIN", "ROLLBACK AND CHAIN"] {
            assert!(is_transaction_control(sql), "{sql}");
            first_text(&mut session, sql).await.unwrap();
            resync_tx_owner(&state, &session, Some("tab:a")).await;
            assert_eq!(
                state.tx_owner.lock().unwrap().as_deref(),
                Some("tab:a"),
                "{sql}"
            );
        }
        first_text(&mut session, "ROLLBACK").await.unwrap();
        resync_tx_owner(&state, &session, Some("tab:a")).await;
        assert_eq!(*state.tx_owner.lock().unwrap(), None);

        // Timeout lost, then restored inside a savepoint.
        state.timeout_unsure.store(true, SeqCst);
        first_text(&mut session, "SET statement_timeout = 0")
            .await
            .unwrap();
        first_text(&mut session, "BEGIN").await.unwrap();
        first_text(&mut session, "SAVEPOINT s").await.unwrap();
        ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .unwrap();
        assert_eq!(show(&mut session).await.as_deref(), Some("200ms"));
        assert!(state.timeout_unsure.load(SeqCst));
        first_text(&mut session, "ROLLBACK TO SAVEPOINT s")
            .await
            .unwrap();
        // The SET is undone, and the session knew it might be.
        assert_eq!(show(&mut session).await.as_deref(), Some("0"));
        assert!(state.timeout_unsure.load(SeqCst));
        ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .unwrap();
        assert_eq!(show(&mut session).await.as_deref(), Some("200ms"));
        first_text(&mut session, "COMMIT AND CHAIN").await.unwrap();
        ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .unwrap();
        assert!(state.timeout_unsure.load(SeqCst), "still in a transaction");
        first_text(&mut session, "COMMIT").await.unwrap();
        ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .unwrap();
        assert!(!state.timeout_unsure.load(SeqCst));
        assert_eq!(show(&mut session).await.as_deref(), Some("200ms"));
        // And it really stops a long statement.
        let e = first_text(&mut session, "SELECT pg_sleep(0.5)::text")
            .await
            .unwrap_err();
        assert_eq!(
            e.category,
            tuplenest_driver_api::ErrorCategory::StatementTimeout
        );
    }

    /// A COMMIT that fails has still ended the transaction: the owner is
    /// cleared, so other tabs and notebooks are not refused afterwards.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires live PostgreSQL (TUPLENEST_TEST_PG_*)"]
    async fn a_failed_commit_clears_the_transaction_owner() {
        let pw = std::env::var("TUPLENEST_TEST_PG_PASSWORD").ok();
        let mut session: Session = tuplenest_driver_postgres::PostgresDriver
            .connect_concrete_with_password(live_config(), pw.as_deref())
            .await
            .unwrap()
            .into();
        let state = empty_state();
        first_text(&mut session, "BEGIN").await.unwrap();
        resync_tx_owner(&state, &session, Some("tab:a")).await;
        assert_eq!(state.tx_owner.lock().unwrap().as_deref(), Some("tab:a"));
        assert!(first_text(&mut session, "SELECT (1 / 0)::text")
            .await
            .is_err());
        assert!(first_text(&mut session, "COMMIT").await.is_err());
        resync_tx_owner(&state, &session, Some("tab:a")).await;
        assert_eq!(*state.tx_owner.lock().unwrap(), None);
    }

    /// "Run without timeout" against a real server: the server's own
    /// timeout stops a statement; lifted, the same statement runs; put back,
    /// the session has its timeout again — also after a failed transaction,
    /// whose ROLLBACK restores it.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires live PostgreSQL (TUPLENEST_TEST_PG_*)"]
    async fn run_without_timeout_lifts_the_limit_for_one_statement_and_puts_it_back() {
        let pw = std::env::var("TUPLENEST_TEST_PG_PASSWORD").ok();
        let mut cfg = live_config();
        cfg.default_statement_timeout_ms = 200;
        let mut session: Session = tuplenest_driver_postgres::PostgresDriver
            .connect_concrete_with_password(cfg, pw.as_deref())
            .await
            .unwrap()
            .into();
        let sleep = "SELECT pg_sleep(0.5)::text";
        let timed_out = first_text(&mut session, sleep).await.unwrap_err();
        assert_eq!(
            timed_out.category,
            tuplenest_driver_api::ErrorCategory::StatementTimeout
        );

        assert_eq!(lift_timeout(&mut session, 200, sleep).await, Ok(Some(200)));
        first_text(&mut session, sleep).await.unwrap();
        // Restored and read back from the server.
        assert!(restore_timeout(&mut session, 200).await);
        assert_eq!(
            first_text(&mut session, "SHOW statement_timeout")
                .await
                .unwrap()
                .as_deref(),
            Some("200ms")
        );
        assert!(first_text(&mut session, sleep).await.is_err());

        // A failed statement inside a transaction: the SET that puts the
        // timeout back is refused, and the ROLLBACK restores it instead.
        first_text(&mut session, "BEGIN").await.unwrap();
        let fails = "SELECT (1 / 0)::text";
        assert_eq!(lift_timeout(&mut session, 200, fails).await, Ok(Some(200)));
        assert!(first_text(&mut session, fails).await.is_err());
        // The restore cannot be confirmed in the failed transaction...
        assert!(!restore_timeout(&mut session, 200).await);
        // ...so the session is unsure: nothing but a ROLLBACK runs.
        let state = empty_state();
        state
            .timeout_unsure
            .store(true, std::sync::atomic::Ordering::SeqCst);
        *state.session_timeout.lock().unwrap() = SessionTimeout {
            ms: 200,
            ..Default::default()
        };
        let refused = ensure_timeout(&state, &mut session, "SELECT 1").await;
        assert!(refused.unwrap_err().contains("could not be restored"));
        assert!(ensure_timeout(&state, &mut session, "ROLLBACK")
            .await
            .is_ok());
        first_text(&mut session, "ROLLBACK").await.unwrap();
        // Back outside the transaction the next statement re-applies and
        // confirms it, and the session is sure again.
        assert!(ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .is_ok());
        assert!(!state
            .timeout_unsure
            .load(std::sync::atomic::Ordering::SeqCst));

        // Restored inside a healthy transaction, the SET would be undone by
        // a ROLLBACK, so the session stays unsure until it is outside one.
        state
            .timeout_unsure
            .store(true, std::sync::atomic::Ordering::SeqCst);
        first_text(&mut session, "SET statement_timeout = 0")
            .await
            .unwrap();
        first_text(&mut session, "BEGIN").await.unwrap();
        assert!(ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .is_ok());
        assert!(state
            .timeout_unsure
            .load(std::sync::atomic::Ordering::SeqCst));
        first_text(&mut session, "ROLLBACK").await.unwrap();
        assert!(ensure_timeout(&state, &mut session, "SELECT 1")
            .await
            .is_ok());
        assert_eq!(
            first_text(&mut session, "SHOW statement_timeout")
                .await
                .unwrap()
                .as_deref(),
            Some("200ms")
        );
        assert!(!state
            .timeout_unsure
            .load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            first_text(&mut session, "SHOW statement_timeout")
                .await
                .unwrap()
                .as_deref(),
            Some("200ms")
        );

        // A session without a timeout has nothing to lift, and is not sent a SET.
        assert_eq!(lift_timeout(&mut session, 0, sleep).await, Ok(None));
        // A statement that opens or ends a transaction is not lifted: its
        // restore would land on the other side of the boundary.
        assert!(lift_timeout(&mut session, 200, "begin").await.is_err());
        assert!(lift_timeout(&mut session, 200, "/* x */ COMMIT;")
            .await
            .is_err());
    }

    /// When the server session `pid` started, as the monitor reports it.
    async fn backend_started(s: &tuplenest_driver_postgres::PostgresSession, pid: i32) -> i64 {
        use tuplenest_driver_api::DatabaseSession;
        let activity = s
            .metadata(tuplenest_driver_api::MetadataRequest::ServerActivity)
            .await
            .unwrap()
            .payload;
        activity["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["pid"] == pid)
            .and_then(|r| r["backendStart"].as_i64())
            .expect("the session is listed")
    }

    /// The whole backend path against a real server: terminate the idle live
    /// session from a second connection, and the close watch — not a failed
    /// statement — closes the slot and produces the event the WebView reads.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires live PostgreSQL (TUPLENEST_TEST_PG_*)"]
    async fn a_terminated_idle_session_is_closed_and_reported() {
        let pw = std::env::var("TUPLENEST_TEST_PG_PASSWORD").ok();
        let connect = || async {
            tuplenest_driver_postgres::PostgresDriver
                .connect_concrete_with_password(live_config(), pw.as_deref())
                .await
                .unwrap()
        };
        let mut session = connect().await;
        let killer = connect().await;
        let watch = session.take_close_watch().unwrap();
        let pid: i32 = {
            struct FirstText(StdMutex<Option<String>>);
            #[async_trait]
            impl BatchSink for FirstText {
                async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
                    if let Some(CellValue::Text(t)) = batch.rows.first().and_then(|r| r.first()) {
                        *self.0.lock().unwrap() = Some(t.clone());
                    }
                    Ok(())
                }
            }
            let sink = FirstText(StdMutex::new(None));
            session
                .execute(
                    QueryRequest {
                        execution_id: ExecutionId::new(),
                        sql: "SELECT pg_backend_pid()::text".into(),
                        params: vec![],
                        row_limit: 0,
                    },
                    &sink,
                )
                .await
                .unwrap();
            let pid = sink.0.lock().unwrap().clone().unwrap();
            pid.parse::<i32>().unwrap()
        };
        // An open transaction, as in the audit case: the server rolls it back.
        session
            .begin(tuplenest_driver_api::TransactionOptions::default())
            .await
            .unwrap();
        let state = empty_state();
        *state.session.lock().await = Some(session.into());
        let g = state.next_generation();

        let started = backend_started(&killer, pid).await;
        assert_eq!(
            killer.admin_backend(pid, started, true).await.unwrap(),
            Some(true)
        );
        let lost = tokio::time::timeout(std::time::Duration::from_secs(5), watch.wait())
            .await
            .unwrap();
        let event = on_session_closed(&state, g, lost).await.expect("reported");
        assert_eq!(event.generation, g);
        assert_eq!(event.sqlstate.as_deref(), Some("57P01"));
        assert!(event.message.starts_with("Connection lost: "), "{event:?}");
        assert!(state.session.lock().await.is_none(), "slot closed");
    }

    /// Disconnect used to wait for a running query to finish by itself, since
    /// `pg_query` holds the session lock throughout. It must cancel instead.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires live PostgreSQL (TUPLENEST_TEST_PG_*)"]
    async fn taking_the_session_cancels_a_running_query_instead_of_waiting() {
        let env = |k: &str, d: &str| std::env::var(k).unwrap_or_else(|_| d.into());
        let config = tuplenest_driver_api::ConnectionConfig {
            driver_id: "postgres".into(),
            name: "t".into(),
            environment: tuplenest_driver_api::Environment::Dev,
            read_only: false,
            host: env("TUPLENEST_TEST_PG_HOST", "localhost"),
            port: env("TUPLENEST_TEST_PG_PORT", "5432").parse().unwrap(),
            database: env("TUPLENEST_TEST_PG_DB", "postgres"),
            username: env("TUPLENEST_TEST_PG_USER", "postgres"),
            secret_ref: None,
            tls_mode: tuplenest_driver_api::TlsMode::Disabled,
            tls_ca_path: None,
            options: Default::default(),
            default_statement_timeout_ms: 0,
        };
        let pw = std::env::var("TUPLENEST_TEST_PG_PASSWORD").ok();
        let session = tuplenest_driver_postgres::PostgresDriver
            .connect_concrete_with_password(config, pw.as_deref())
            .await
            .unwrap();
        let state = std::sync::Arc::new(PgState::new(
            tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap(),
        ));
        *state.cancel.lock().unwrap() = Some(CancelHandle::Postgres(session.cancel_handle()));
        *state.session.lock().await = Some(session.into());

        // One query running, and a second one queued behind it on the lock —
        // tokio's mutex is FIFO, so the queued one gets the lock next and has
        // to be cancelled as well.
        let sleep = |st: std::sync::Arc<PgState>| {
            tokio::spawn(async move {
                let mut g = st.session.lock().await;
                let req = QueryRequest {
                    execution_id: ExecutionId::new(),
                    sql: "SELECT pg_sleep(30)".into(),
                    params: vec![],
                    row_limit: 0,
                };
                struct NullSink;
                #[async_trait]
                impl BatchSink for NullSink {
                    async fn deliver(&self, _: RowBatch) -> Result<(), Box<DriverError>> {
                        Ok(())
                    }
                }
                g.as_mut().unwrap().execute(req, &NullSink).await
            })
        };
        let running = sleep(state.clone());
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let queued = sleep(state.clone());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;

        let started = std::time::Instant::now();
        let slot = lock_session(&state).await.unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(16),
            "waited for the queries instead of cancelling them"
        );
        drop(slot);
        assert!(
            running.await.unwrap().is_err(),
            "the running query should have been cancelled"
        );
        assert!(
            queued.await.unwrap().is_err(),
            "the queued query should have been cancelled"
        );
    }

    /// Phase 2 safety verification, guarantee 2. Found while verifying: a
    /// COMMIT typed into a transaction that has already failed is sent to the
    /// server as it was typed (`batch_execute`, the simple-query protocol),
    /// before the read-only checks run. The simple-query protocol runs every
    /// statement in the text, so `COMMIT; BEGIN READ WRITE; DELETE …; COMMIT`
    /// opens a read-write transaction and writes on a read-only profile.
    ///
    /// Here, not in `live_pg.rs`: CI runs that file with `--include-ignored`,
    /// and this test fails until the driver is fixed.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires live PostgreSQL"]
    async fn a_read_only_session_cannot_write_through_the_commit_of_a_failed_transaction() {
        #[derive(Default)]
        struct Rows(StdMutex<Vec<Vec<CellValue>>>);
        #[async_trait]
        impl BatchSink for Rows {
            async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
                self.0.lock().unwrap().extend(batch.rows);
                Ok(())
            }
        }
        let req = |sql: &str| QueryRequest {
            execution_id: ExecutionId::new(),
            sql: sql.into(),
            params: vec![],
            row_limit: 0,
        };
        let pw = std::env::var("TUPLENEST_TEST_PG_PASSWORD").ok();
        let connect = |read_only: bool| {
            let pw = pw.clone();
            async move {
                let mut config = live_config();
                config.read_only = read_only;
                tuplenest_driver_postgres::PostgresDriver
                    .connect_concrete_with_password(config, pw.as_deref())
                    .await
                    .unwrap()
            }
        };
        let mut rw = connect(false).await;
        for sql in [
            "DROP TABLE IF EXISTS tn_p2_commit_chain",
            "CREATE TABLE tn_p2_commit_chain (x int)",
            "INSERT INTO tn_p2_commit_chain VALUES (1)",
        ] {
            rw.execute(req(sql), &Rows::default()).await.unwrap();
        }

        let mut ro = connect(true).await;
        ro.execute(req("BEGIN"), &Rows::default()).await.unwrap();
        assert!(ro
            .execute(req("SELECT 1/0"), &Rows::default())
            .await
            .is_err());
        // Refused or reported as rolled back: either way nothing may change.
        let _ = ro
            .execute(
                req("COMMIT; BEGIN READ WRITE; DELETE FROM tn_p2_commit_chain; COMMIT"),
                &Rows::default(),
            )
            .await;

        let left = Rows::default();
        rw.execute(req("SELECT count(*)::text FROM tn_p2_commit_chain"), &left)
            .await
            .unwrap();
        let count = match &left.0.lock().unwrap()[0][0] {
            CellValue::Text(t) => t.clone(),
            other => format!("{other:?}"),
        };
        rw.execute(req("DROP TABLE tn_p2_commit_chain"), &Rows::default())
            .await
            .unwrap();
        assert_eq!(count, "1", "the read-only session deleted the row");
    }

    fn state_tagged(env: Option<&str>) -> PgState {
        let state = empty_state();
        *state.cache_key.lock().unwrap() = Some("ops@db.internal:5432/app".into());
        *state.connected_env.lock().unwrap() = env.map(String::from);
        state
    }

    /// Phase 2 safety verification, guarantees 4 and 6. `run_query` writes
    /// the audit row first, and `record_history` drops the SQL text, when
    /// this says the session is production. Neither can run here without a
    /// Tauri runtime, so this pins the input both decisions read.
    #[test]
    fn a_prod_session_is_audited_and_keeps_no_sql_in_history() {
        let (key, env) = session_identity(&state_tagged(Some("prod")));
        assert_eq!(key, "ops@db.internal:5432/app");
        assert!(is_audited(env.as_deref()));
        for env in [Some("dev"), Some("test"), None] {
            assert!(
                !is_audited(session_identity(&state_tagged(env)).1.as_deref()),
                "{env:?}"
            );
        }
    }

    #[test]
    fn a_dry_run_is_marked_in_history_and_on_prod_keeps_only_the_marker() {
        assert_eq!(
            history_sql_text("DELETE FROM t WHERE id = 1", false, true).as_deref(),
            Some("-- tuplenest:dry-run\nDELETE FROM t WHERE id = 1")
        );
        assert_eq!(
            history_sql_text("DELETE FROM t WHERE id = 1", true, true).as_deref(),
            Some("-- tuplenest:dry-run")
        );
        assert_eq!(history_sql_text("DELETE FROM t", true, false), None);
        assert!(
            !history_sql_text("ALTER ROLE r PASSWORD 'hunter2'", false, true)
                .unwrap()
                .contains("hunter2")
        );
    }

    /// A dry run's audit row is the statement, marked, written before it runs.
    #[test]
    fn a_dry_run_is_audited_with_its_marker() {
        let store = StdMutex::new(tuplenest_workspace_store::Store::open_in_memory().unwrap());
        let sql = crate::guard::dry_run_record("DELETE FROM t WHERE id = 1");
        audit_before_run(&store, "k", "prod", &sql).unwrap();
        let rows = store.lock().unwrap().audit_list(10).unwrap();
        assert_eq!(
            rows[0].sql_text,
            "-- tuplenest:dry-run\nDELETE FROM t WHERE id = 1"
        );
    }

    /// TN-033. Staging is audited from the window as it is from MCP
    /// (`mcp::tests::prod_and_staging_statements_are_audited_before_they_run`),
    /// and the row says staging.
    #[test]
    fn a_staging_session_is_audited_before_it_runs() {
        let env = session_identity(&state_tagged(Some("staging"))).1;
        assert!(is_audited(env.as_deref()));
        let store = StdMutex::new(tuplenest_workspace_store::Store::open_in_memory().unwrap());
        audit_before_run(&store, "k", env.as_deref().unwrap(), "SELECT 1").unwrap();
        let rows = store.lock().unwrap().audit_list(10).unwrap();
        assert_eq!(rows[0].environment.as_deref(), Some("staging"));
    }

    fn app_with_profile() -> crate::AppState {
        let store = tuplenest_workspace_store::Store::open_in_memory().unwrap();
        store
            .connection_upsert(&tuplenest_workspace_store::ConnectionRecord {
                id: "p1".into(),
                name: "prod".into(),
                engine: "postgres".into(),
                environment: Some("prod".into()),
                color: None,
                read_only: false,
                host: "prod.db".into(),
                port: 5432,
                database: "app".into(),
                username: "svc".into(),
                secret_ref: Some("tn-secret-prod".into()),
                tls_mode: "verify-full".into(),
                tls_ca_path: None,
                ssh_json: None,
                options_json: None,
                statement_timeout_ms: 0,
            })
            .unwrap();
        crate::AppState {
            store: std::sync::Mutex::new(store),
            _log_guard: None,
        }
    }

    fn params(host: &str, secret: Option<&str>) -> PgParams {
        serde_json::from_value(serde_json::json!({
            "host": host, "port": 5432, "database": "app", "username": "svc",
            "secretRef": secret, "tlsMode": "verify-full"
        }))
        .unwrap()
    }

    /// Connection setting > environment default > none, decided at connect
    /// and handed to the driver as the session's `SET statement_timeout`.
    #[test]
    fn the_session_timeout_is_the_connections_then_its_environments_then_built_in() {
        let app = |row: Option<serde_json::Value>| {
            let store = tuplenest_workspace_store::Store::open_in_memory().unwrap();
            if let Some(row) = row {
                store
                    .setting_set(crate::run_settings::SETTINGS_KEY, &row)
                    .unwrap();
            }
            crate::AppState {
                store: std::sync::Mutex::new(store),
                _log_guard: None,
            }
        };
        let on = app(Some(serde_json::json!({
            "heavyWarn": true,
            "timeouts": { "prod": 60000, "untagged": 5000 }
        })));
        let asked = |env: Option<&str>, own: Option<u64>| {
            let mut p = params("db.example", None);
            p.environment = env.map(str::to_owned);
            p.statement_timeout_ms = own;
            p
        };
        use crate::run_settings::TimeoutSource;

        let (p, t) = with_timeout_default(&on, asked(Some("prod"), Some(1_500)));
        assert_eq!((t.ms, t.source), (1_500, TimeoutSource::Connection));
        assert_eq!(p.to_config().unwrap().default_statement_timeout_ms, 1_500);

        let (p, t) = with_timeout_default(&on, asked(Some("prod"), Some(0)));
        assert_eq!((t.ms, t.source), (60_000, TimeoutSource::Environment));
        assert_eq!(p.to_config().unwrap().default_statement_timeout_ms, 60_000);

        let (_, t) = with_timeout_default(&on, asked(None, None));
        assert_eq!((t.ms, t.source), (5_000, TimeoutSource::Environment));

        // Not set anywhere: the built-in default, so every query has a limit.
        let (p, t) = with_timeout_default(&on, asked(Some("dev"), None));
        assert_eq!((t.ms, t.source), (300_000, TimeoutSource::Environment));
        assert_eq!(p.to_config().unwrap().default_statement_timeout_ms, 300_000);
        let (_, t) = with_timeout_default(&app(None), asked(Some("prod"), None));
        assert_eq!(t.ms, 60_000);

        // SQLite gets the same limit, enforced by the driver's own timer.
        let mut file = asked(Some("prod"), None);
        file.engine = Some("sqlite".into());
        let (_, t) = with_timeout_default(&on, file);
        assert_eq!((t.ms, t.sqlite), (60_000, true));
    }

    fn approve(
        state: &PgState,
        sql: &str,
        params: &str,
        dry_run: bool,
        env: Option<&str>,
    ) -> String {
        let token = ExecutionId::new().to_string();
        state.approvals.lock().unwrap().push(Approval {
            token: token.clone(),
            sql: sql.into(),
            params: params.into(),
            dry_run,
            generation: state.current_generation(),
            env: env.map(str::to_owned),
            issued: std::time::Instant::now(),
        });
        token
    }

    #[test]
    fn a_statement_that_asks_first_runs_only_with_its_own_single_use_confirmation() {
        let state = empty_state();
        *state.connected_env.lock().unwrap() = Some("prod".into());
        let del = "delete from orders where id = 1";
        let none = params_key(&None);

        // No confirmation: refused, with the prefix the window recognises.
        let e = check_confirmed(&state, del, &none, false, None).unwrap_err();
        assert!(e.starts_with(NEEDS_CONFIRMATION), "{e}");
        // A plain read needs none.
        assert!(check_confirmed(&state, "select 1", &none, false, None).is_ok());

        // Its own confirmation works once.
        let t = approve(&state, del, &none, false, Some("prod"));
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_ok());
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());

        // Not for another statement, other parameters, or a real run when it
        // was given for a dry run.
        let t = approve(&state, del, &none, false, Some("prod"));
        assert!(check_confirmed(
            &state,
            "delete from orders where id = 2",
            &none,
            false,
            Some(&t)
        )
        .is_err());
        let t = approve(&state, del, &none, false, Some("prod"));
        assert!(check_confirmed(&state, del, "[2]", false, Some(&t)).is_err());
        let t = approve(&state, del, &none, true, Some("prod"));
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());

        // Not after the session was replaced, nor on another environment.
        let t = approve(&state, del, &none, false, Some("prod"));
        state.next_generation();
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());
        let t = approve(&state, del, &none, false, Some("staging"));
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());

        // Not once it has expired.
        let t = approve(&state, del, &none, false, Some("prod"));
        state.approvals.lock().unwrap()[0].issued = std::time::Instant::now()
            .checked_sub(APPROVAL_TTL + std::time::Duration::from_secs(1))
            .unwrap();
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());

        // A new session forgets every confirmation.
        approve(&state, del, &none, false, Some("prod"));
        forget_session_context(&state);
        assert!(state.approvals.lock().unwrap().is_empty());
    }

    #[test]
    fn one_confirmation_is_used_once_even_by_concurrent_requests() {
        let state = std::sync::Arc::new(empty_state());
        *state.connected_env.lock().unwrap() = Some("prod".into());
        let del = "delete from orders where id = 1";
        let none = params_key(&None);
        for _ in 0..50 {
            let t = approve(&state, del, &none, false, Some("prod"));
            let ok = std::thread::scope(|s| {
                let runs: Vec<_> = (0..8)
                    .map(|_| {
                        let (state, t, none) = (&state, &t, &none);
                        s.spawn(move || check_confirmed(state, del, none, false, Some(t)).is_ok())
                    })
                    .collect();
                runs.into_iter()
                    .filter_map(|r| r.join().unwrap().then_some(()))
                    .count()
            });
            assert_eq!(ok, 1);
        }
        // A wrong use burns it too: it cannot be retried for the right SQL.
        let t = approve(&state, del, &none, false, Some("prod"));
        assert!(check_confirmed(
            &state,
            "delete from orders where id = 2",
            &none,
            false,
            Some(&t)
        )
        .is_err());
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());
    }

    #[test]
    fn retagging_the_connected_profile_takes_effect_now() {
        let state = empty_state();
        *state.cache_key.lock().unwrap() = Some("k1".into());
        *state.connected_env.lock().unwrap() = Some("dev".into());
        let del = "delete from orders where id = 1";
        let none = params_key(&None);
        assert!(check_confirmed(&state, del, &none, false, None).is_ok());
        // Another profile's tag changes nothing here.
        state.retag_if_connected(&[Some("k2".into()), None], Some("prod".into()));
        assert!(check_confirmed(&state, del, &none, false, None).is_ok());
        // This one's does, at once.
        let t = approve(&state, del, &none, false, Some("dev"));
        state.retag_if_connected(&[Some("k1".into()), None], Some("prod".into()));
        assert!(check_confirmed(&state, del, &none, false, None).is_err());
        assert!(state.approvals.lock().unwrap().is_empty());
        assert!(check_confirmed(&state, del, &none, false, Some(&t)).is_err());
    }

    #[test]
    fn a_transaction_belongs_to_its_tab_and_only_that_tab_ends_it() {
        let state = empty_state();
        // No transaction: anyone runs anything.
        assert!(check_tx_owner(&state, None, "select 1", false).is_ok());
        *state.tx_owner.lock().unwrap() = Some("tab:a".into());

        // The owner does anything.
        for sql in ["select 1", "COMMIT", "rollback"] {
            assert!(
                check_tx_owner(&state, Some("tab:a"), sql, false).is_ok(),
                "{sql}"
            );
        }
        assert!(check_tx_owner(&state, Some("tab:a"), "delete from t where id = 1", true).is_ok());

        // Another tab shares the session, as in psql, but cannot end the
        // transaction, open another, or dry-run inside it.
        assert!(check_tx_owner(&state, Some("tab:b"), "select 1", false).is_ok());
        for sql in [
            "COMMIT",
            "end",
            "ROLLBACK",
            "BEGIN",
            "SAVEPOINT s",
            "RELEASE s",
        ] {
            let e = check_tx_owner(&state, Some("tab:b"), sql, false).unwrap_err();
            assert!(e.contains("another tab"), "{sql}: {e}");
        }
        assert!(check_tx_owner(&state, Some("tab:b"), "delete from t where id = 1", true).is_err());

        // A notebook or a dashboard runs nothing in it.
        for caller in [Some("notebook:n1"), None] {
            let e = check_tx_owner(&state, caller, "select 1", false).unwrap_err();
            assert!(e.contains("open in an editor tab"), "{caller:?}: {e}");
        }

        // A new session forgets the owner.
        forget_session_context(&state);
        assert!(check_tx_owner(&state, None, "select 1", false).is_ok());
    }

    #[test]
    fn transaction_control_and_rollback_are_recognised_after_comments() {
        for sql in [
            "BEGIN",
            "begin;",
            "-- c\nSTART TRANSACTION",
            "COMMIT",
            "end",
            "ROLLBACK",
            "abort",
            "SAVEPOINT a",
            "RELEASE a",
            "PREPARE TRANSACTION 'x'",
        ] {
            assert!(is_transaction_control(sql), "{sql}");
        }
        for sql in [
            "SELECT 1",
            "PREPARE p AS SELECT 1",
            "UPDATE t SET begin = 1",
        ] {
            assert!(!is_transaction_control(sql), "{sql}");
        }
        assert!(is_rollback("rollback;"));
        assert!(is_rollback("/* x */ ABORT"));
        assert!(!is_rollback("ROLLBACK TO SAVEPOINT a"));
        assert!(!is_rollback("ROLLBACK PREPARED 'x'"));
        assert!(!is_rollback("SELECT 1"));
    }

    #[test]
    fn terminating_on_prod_or_staging_needs_the_pid_typed_and_cancel_does_not() {
        for env in ["prod", "staging"] {
            assert!(admin_confirmed(Some(env), 42, true, None).is_err());
            assert!(admin_confirmed(Some(env), 42, true, Some("41")).is_err());
            assert!(admin_confirmed(Some(env), 42, true, Some(" 42 ")).is_ok());
            assert!(admin_confirmed(Some(env), 42, false, None).is_ok());
        }
        for env in [Some("dev"), Some("test"), None] {
            assert!(admin_confirmed(env, 42, true, None).is_ok());
        }
        assert_eq!(
            admin_record(42, 1_700_000_000_000_000, true),
            "SELECT pg_terminate_backend(42) -- session started 1700000000000000 µs after the epoch"
        );
    }

    #[test]
    fn a_failed_dry_run_says_what_became_of_it_and_never_claims_an_unconfirmed_rollback() {
        use tuplenest_driver_api::{dry_run, DryRunScope, ErrorCategory};
        let plain = DriverError::new(ErrorCategory::Syntax, "Syntax error");
        assert!(dry_run_outcome(&plain, false).contains("failed and was rolled back"));
        let cancelled = DriverError::cancelled();
        assert!(dry_run_outcome(&cancelled, false).contains("cancelled and rolled back"));
        let lost = DriverError::new(ErrorCategory::Network, "Connection closed");
        let said = dry_run_outcome(&lost, true);
        assert!(said.contains("not committed") && !said.contains("was rolled back"));
        let unconfirmed = dry_run::not_rolled_back(DryRunScope::Transaction, &lost);
        let said = dry_run_outcome(&unconfirmed, true);
        assert!(said.contains("NOT confirmed") && !said.contains("was rolled back"));
        let refused = dry_run::unresolved_refusal();
        assert_eq!(dry_run_outcome(&refused, false), "Nothing was run.");
    }

    #[test]
    fn a_saved_password_only_goes_to_its_own_server() {
        // A compromised WebView could send a prod profile's ref with
        // host: "evil" and TLS off, and receive the password in cleartext.
        let app = app_with_profile();
        let pg = PgState::new(tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap());
        assert!(authorize_secret(&app, &pg, &params("prod.db", Some("tn-secret-prod"))).is_ok());
        assert!(
            authorize_secret(&app, &pg, &params("evil.example", Some("tn-secret-prod"))).is_err()
        );
        let mut other_user = params("prod.db", Some("tn-secret-prod"));
        other_user.username = "postgres".into();
        assert!(authorize_secret(&app, &pg, &other_user).is_err());
        assert!(authorize_secret(&app, &pg, &params("anywhere", None)).is_ok());
        // Same address, weaker channel: the downgrade this binding stops.
        let mut plaintext = params("prod.db", Some("tn-secret-prod"));
        plaintext.tls_mode = Some("disabled".into());
        assert!(
            authorize_secret(&app, &pg, &plaintext).is_err(),
            "TLS downgrade must be refused"
        );
        let mut via_bastion = params("prod.db", Some("tn-secret-prod"));
        via_bastion.ssh = Some(SshParams {
            host: "attacker.example".into(),
            port: 22,
            username: "x".into(),
            key_path: "~/.ssh/id_ed25519".into(),
            fingerprint: "SHA256:attacker".into(),
            passphrase_ref: None,
        });
        assert!(
            authorize_secret(&app, &pg, &via_bastion).is_err(),
            "a different SSH hop must be refused"
        );
        // A password typed into the form this session may be tried anywhere.
        pg.fresh_secrets
            .lock()
            .unwrap()
            .insert("tn-secret-new".into());
        assert!(authorize_secret(&app, &pg, &params("new.db", Some("tn-secret-new"))).is_ok());
        // Once its profile is saved, a fresh ref is bound like any other.
        pg.bind_secret("tn-secret-new");
        assert!(authorize_secret(&app, &pg, &params("new.db", Some("tn-secret-new"))).is_err());
    }

    fn bastion(passphrase_ref: Option<&str>) -> SshParams {
        SshParams {
            host: "bastion.internal".into(),
            port: 22,
            username: "deploy".into(),
            key_path: "/home/u/.ssh/id_ed25519".into(),
            fingerprint: "SHA256:bastion".into(),
            passphrase_ref: passphrase_ref.map(str::to_owned),
        }
    }

    /// A tunnelled prod profile whose key is encrypted.
    fn app_with_tunnelled_profile() -> crate::AppState {
        let app = app_with_profile();
        app.store
            .lock()
            .unwrap()
            .connection_upsert(&tuplenest_workspace_store::ConnectionRecord {
                id: "p2".into(),
                name: "prod via bastion".into(),
                engine: "postgres".into(),
                environment: Some("prod".into()),
                color: None,
                read_only: true,
                host: "10.0.0.5".into(),
                port: 5432,
                database: "app".into(),
                username: "svc".into(),
                secret_ref: None,
                tls_mode: "verify-full".into(),
                tls_ca_path: None,
                ssh_json: Some(serde_json::to_string(&bastion(Some("tn-pp-prod"))).unwrap()),
                options_json: None,
                statement_timeout_ms: 0,
            })
            .unwrap();
        app
    }

    fn tunnelled(ssh: SshParams) -> PgParams {
        let mut p = params("10.0.0.5", None);
        p.ssh = Some(ssh);
        p
    }

    #[test]
    fn a_saved_passphrase_only_opens_its_own_tunnel() {
        let app = app_with_tunnelled_profile();
        let pg = PgState::new(tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap());
        // Its own connection: allowed.
        assert!(authorize_secret(&app, &pg, &tunnelled(bastion(Some("tn-pp-prod")))).is_ok());
        // The same passphrase through a bastion of the WebView's choosing.
        let mut elsewhere = bastion(Some("tn-pp-prod"));
        elsewhere.host = "attacker.example".into();
        let err = authorize_secret(&app, &pg, &tunnelled(elsewhere)).unwrap_err();
        assert!(err.contains("passphrase"), "{err}");
        // …or with a different key file.
        let mut other_key = bastion(Some("tn-pp-prod"));
        other_key.key_path = "/tmp/other".into();
        assert!(authorize_secret(&app, &pg, &tunnelled(other_key)).is_err());
        // A ref no profile owns, not typed this session.
        assert!(authorize_secret(&app, &pg, &tunnelled(bastion(Some("tn-unknown")))).is_err());
        // A passphrase typed this session may be tried anywhere.
        pg.fresh_secrets.lock().unwrap().insert("tn-pp-new".into());
        let mut new_hop = bastion(Some("tn-pp-new"));
        new_hop.host = "new-bastion".into();
        assert!(authorize_secret(&app, &pg, &tunnelled(new_hop)).is_ok());
        // An empty ref is no ref.
        assert!(authorize_secret(&app, &pg, &tunnelled(bastion(Some("")))).is_ok());
    }

    /// Entering the passphrase again gives the form a fresh ref. That must not
    /// make the profile look like a different connection: its prod tag and
    /// read-only flag would silently stop applying.
    #[test]
    fn a_new_passphrase_ref_is_still_the_same_connection() {
        let app = app_with_tunnelled_profile();
        let saved = app
            .store
            .lock()
            .unwrap()
            .connection_get("p2")
            .unwrap()
            .unwrap();
        assert!(profile_matches(
            &saved,
            &tunnelled(bastion(Some("tn-pp-fresh")))
        ));
        assert!(profile_matches(&saved, &tunnelled(bastion(None))));
        let p = with_profile_policy(&app, tunnelled(bastion(Some("tn-pp-fresh"))));
        assert_eq!(p.environment.as_deref(), Some("prod"));
        assert_eq!(p.read_only, Some(true));
        // A real change of hop is still a different connection.
        let mut moved = bastion(Some("tn-pp-prod"));
        moved.username = "root".into();
        assert!(!profile_matches(&saved, &tunnelled(moved)));
    }

    #[test]
    fn ssh_json_without_a_passphrase_ref_still_parses_and_round_trips() {
        let old = r#"{"host":"b","port":22,"username":"u","keyPath":"/k","fingerprint":""}"#;
        let ssh: SshParams = serde_json::from_str(old).unwrap();
        assert_eq!(ssh.passphrase_ref, None);
        // Nothing new is written for a key without a passphrase.
        assert!(!serde_json::to_string(&ssh).unwrap().contains("passphrase"));
        let with = serde_json::to_string(&bastion(Some("tn-pp"))).unwrap();
        assert!(with.contains(r#""passphraseRef":"tn-pp""#), "{with}");
    }

    #[test]
    fn the_tunnel_gets_the_resolved_passphrase() {
        let cfg = bastion(Some("tn-pp")).tunnel_config("db", 5432, Some("s3cret".into()));
        assert!(matches!(
            cfg.auth,
            tuplenest_ssh_core::SshAuth::KeyFile { passphrase: Some(ref p), .. } if p == "s3cret"
        ));
        let cfg = bastion(None).tunnel_config("db", 5432, None);
        assert!(matches!(
            cfg.auth,
            tuplenest_ssh_core::SshAuth::KeyFile {
                passphrase: None,
                ..
            }
        ));
    }

    #[test]
    fn non_finite_floats_are_shown_as_postgres_spells_them_not_as_null() {
        assert_eq!(
            cell_to_json(CellValue::Float(f64::NAN)),
            serde_json::json!("NaN")
        );
        assert_eq!(
            cell_to_json(CellValue::Float(f64::INFINITY)),
            serde_json::json!("Infinity")
        );
        assert_eq!(
            cell_to_json(CellValue::Float(f64::NEG_INFINITY)),
            serde_json::json!("-Infinity")
        );
        assert_eq!(cell_to_json(CellValue::Float(1.5)), serde_json::json!(1.5));
    }

    #[test]
    fn a_row_written_cell_by_cell_is_the_bytes_the_value_tree_serialized_to() {
        let json =
            |v: serde_json::Value| CellValue::Json(serde_json::value::to_raw_value(&v).unwrap());
        let other = |s: &str| CellValue::other(s.into(), "interval".into());
        let safe = JS_MAX_SAFE_INTEGER as i64;
        let cells = vec![
            CellValue::Null,
            CellValue::Bool(true),
            CellValue::Bool(false),
            // int2/int4/int8, and int8 either side of 2^53.
            CellValue::Int(0),
            CellValue::Int(-1),
            CellValue::Int(42),
            CellValue::Int(safe),
            CellValue::Int(-safe),
            CellValue::Int(safe + 1),
            CellValue::Int(-safe - 1),
            CellValue::Int(9_007_199_254_740_993),
            CellValue::Int(i64::MAX),
            CellValue::Int(i64::MIN),
            // float4 (widened) and float8, finite and not.
            CellValue::Float(0.0),
            CellValue::Float(-0.0),
            CellValue::Float(1.5),
            CellValue::Float(-2.0),
            CellValue::Float(0.1),
            CellValue::Float(0.1_f32 as f64),
            CellValue::Float(1e21),
            CellValue::Float(1e-7),
            CellValue::Float(123456789012345680.0),
            CellValue::Float(f64::MAX),
            CellValue::Float(f64::MIN_POSITIVE),
            CellValue::Float(5e-324),
            CellValue::Float(f64::NAN),
            CellValue::Float(f64::INFINITY),
            CellValue::Float(f64::NEG_INFINITY),
            // Text, and what the driver renders as text: numeric, arrays.
            CellValue::Text(String::new()),
            CellValue::Text("plain".into()),
            CellValue::Text("quote \" backslash \\ slash / tab \t nl \n cr \r".into()),
            CellValue::Text((0u8..0x20).map(char::from).collect()),
            CellValue::Text("\u{7f}\u{80}\u{2028}\u{2029}\u{feff} é ü 日本 🐘".into()),
            CellValue::Text("</script><!-- &amp; '".into()),
            CellValue::Text("12345678901234567890.123456789000".into()),
            CellValue::Text("-0.00".into()),
            CellValue::Text("NaN".into()),
            CellValue::Text("{1,2,NULL}".into()),
            CellValue::Text(r#"{a,"b c","d\"e",NULL,"\\x"}"#.into()),
            CellValue::Text("null".into()),
            // bytea.
            CellValue::Bytes(Box::default()),
            CellValue::Bytes(vec![0].into()),
            CellValue::Bytes((0..=255).collect()),
            // json / jsonb, as the driver hands them over: compact text.
            json(serde_json::json!(null)),
            json(serde_json::json!(true)),
            json(serde_json::json!(0)),
            json(serde_json::json!(-7)),
            json(serde_json::json!(2.5)),
            json(serde_json::json!(18446744073709551615u64)),
            json(serde_json::json!(1.2345678901234568e22)),
            json(serde_json::json!("")),
            json(serde_json::json!("q \" b \\ n \n u \u{1} é 🐘")),
            json(serde_json::json!([])),
            json(serde_json::json!({})),
            json(serde_json::json!([1, "a", null, [2, [3]], {"k": []}])),
            json(serde_json::json!({"b": 1, "a": {"z": [1.5, false], "y": "x,y]"}, "": null})),
            // Everything else: the rendered form.
            other("1 day 02:03:04"),
            other("[1,10)"),
            other("<jsonb of 2097152 bytes — too large to show in a cell>"),
            other("with \"quotes\" and \\ and \n"),
        ];
        let old = |row: &[CellValue]| {
            let values: Vec<serde_json::Value> = row.iter().cloned().map(cell_to_json).collect();
            let mut out = Vec::new();
            serde_json::to_writer(&mut out, &values).unwrap();
            String::from_utf8(out).unwrap()
        };
        let new = |row: &[CellValue]| {
            let mut out = Vec::new();
            write_row(&mut out, row);
            String::from_utf8(out).unwrap()
        };
        // Each cell alone, so a difference names its cell; then as one row,
        // an empty row, and through a reused buffer as the sink does.
        for cell in &cells {
            let row = std::slice::from_ref(cell);
            assert_eq!(new(row), old(row), "{cell:?}");
        }
        assert_eq!(new(&cells), old(&cells));
        assert_eq!(new(&[]), "[]");
        assert_eq!(old(&[]), "[]");
        let mut buf = b"left over from the row before".to_vec();
        buf.clear();
        write_row(&mut buf, &cells);
        assert_eq!(String::from_utf8(buf).unwrap(), old(&cells));
        // And the reference is not vacuous: the shapes that matter, spelled out.
        assert_eq!(
            new(&[
                CellValue::Null,
                CellValue::Int(9_007_199_254_740_993),
                CellValue::Float(f64::NAN),
                CellValue::Float(1.0),
                CellValue::Bytes(vec![0x00, 0xab, 0xff].into()),
                CellValue::Text("a\"b\n".into()),
                json(serde_json::json!({"b": [1, null], "a": "x"})),
            ]),
            r#"[null,"9007199254740993","NaN",1.0,"\\x00abff","a\"b\n","{\"a\":\"x\",\"b\":[1,null]}"]"#
        );
    }

    #[tokio::test]
    async fn the_old_result_goes_when_the_new_one_has_rows_and_only_then() {
        let old_result = || {
            let mut stored = StoredResult {
                columns: vec![("n".into(), "int4".into())],
                store: tuplenest_result_stream::RowStore::new(10),
                order: None,
                filter: None,
                cells_truncated: 0,
            };
            stored.store.push(&serde_json::json!([1]).to_string());
            StdMutex::new(Some(stored))
        };
        let batch = |sequence, rows: Vec<Vec<CellValue>>, is_last| RowBatch {
            execution_id: ExecutionId::new(),
            sequence,
            // The driver names the columns from the first row it sees.
            columns: if rows.is_empty() && sequence == 0 {
                Vec::new()
            } else {
                vec![tuplenest_driver_api::ColumnMeta {
                    name: "m".into(),
                    db_type: "int4".into(),
                    nullable: None,
                }]
            },
            rows,
            is_last,
        };
        let pageable = |slot: &StdMutex<Option<StoredResult>>| {
            slot.lock()
                .unwrap()
                .as_mut()
                .map(|s| page(s, 0, 10, None).unwrap().get().to_owned())
        };

        // A statement that fails before its first row delivers nothing, and
        // one that returns no rows (UPDATE, SAVEPOINT, an INSERT) delivers
        // one empty batch: the grid's rows stay where they are.
        let slot = old_result();
        let failed = StoreSink::new(Some(&slot), RESULT_STORE_CAP);
        drop(failed);
        assert_eq!(pageable(&slot).as_deref(), Some("[[1]]"));
        let rowless = StoreSink::new(Some(&slot), RESULT_STORE_CAP);
        rowless.deliver(batch(0, vec![], true)).await.unwrap();
        assert!(rowless.inner.into_inner().unwrap().columns.is_empty());
        assert_eq!(pageable(&slot).as_deref(), Some("[[1]]"));

        // A row set is going to replace it: gone with the first batch, while
        // the stream is still running, not once it has ended.
        let query = StoreSink::new(Some(&slot), RESULT_STORE_CAP);
        query
            .deliver(batch(0, vec![vec![CellValue::Int(7)]], false))
            .await
            .unwrap();
        assert!(
            slot.lock().unwrap().is_none(),
            "the old result outlived the first rows of the new one"
        );
        query
            .deliver(batch(1, vec![vec![CellValue::Int(8)]], true))
            .await
            .unwrap();
        let mut new = query.inner.into_inner().unwrap();
        assert_eq!(new.columns, vec![("m".to_string(), "int4".to_string())]);
        assert_eq!(page(&mut new, 0, 10, None).unwrap().get(), "[[7],[8]]");
    }

    #[test]
    fn a_saved_profile_decides_its_environment_and_read_only() {
        // The WebView used to decide both: it could drop "prod" (no audit log,
        // query text in history) or read-only on a profile tagged otherwise.
        let app = app_with_profile();
        let mut p = params("prod.db", Some("tn-secret-prod"));
        p.environment = Some("dev".into());
        p.read_only = Some(false);
        let out = with_profile_policy(&app, p);
        assert_eq!(out.environment.as_deref(), Some("prod"));
        assert_eq!(out.read_only, Some(false)); // the profile is not read-only
                                                // An unsaved connection keeps what it was given.
        let mut q = params("other.db", None);
        q.environment = Some("dev".into());
        assert_eq!(
            with_profile_policy(&app, q).environment.as_deref(),
            Some("dev")
        );
    }

    #[test]
    fn two_profiles_for_one_database_take_the_most_protective_tag() {
        // Found verifying TN-027 in a built app: with a dev profile saved
        // before a prod one for the same connection, a prod session was
        // treated as dev — no audit row, SQL text in history.
        let record = |id: &str, env: Option<&str>, read_only: bool| {
            tuplenest_workspace_store::ConnectionRecord {
                id: id.into(),
                name: id.into(),
                engine: "postgres".into(),
                environment: env.map(str::to_owned),
                color: None,
                read_only,
                host: "shared.db".into(),
                port: 5432,
                database: "app".into(),
                username: "svc".into(),
                secret_ref: None,
                tls_mode: "verify-full".into(),
                tls_ca_path: None,
                ssh_json: None,
                options_json: None,
                statement_timeout_ms: 0,
            }
        };
        let app_with = |records: &[tuplenest_workspace_store::ConnectionRecord]| {
            let store = tuplenest_workspace_store::Store::open_in_memory().unwrap();
            for r in records {
                store.connection_upsert(r).unwrap();
            }
            crate::AppState {
                store: std::sync::Mutex::new(store),
                _log_guard: None,
            }
        };
        let asked = |env: &str, read_only: bool| {
            let mut p = params("shared.db", None);
            p.environment = Some(env.into());
            p.read_only = Some(read_only);
            p
        };

        // In either saved order, and whatever the window asked for.
        for records in [
            vec![
                record("a", Some("dev"), false),
                record("b", Some("prod"), false),
            ],
            vec![
                record("a", Some("prod"), false),
                record("b", Some("dev"), false),
            ],
            vec![
                record("a", Some("test"), false),
                record("b", None, false),
                record("c", Some("prod"), false),
                record("d", Some("staging"), false),
            ],
        ] {
            let app = app_with(&records);
            for env in ["dev", "prod", "staging"] {
                let out = with_profile_policy(&app, asked(env, false));
                assert_eq!(out.environment.as_deref(), Some("prod"), "asked {env}");
            }
        }

        // Staging beats dev and test; what was asked for counts too.
        let app = app_with(&[
            record("a", Some("dev"), false),
            record("b", Some("staging"), false),
        ]);
        assert_eq!(
            with_profile_policy(&app, asked("test", false))
                .environment
                .as_deref(),
            Some("staging")
        );
        let app = app_with(&[record("a", Some("dev"), false)]);
        assert_eq!(
            with_profile_policy(&app, asked("prod", false))
                .environment
                .as_deref(),
            Some("prod")
        );

        // Read-only: forced only when every profile it could be is read-only.
        let app = app_with(&[
            record("ro", Some("dev"), true),
            record("rw", Some("dev"), false),
        ]);
        assert_eq!(
            with_profile_policy(&app, asked("dev", false)).read_only,
            Some(false)
        );
        assert_eq!(
            with_profile_policy(&app, asked("dev", true)).read_only,
            Some(true)
        );
        let app = app_with(&[
            record("ro1", Some("dev"), true),
            record("ro2", Some("prod"), true),
        ]);
        assert_eq!(
            with_profile_policy(&app, asked("dev", false)).read_only,
            Some(true)
        );
    }

    #[test]
    fn hex_matches_the_per_byte_format() {
        let bytes: Vec<u8> = (0..=255).collect();
        let slow: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex(&bytes), slow);
        assert_eq!(hex(&[]), "");
    }

    #[tokio::test]
    async fn a_stored_row_counts_its_text() {
        // 200 NULL columns: 1,001 bytes of text, not 200 inline 32-byte
        // Values — and not what it compresses to.
        let sink = StoreSink::new(None, RESULT_STORE_CAP);
        sink.deliver(wide_batch(0, 1, 200, |_, _| CellValue::Null))
            .await
            .unwrap();
        let inner = sink.inner.into_inner().unwrap();
        assert_eq!(inner.store.bytes(), 200 * 4 + 199 + 2);
    }

    /// `rows` rows of `cols` cells, numbered from `first`.
    fn wide_batch(
        first: usize,
        rows: usize,
        cols: usize,
        cell: impl Fn(usize, usize) -> CellValue,
    ) -> RowBatch {
        RowBatch {
            execution_id: ExecutionId::new(),
            sequence: first as u64,
            columns: (0..cols)
                .map(|i| tuplenest_driver_api::ColumnMeta {
                    name: format!("c{i}"),
                    db_type: if i == 0 { "int8" } else { "text" }.into(),
                    nullable: Some(true),
                })
                .collect(),
            rows: (first..first + rows)
                .map(|r| (0..cols).map(|c| cell(r, c)).collect())
                .collect(),
            is_last: false,
        }
    }

    #[tokio::test]
    async fn truncates_at_the_row_cap() {
        let sink = StoreSink::new(None, RESULT_STORE_CAP);
        for b in 0..6 {
            sink.deliver(wide_batch(b * 10_000, 10_000, 1, |r, _| {
                CellValue::Int(r as i64)
            }))
            .await
            .unwrap();
        }
        let mut inner = sink.inner.into_inner().unwrap();
        inner.store.shrink_to_fit();
        assert_eq!(inner.store.stored(), RESULT_STORE_CAP);
        assert_eq!(inner.store.total_seen(), 60_000);
        assert!(inner.store.truncated());
        // The first N of M: the last kept row is row N - 1.
        let last = page(&mut inner, RESULT_STORE_CAP - 1, 10, None).unwrap();
        assert_eq!(last.get(), format!("[[{}]]", RESULT_STORE_CAP - 1));
    }

    #[tokio::test]
    async fn truncates_at_the_byte_budget() {
        // 1 MB rows of text: 128 fit in the 128 MB budget, the 129th is
        // refused, and so is everything after it however small.
        let sink = StoreSink::new(None, RESULT_STORE_CAP);
        let mb = "z".repeat(1024 * 1024 - 4);
        for b in 0..13 {
            sink.deliver(wide_batch(b * 10, 10, 1, |_, _| {
                CellValue::Text(mb.clone())
            }))
            .await
            .unwrap();
        }
        sink.deliver(wide_batch(130, 1, 1, |_, _| CellValue::Null))
            .await
            .unwrap();
        let mut inner = sink.inner.into_inner().unwrap();
        inner.store.shrink_to_fit();
        assert_eq!(inner.store.stored(), 128);
        assert_eq!(inner.store.bytes(), 128 * 1024 * 1024);
        assert_eq!(inner.store.total_seen(), 131);
        assert!(inner.store.truncated());
        // Compressed, the 128 MB of text is a few hundred KB.
        assert!(inner.store.ram_bytes() < 4 * 1024 * 1024);
        assert!(!inner.store.spilled());
        let p = page(&mut inner, 127, 10, None).unwrap();
        assert_eq!(p.get(), format!("[[\"{mb}\"]]"));
    }

    #[test]
    fn a_sorted_page_across_blocks_and_a_spill_is_the_rows_reordered() {
        // Small blocks and a small RAM threshold, so 3,000 rows span hundreds
        // of blocks and most of them sit in the spill file.
        let mut stored = StoredResult {
            columns: vec![("n".into(), "int4".into()), ("s".into(), "text".into())],
            store: tuplenest_result_stream::RowStore::new(10_000).with_layout(128, 2_048),
            order: None,
            filter: None,
            cells_truncated: 0,
        };
        let row = |i: usize| serde_json::json!([(i * 7_919) % 3_001, format!("r{i}")]);
        for i in 0..3_000 {
            stored.store.push(&row(i).to_string());
        }
        stored.store.shrink_to_fit();
        assert!(stored.store.spilled());
        assert!(stored.store.blocks() > 100);

        let unsorted: Vec<serde_json::Value> = (0..3_000).map(row).collect();
        let mut expected = unsorted.clone();
        expected.sort_by_key(|r| std::cmp::Reverse(r[0].as_u64().unwrap()));
        for (offset, limit) in [(0, 1_000), (1_000, 1_000), (2_500, 1_000), (17, 3)] {
            let p = page(
                &mut stored,
                offset,
                limit,
                Some(&SortSpec {
                    column: 0,
                    desc: true,
                }),
            )
            .unwrap();
            let end = (offset + limit).min(3_000);
            assert_eq!(
                p.get(),
                serde_json::Value::from(expected[offset..end].to_vec()).to_string()
            );
        }
        // Unsorted pages, and the chart and the export, read the same rows.
        let p = page(&mut stored, 1_234, 1_000, None).unwrap();
        assert_eq!(
            p.get(),
            serde_json::Value::from(unsorted[1_234..2_234].to_vec()).to_string()
        );
        assert_eq!(chart(&mut stored, 1, 0, 5).unwrap().rows, 3_000);
    }

    #[test]
    fn chart_sums_per_label_like_sql() {
        let mut stored = StoredResult {
            columns: vec![("s".into(), "text".into()), ("n".into(), "numeric".into())],
            store: tuplenest_result_stream::RowStore::new(10),
            order: None,
            filter: None,
            cells_truncated: 0,
        };
        for row in [
            serde_json::json!(["a", "1.5"]),
            serde_json::json!(["b", 4]),
            serde_json::json!([null, 2]),
            serde_json::json!(["a", 1]),
            serde_json::json!(["c", null]),
            serde_json::json!(["d", "NaN"]),
            serde_json::json!(["f", "not a number"]),
            serde_json::json!(["g", "Infinity"]),
            serde_json::json!(["e", 2]),
        ] {
            stored.store.push(&row.to_string());
        }
        let out = chart(&mut stored, 0, 1, 3).unwrap();
        assert_eq!(out.rows, 9);
        let bar = |l: &str, v: f64| ChartBar { label: l.into(), v };
        // c (only NULLs), d (NaN), f (not a number) and g (Infinity) have no
        // bar; null labels are a group;
        // the tie between null and e keeps first-seen order; cut to 3.
        assert_eq!(
            out.bars,
            vec![bar("b", 4.0), bar("a", 2.5), bar("null", 2.0)]
        );
    }

    #[test]
    fn sorted_pages_read_through_the_order() {
        let mut stored = StoredResult {
            columns: vec![("n".into(), "numeric".into()), ("s".into(), "text".into())],
            store: tuplenest_result_stream::RowStore::new(10),
            order: None,
            filter: None,
            cells_truncated: 0,
        };
        for row in [
            serde_json::json!(["100.00", "b"]),
            serde_json::json!([null, "a"]),
            serde_json::json!(["9.5", "c"]),
        ] {
            stored.store.push(&row.to_string());
        }
        let by = |column, desc| SortSpec { column, desc };
        let p = page(&mut stored, 0, 10, Some(&by(0, false))).unwrap();
        assert_eq!(p.get(), r#"[["9.5","c"],["100.00","b"],[null,"a"]]"#);
        let p = page(&mut stored, 1, 1, Some(&by(0, true))).unwrap();
        assert_eq!(
            p.get(),
            r#"[["9.5","c"]]"#,
            "desc, NULL still last, offset applied"
        );
        let p = page(&mut stored, 0, 10, Some(&by(1, false))).unwrap();
        assert_eq!(p.get(), r#"[[null,"a"],["100.00","b"],["9.5","c"]]"#);
        let p = page(&mut stored, 0, 10, None).unwrap();
        assert_eq!(
            p.get(),
            r#"[["100.00","b"],[null,"a"],["9.5","c"]]"#,
            "unsorted is server order"
        );
        assert!(
            page(&mut stored, 99, 10, Some(&by(1, false)))
                .unwrap()
                .get()
                == "[]"
        );
    }

    #[test]
    fn a_result_with_cut_cells_is_not_exported_or_copied() {
        let state = empty_state();
        let mut stored = filter_fixture();
        stored.cells_truncated = 2;
        *state.result.lock().unwrap() = Some(stored);
        let e = export_document(
            &state,
            crate::export::Kind::Csv,
            crate::export::Mode::Raw,
            10,
        )
        .unwrap_err();
        assert!(e.starts_with("Not exported: 2 values"), "{e}");
        let spec: CopyRowsSpec = serde_json::from_value(serde_json::json!({
            "start": 0, "end": 2, "kind": "insert", "mode": "raw", "table": "t"
        }))
        .unwrap();
        assert!(copy_rows(&state, &spec, 10)
            .unwrap_err()
            .starts_with("Not exported"));

        // Without cut cells, the same result exports.
        state
            .result
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .cells_truncated = 0;
        assert!(export_document(
            &state,
            crate::export::Kind::Csv,
            crate::export::Mode::Raw,
            10
        )
        .is_ok());
    }

    fn filter_fixture() -> StoredResult {
        let mut stored = StoredResult {
            columns: vec![
                ("id".into(), "int4".into()),
                ("name".into(), "text".into()),
                ("score".into(), "float8".into()),
                ("doc".into(), "jsonb".into()),
            ],
            store: tuplenest_result_stream::RowStore::new(100),
            order: None,
            filter: None,
            cells_truncated: 0,
        };
        for row in [
            serde_json::json!([3, "Émile Zola", 1.0, "{\"tag\":\"Novel\"}"]),
            serde_json::json!([1, "ada lovelace", 2.5, null]),
            serde_json::json!([2, "ALAN turing", null, "{\"tag\":\"math\"}"]),
            serde_json::json!([4, "grace", 10, null]),
        ] {
            stored.store.push(&row.to_string());
        }
        stored
    }

    #[test]
    fn the_quick_filter_matches_any_cell_ignoring_case() {
        let mut stored = filter_fixture();
        let count = |s: &mut StoredResult, f: &str| filter_count(s, f).unwrap().matches;
        assert_eq!(count(&mut stored, "LA"), 3, "Zola, lovelace, ALAN");
        assert_eq!(count(&mut stored, "Alan"), 1);
        assert_eq!(count(&mut stored, "émile"), 1, "non-ASCII case folding");
        assert_eq!(count(&mut stored, "novel"), 1, "inside a json document");
        assert_eq!(
            count(&mut stored, "2.5"),
            1,
            "a number as the grid shows it"
        );
        // 1.0 is shown as 1, as JavaScript writes it, so "1.0" is not there.
        assert_eq!(count(&mut stored, "1.0"), 0);
        assert_eq!(count(&mut stored, "null"), 3, "NULL is shown as null");
        assert_eq!(count(&mut stored, "   "), 4, "blank is no filter");
        assert_eq!(count(&mut stored, "zzz"), 0);
        assert_eq!(filter_count(&mut stored, "x").unwrap().total, 4);
    }

    #[test]
    fn filtered_pages_are_the_matches_sorted_or_in_server_order() {
        let mut stored = filter_fixture();
        let ids = |p: Box<serde_json::value::RawValue>| -> Vec<i64> {
            serde_json::from_str::<Vec<Vec<serde_json::Value>>>(p.get())
                .unwrap()
                .iter()
                .map(|r| r[0].as_i64().unwrap())
                .collect()
        };
        let by = |column, desc| SortSpec { column, desc };
        // "ce" is in lovelace (1) and grace (4).
        let p = page_view(&mut stored, 0, 10, None, Some(" CE ")).unwrap();
        assert_eq!(ids(p), vec![1, 4], "server order, trimmed");
        let p = page_view(&mut stored, 0, 10, Some(&by(0, true)), Some("ce")).unwrap();
        assert_eq!(ids(p), vec![4, 1], "sorted, then filtered");
        let p = page_view(&mut stored, 1, 1, Some(&by(0, true)), Some("ce")).unwrap();
        assert_eq!(ids(p), vec![1], "offset applies to the filtered view");
        let p = page_view(&mut stored, 0, 10, None, Some("")).unwrap();
        assert_eq!(ids(p), vec![3, 1, 2, 4], "empty filter is every row");
    }

    #[test]
    fn copied_rows_follow_the_view_and_the_cap() {
        let mut stored = filter_fixture();
        let spec = |kind, start, end, filter: Option<&str>| CopyRowsSpec {
            kind,
            mode: crate::export::Mode::Raw,
            start,
            end,
            sort: Some(SortSpec {
                column: 0,
                desc: false,
            }),
            filter: filter.map(String::from),
            table: None,
            engine: None,
        };
        use crate::export::CopyKind;
        let (csv, n) = copy_rows_from(&mut stored, &spec(CopyKind::Csv, 0, 2, None), 10).unwrap();
        assert_eq!(n, 2);
        assert_eq!(
            csv,
            "id,name,score,doc\n1,ada lovelace,2.5,\n2,ALAN turing,,\"{\"\"tag\"\":\"\"math\"\"}\""
        );
        let (md, n) =
            copy_rows_from(&mut stored, &spec(CopyKind::Md, 0, 9, Some("grace")), 10).unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            md,
            "| id | name | score | doc |\n| --- | --- | --- | --- |\n| 4 | grace | 10 |  |"
        );
        let (_, n) = copy_rows_from(&mut stored, &spec(CopyKind::Csv, 0, 4, None), 3).unwrap();
        assert_eq!(n, 3, "the clipboard cap holds");
        let (sql, n) =
            copy_rows_from(&mut stored, &spec(CopyKind::Insert, 2, 3, None), 10).unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            sql,
            r#"INSERT INTO "table_name" ("id", "name", "score", "doc") VALUES (3, 'Émile Zola', 1, '{"tag":"Novel"}');"#
        );
        let mut s = spec(CopyKind::Insert, 0, 1, None);
        s.table = Some(r#""public"."users""#.into());
        s.engine = Some("sqlite".into());
        let (sql, _) = copy_rows_from(&mut stored, &s, 10).unwrap();
        assert!(
            sql.starts_with(r#"INSERT INTO "public"."users" ("id""#),
            "{sql}"
        );
    }

    #[test]
    fn a_page_is_the_stored_rows_joined_unchanged() {
        let rows: Vec<Box<serde_json::value::RawValue>> = vec![
            serde_json::value::to_raw_value(&serde_json::json!([1, "a", null])).unwrap(),
            serde_json::value::to_raw_value(&serde_json::json!(["9007199254740993", 2.5])).unwrap(),
        ];
        let page = serde_json::value::to_raw_value(&rows[..]).unwrap();
        assert_eq!(page.get(), r#"[[1,"a",null],["9007199254740993",2.5]]"#);
    }

    #[test]
    fn int8_past_2_pow_53_reaches_the_webview_as_exact_text() {
        // As a JSON number this would be rounded by JSON.parse in the WebView.
        assert_eq!(
            cell_to_json(CellValue::Int(9_007_199_254_740_993)),
            serde_json::json!("9007199254740993")
        );
        assert_eq!(
            cell_to_json(CellValue::Int(-9_007_199_254_740_993)),
            serde_json::json!("-9007199254740993")
        );
        assert_eq!(
            cell_to_json(CellValue::Int(i64::MIN)),
            serde_json::json!(i64::MIN.to_string())
        );
        // Safe integers stay numbers, so nothing else changes shape.
        assert_eq!(
            cell_to_json(CellValue::Int(9_007_199_254_740_991)),
            serde_json::json!(9_007_199_254_740_991_i64)
        );
        assert_eq!(cell_to_json(CellValue::Int(42)), serde_json::json!(42));
    }
}

#[cfg(test)]
mod wide_bench {
    use super::*;

    /// 200 columns × 100,000 rows pushed: 150 NULLs, 25 ints, 25 short
    /// strings a row. The store keeps the first 20,000 (the row cap), so this
    /// also runs truncation. A benchmark, not a check. Peak memory:
    /// `/usr/bin/time -l <test binary> --ignored --exact pg::wide_bench::wide_result_memory --nocapture`
    /// (release build). Measured: 447 MB keeping 37,334 rows as `Vec<Value>`;
    /// 183 MB keeping all 100,000 as JSON text, one allocation a row; ~30 MB
    /// keeping 50,000 in deflated 8 KB blocks (4.4 MB compressed); ~2 MB of
    /// those for the 20,000 kept now.
    #[test]
    #[ignore]
    fn wide_result_memory() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let sink = StoreSink::new(None, RESULT_STORE_CAP);
        let columns: Vec<tuplenest_driver_api::ColumnMeta> = (0..200)
            .map(|i| tuplenest_driver_api::ColumnMeta {
                name: format!("c{i}"),
                db_type: "text".into(),
                nullable: Some(true),
            })
            .collect();
        let t = std::time::Instant::now();
        for b in 0..100u64 {
            let rows = (0..1000)
                .map(|r| {
                    (0..200)
                        .map(|c| match c % 8 {
                            0 => CellValue::Int((b * 1000 + r) as i64),
                            1 => CellValue::Text(format!("value-{c}-{r}")),
                            _ => CellValue::Null,
                        })
                        .collect()
                })
                .collect();
            let batch = tuplenest_driver_api::RowBatch {
                execution_id: ExecutionId::new(),
                sequence: b,
                columns: columns.clone(),
                rows,
                is_last: b == 99,
            };
            rt.block_on(sink.deliver(batch)).unwrap();
        }
        let mut inner = sink.inner.into_inner().unwrap();
        // As `pg_query` finishes a result.
        inner.store.shrink_to_fit();
        crate::trim::release_free_memory();
        eprintln!(
            "BENCH ingest_ms={} stored={} seen={} text_bytes={} ram_compressed_bytes={} \
             spilled_bytes={} blocks={}",
            t.elapsed().as_millis(),
            inner.store.stored(),
            inner.store.total_seen(),
            inner.store.bytes(),
            inner.store.ram_bytes(),
            inner.store.file_bytes(),
            inner.store.blocks(),
        );
        let t = std::time::Instant::now();
        page(&mut inner, 0, 1_000, None).unwrap();
        let first = t.elapsed().as_micros();
        let t = std::time::Instant::now();
        page(&mut inner, 1_000, 1_000, None).unwrap();
        let next = t.elapsed().as_micros();
        let t = std::time::Instant::now();
        page(&mut inner, 15_000, 1_000, None).unwrap();
        eprintln!(
            "BENCH unsorted page_1000 first_us={first} next_us={next} jump_us={}",
            t.elapsed().as_micros()
        );
        // A first sort, then pages from it (cached order): 1,000 rows each,
        // scattered across every block.
        for column in [0, 1] {
            let sort = SortSpec { column, desc: true };
            let t = std::time::Instant::now();
            page(&mut inner, 0, 1_000, Some(&sort)).unwrap();
            let first = t.elapsed().as_millis();
            let mut worst = 0;
            // Up to the last page of the 20,000 kept.
            for offset in [1_000, 5_000, 10_000, 19_000] {
                let t = std::time::Instant::now();
                page(&mut inner, offset, 1_000, Some(&sort)).unwrap();
                worst = worst.max(t.elapsed().as_micros());
            }
            eprintln!(
                "BENCH sort column={column} first_ms={first} next_page_1000_worst_us={worst}"
            );
        }
        let t = std::time::Instant::now();
        let out = chart(&mut inner, 1, 0, 10).unwrap();
        eprintln!(
            "BENCH chart rows={} ms={}",
            out.rows,
            t.elapsed().as_millis()
        );
    }
}

// Audit TN-012. Health-panel answers (including `pg_stat_statements` query
// text) and search terms were written to metadata-cache.db and served back
// when the live request failed.
#[cfg(test)]
mod cache_policy_tests {
    use super::*;
    use serde_json::json;

    const KEY: &str = "u@h:5432/db";

    fn request(v: serde_json::Value) -> MetadataRequest {
        serde_json::from_value(v).expect("a metadata request")
    }
    fn state() -> PgState {
        PgState::new(tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap())
    }
    fn live_only() -> Vec<MetadataRequest> {
        vec![
            request(json!({"kind": "server_activity"})),
            request(json!({"kind": "list_indexes", "schema": "public", "table": "t"})),
            request(
                json!({"kind": "object_details", "schema": "public", "name": "t", "objectKind": "table"}),
            ),
            request(json!({"kind": "index_health", "schema": null})),
            request(json!({"kind": "table_health", "schema": "public"})),
            request(json!({"kind": "top_queries", "limit": 20})),
            request(json!({"kind": "search_objects", "term": "invoice", "limit": 50})),
            request(json!({"kind": "partition_overview", "schema": "public", "table": "t"})),
        ]
    }
    fn structural() -> Vec<MetadataRequest> {
        vec![
            request(json!({"kind": "server_info"})),
            request(json!({"kind": "list_schemas"})),
            request(json!({"kind": "list_objects", "schema": "public"})),
            request(json!({"kind": "describe_object", "schema": "public", "name": "t"})),
            request(json!({"kind": "relationships", "schema": "public"})),
            request(json!({"kind": "list_partitions", "schema": "public", "table": "t"})),
            request(json!({"kind": "list_constraints", "schema": "public", "table": "t"})),
            request(json!({"kind": "list_types", "schema": "public"})),
            request(json!({"kind": "list_routines", "schema": "public"})),
        ]
    }

    #[test]
    fn a_live_only_answer_is_neither_written_nor_read() {
        let state = state();
        let payload = json!([{"query": "UPDATE accounts SET balance = 0 WHERE owner = 'alice'"}]);
        for req in live_only() {
            write_cache(&state, KEY, &req, &payload).unwrap();
            assert!(
                read_cache(&state, KEY, &req).unwrap().is_none(),
                "{req:?} came back from the cache"
            );
            // And nothing reached the store under its name.
            let (object_type, schema, name) = cache_scope(&req);
            let cache = state.cache.lock().unwrap();
            assert!(
                cache
                    .get(KEY, object_type, &schema, &name)
                    .unwrap()
                    .is_none(),
                "{object_type} was written"
            );
        }
    }

    #[test]
    fn a_live_only_answer_already_on_disk_is_not_served() {
        // What an earlier build left behind, put there directly.
        let state = state();
        for req in live_only() {
            let (object_type, schema, name) = cache_scope(&req);
            state
                .cache
                .lock()
                .unwrap()
                .put(KEY, object_type, &schema, &name, "[\"stale\"]")
                .unwrap();
            assert!(read_cache(&state, KEY, &req).unwrap().is_none(), "{req:?}");
        }
    }

    #[test]
    fn the_shape_of_the_database_is_still_cached() {
        let state = state();
        for req in structural() {
            let payload = match req {
                MetadataRequest::ListSchemas => json!(["public"]),
                MetadataRequest::ListObjects { .. } => json!([{"name": "t", "kind": "table"}]),
                _ => json!({"ok": true}),
            };
            write_cache(&state, KEY, &req, &payload).unwrap();
            let back = read_cache(&state, KEY, &req)
                .unwrap()
                .unwrap_or_else(|| panic!("{req:?} was not cached"));
            assert!(back.cached);
            assert_eq!(back.payload, payload, "{req:?}");
        }
    }

    #[test]
    fn every_request_is_one_or_the_other_and_the_purge_list_matches() {
        for req in live_only() {
            assert!(!cacheable(&req), "{req:?}");
            assert!(LIVE_ONLY_TYPES.contains(&cache_scope(&req).0), "{req:?}");
        }
        for req in structural() {
            assert!(cacheable(&req), "{req:?}");
            assert!(!LIVE_ONLY_TYPES.contains(&cache_scope(&req).0), "{req:?}");
        }
        assert_eq!(live_only().len(), LIVE_ONLY_TYPES.len());
    }

    #[test]
    fn starting_up_removes_what_an_earlier_version_stored() {
        let cache = tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap();
        cache
            .put(KEY, "top_queries", "", "", "[\"select * from payroll\"]")
            .unwrap();
        cache.put(KEY, "search", "salary", "", "[]").unwrap();
        cache.put(KEY, "columns", "public", "t", "[]").unwrap();
        let state = PgState::new(cache);
        let cache = state.cache.lock().unwrap();
        assert!(cache.get(KEY, "top_queries", "", "").unwrap().is_none());
        assert!(cache.get(KEY, "search", "salary", "").unwrap().is_none());
        assert!(cache.get(KEY, "columns", "public", "t").unwrap().is_some());
    }
}

// Audit TN-019: what the page receives for a json or jsonb cell.
#[cfg(test)]
mod json_cell_bridge_tests {
    use super::*;

    fn doc(text: &str) -> CellValue {
        CellValue::Json(serde_json::value::RawValue::from_string(text.to_owned()).unwrap())
    }
    fn written(cell: &CellValue) -> String {
        let mut out = Vec::new();
        write_cell(&mut out, cell);
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn a_document_crosses_as_a_string_holding_its_exact_text() {
        let text = r#"{"b": 1, "a": 12345678901234567890123, "a": 2, "10": [1.10, -0.0]}"#;
        let wire = written(&doc(text));
        // The page parses the row; what it gets back is the text, untouched.
        let back: String = serde_json::from_str(&wire).unwrap();
        assert_eq!(back, text);
    }

    #[test]
    fn a_json_null_is_not_a_sql_null() {
        assert_eq!(written(&doc("null")), "\"null\"");
        assert_eq!(written(&CellValue::Null), "null");
    }

    #[test]
    fn the_tree_form_agrees_with_the_written_form() {
        for text in ["null", "42", "\"s\"", "[]", r#"{"k": "é\n"}"#] {
            let cell = doc(text);
            let wire = written(&cell);
            assert_eq!(
                serde_json::to_string(&cell_to_json(cell)).unwrap(),
                wire,
                "{text}"
            );
        }
    }
}

// Audit TN-027: the production audit row.
#[cfg(test)]
mod audit_before_run_tests {
    use super::*;
    use tuplenest_workspace_store::Store;

    const KEY: &str = "ops@db.internal:5432/prod";

    #[test]
    fn the_row_is_there_when_the_call_returns() {
        // Written synchronously, so it exists before the statement is sent
        // and whatever happens to the statement — or the app — afterwards.
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        audit_before_run(&store, KEY, "prod", "DELETE FROM orders WHERE id = 7").unwrap();
        let rows = store.lock().unwrap().audit_list(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].connection_key, KEY);
        assert_eq!(rows[0].environment.as_deref(), Some("prod"));
        assert_eq!(rows[0].sql_text, "DELETE FROM orders WHERE id = 7");
    }

    #[test]
    fn secrets_are_redacted_and_the_no_history_comment_does_not_silence_it() {
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        let sql = "-- tuplenest:no-history\nALTER ROLE app PASSWORD 'hunter2-planted'";
        assert!(opts_out_of_history(sql));
        audit_before_run(&store, KEY, "prod", sql).unwrap();
        let rows = store.lock().unwrap().audit_list(10).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].sql_text.contains("ALTER ROLE app PASSWORD"));
        assert!(!rows[0].sql_text.contains("hunter2-planted"));
    }

    #[test]
    fn a_store_that_cannot_be_used_refuses_the_statement() {
        let store = std::sync::Arc::new(StdMutex::new(Store::open_in_memory().unwrap()));
        // Poison the lock, as a panic in another command holding it would.
        let held = store.clone();
        let _ = std::thread::spawn(move || {
            let _guard = held.lock().unwrap();
            panic!("poison");
        })
        .join();
        let err = audit_before_run(&store, KEY, "prod", "DROP TABLE users").unwrap_err();
        assert!(err.starts_with("Not run:"), "{err}");
        assert!(err.contains("audit log"), "{err}");
    }

    #[test]
    fn every_statement_gets_its_own_row_in_order() {
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        for n in 0..3 {
            audit_before_run(&store, KEY, "prod", &format!("SELECT {n}")).unwrap();
        }
        assert_eq!(store.lock().unwrap().audit_list(10).unwrap().len(), 3);
    }
}

#[cfg(test)]
mod history_status_tests {
    use super::*;
    use tuplenest_driver_api::{DriverError, ErrorCategory};

    #[test]
    fn only_a_cancel_is_recorded_as_cancelled() {
        let cancelled = DriverError::new(ErrorCategory::Cancelled, "Query cancelled");
        assert_eq!(history_status(&cancelled), "cancelled");

        // The words "cancel" in the text do not make it one.
        let timeout = DriverError::new(ErrorCategory::StatementTimeout, "Statement timed out")
            .with_native_code("57014")
            .with_explanation("canceling statement due to statement timeout");
        assert_eq!(history_status(&timeout), "error");

        let commit = DriverError::new(
            ErrorCategory::DriverFailure,
            "Nothing was committed: the transaction had failed and was rolled back",
        )
        .with_explanation(
            "An earlier statement in this transaction failed, was cancelled or timed out.",
        );
        assert_eq!(history_status(&commit), "error");

        let syntax = DriverError::new(ErrorCategory::Syntax, "Syntax error");
        assert_eq!(history_status(&syntax), "error");
    }
}

#[cfg(test)]
mod pending_secret_tests {
    use super::*;
    use std::collections::HashSet;
    use tuplenest_credential_store::CredentialError;
    use tuplenest_workspace_store::{ConnectionRecord, Store};

    /// A keychain that only remembers which entries exist.
    #[derive(Default)]
    struct FakeKeychain {
        entries: StdMutex<HashSet<String>>,
        failing: StdMutex<HashSet<String>>,
    }
    impl FakeKeychain {
        fn with(keys: &[&str]) -> Self {
            let k = Self::default();
            k.entries
                .lock()
                .unwrap()
                .extend(keys.iter().map(|s| s.to_string()));
            k
        }
        fn has(&self, key: &str) -> bool {
            self.entries.lock().unwrap().contains(key)
        }
    }
    impl CredentialStore for FakeKeychain {
        fn set(&self, _: Secret) -> Result<SecretRef, CredentialError> {
            unreachable!("the sweep never writes a secret")
        }
        fn replace(&self, _: &SecretRef, _: Secret) -> Result<(), CredentialError> {
            unreachable!("the sweep never writes a secret")
        }
        fn get(&self, _: &SecretRef) -> Result<Secret, CredentialError> {
            unreachable!("the sweep never reads a secret")
        }
        fn delete(&self, reference: &SecretRef) -> Result<(), CredentialError> {
            let key = reference.key().to_string();
            if self.failing.lock().unwrap().contains(&key) {
                return Err(CredentialError::BackendUnavailable("locked".into()));
            }
            self.entries.lock().unwrap().remove(&key);
            Ok(())
        }
    }

    fn profile(id: &str, secret: Option<&str>) -> ConnectionRecord {
        ConnectionRecord {
            id: id.into(),
            name: id.into(),
            engine: "postgres".into(),
            environment: Some("dev".into()),
            color: None,
            read_only: false,
            host: "h".into(),
            port: 5432,
            database: "d".into(),
            username: "u".into(),
            secret_ref: secret.map(str::to_owned),
            tls_mode: "verify-full".into(),
            tls_ca_path: None,
            ssh_json: None,
            options_json: None,
            statement_timeout_ms: 0,
        }
    }
    fn pending(store: &StdMutex<Store>) -> Vec<String> {
        store
            .lock()
            .unwrap()
            .setting_get(PENDING_SECRETS)
            .unwrap()
            .unwrap_or_default()
    }
    fn note(store: &StdMutex<Store>, key: &str) {
        remember_pending_secret(&store.lock().unwrap(), key);
    }

    #[test]
    fn a_passphrase_a_profile_adopted_is_kept_and_an_unsaved_one_removed() {
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        let keychain = FakeKeychain::with(&["tn-pp-saved", "tn-pp-tested"]);
        // Two passphrases were typed and tested; one profile was saved.
        note(&store, "tn-pp-saved");
        note(&store, "tn-pp-tested");
        let mut p = profile("p1", None);
        p.ssh_json = Some(
            r#"{"host":"b","port":22,"username":"u","keyPath":"/k","fingerprint":"","passphraseRef":"tn-pp-saved"}"#
                .into(),
        );
        store.lock().unwrap().connection_upsert(&p).unwrap();

        assert_eq!(sweep_pending_secrets(&store, &keychain), 1);
        assert!(
            keychain.has("tn-pp-saved"),
            "an adopted passphrase was swept"
        );
        assert!(!keychain.has("tn-pp-tested"));
        assert!(pending(&store).is_empty());
    }

    #[test]
    fn an_entry_no_profile_adopted_is_removed_and_an_adopted_one_is_kept() {
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        let keychain = FakeKeychain::with(&["tn-tested", "tn-saved", "tn-other-profile"]);
        // Two passwords were typed and tested; one of the profiles was saved.
        note(&store, "tn-tested");
        note(&store, "tn-saved");
        note(&store, "tn-saved"); // tested twice: noted once
        store
            .lock()
            .unwrap()
            .connection_upsert(&profile("p1", Some("tn-saved")))
            .unwrap();
        store
            .lock()
            .unwrap()
            .connection_upsert(&profile("p2", Some("tn-other-profile")))
            .unwrap();
        assert_eq!(pending(&store), ["tn-tested", "tn-saved"]);

        assert_eq!(sweep_pending_secrets(&store, &keychain), 1);
        assert!(!keychain.has("tn-tested"));
        assert!(keychain.has("tn-saved"));
        // An entry that was never on the list is never touched.
        assert!(keychain.has("tn-other-profile"));
        assert!(pending(&store).is_empty());
        // Nothing left to do the second time.
        assert_eq!(sweep_pending_secrets(&store, &keychain), 0);
    }

    #[test]
    fn an_entry_that_could_not_be_deleted_is_tried_again_next_time() {
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        let keychain = FakeKeychain::with(&["tn-a", "tn-b"]);
        keychain.failing.lock().unwrap().insert("tn-a".into());
        note(&store, "tn-a");
        note(&store, "tn-b");

        assert_eq!(sweep_pending_secrets(&store, &keychain), 1);
        assert_eq!(pending(&store), ["tn-a"]);
        assert!(keychain.has("tn-a"));

        keychain.failing.lock().unwrap().clear();
        assert_eq!(sweep_pending_secrets(&store, &keychain), 1);
        assert!(!keychain.has("tn-a"));
        assert!(pending(&store).is_empty());
    }

    #[test]
    fn nothing_pending_touches_nothing() {
        let store = StdMutex::new(Store::open_in_memory().unwrap());
        let keychain = FakeKeychain::with(&["tn-x"]);
        assert_eq!(sweep_pending_secrets(&store, &keychain), 0);
        assert!(keychain.has("tn-x"));
    }

    /// A keychain whose delete stops, as on a system prompt, until released.
    struct BlockedKeychain {
        entered: std::sync::mpsc::Sender<()>,
        release: StdMutex<std::sync::mpsc::Receiver<()>>,
    }
    impl CredentialStore for BlockedKeychain {
        fn set(&self, _: Secret) -> Result<SecretRef, CredentialError> {
            unreachable!()
        }
        fn replace(&self, _: &SecretRef, _: Secret) -> Result<(), CredentialError> {
            unreachable!()
        }
        fn get(&self, _: &SecretRef) -> Result<Secret, CredentialError> {
            unreachable!()
        }
        fn delete(&self, _: &SecretRef) -> Result<(), CredentialError> {
            self.entered.send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
            Ok(())
        }
    }

    #[test]
    fn the_store_is_free_while_the_keychain_is_waiting_on_a_prompt() {
        // Found in a built app: the sweep ran inside the store lock, before
        // the window existed, and a keychain prompt left the app windowless.
        let store = std::sync::Arc::new(StdMutex::new(Store::open_in_memory().unwrap()));
        note(&store, "tn-old");
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let keychain = BlockedKeychain {
            entered: entered_tx,
            release: StdMutex::new(release_rx),
        };
        let sweeping = {
            let store = store.clone();
            std::thread::spawn(move || sweep_pending_secrets(&store, &keychain))
        };
        // The keychain call is in progress and not returning…
        entered_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the sweep reached the keychain");
        // …and the store can still be used: here, a password tested meanwhile.
        let guard = store
            .try_lock()
            .expect("the store is not held during the keychain call");
        remember_pending_secret(&guard, "tn-new");
        drop(guard);

        release_tx.send(()).unwrap();
        assert_eq!(sweeping.join().unwrap(), 1);
        // The old entry is off the list; the one added meanwhile is still on it.
        assert_eq!(pending(&store), ["tn-new"]);
    }
}

/// The commands route by the session's engine: a SQLite profile opens the
/// SQLite driver, never resolves a secret or a tunnel, and keeps its saved
/// environment and read-only flag like any profile.
#[cfg(test)]
mod engine_routing_tests {
    use super::*;
    use tuplenest_driver_api::ErrorCategory;

    fn sqlite_params(path: &str) -> PgParams {
        serde_json::from_value(serde_json::json!({
            "engine": "sqlite", "host": "", "port": 0, "database": path,
            "username": "", "secretRef": null, "tlsMode": "disabled"
        }))
        .unwrap()
    }

    fn app_with_sqlite_profile(path: &str) -> crate::AppState {
        let store = tuplenest_workspace_store::Store::open_in_memory().unwrap();
        store
            .connection_upsert(&tuplenest_workspace_store::ConnectionRecord {
                id: "s1".into(),
                name: "prod file".into(),
                engine: "sqlite".into(),
                environment: Some("prod".into()),
                color: None,
                read_only: true,
                host: String::new(),
                port: 0,
                database: path.into(),
                username: String::new(),
                secret_ref: None,
                tls_mode: "disabled".into(),
                tls_ca_path: None,
                ssh_json: None,
                options_json: None,
                statement_timeout_ms: 0,
            })
            .unwrap();
        crate::AppState {
            store: std::sync::Mutex::new(store),
            _log_guard: None,
        }
    }

    #[test]
    fn a_webview_without_engines_is_postgres() {
        let p: PgParams = serde_json::from_value(serde_json::json!({
            "host": "h", "port": 5432, "database": "d", "username": "u",
            "secretRef": null, "tlsMode": "verify-full"
        }))
        .unwrap();
        assert_eq!(p.engine().unwrap(), Engine::Postgres);
        assert_eq!(p.to_config().unwrap().driver_id, "postgres");
        let mut bad = p.clone();
        bad.engine = Some("oracle".into());
        assert!(bad.to_config().is_err());
    }

    #[test]
    fn a_sqlite_target_carries_no_secret_tunnel_or_server() {
        let mut p = sqlite_params("/tmp/x.db");
        p.secret_ref = Some("tn-secret-prod".into());
        p.host = "prod.db".into();
        p.ssh = Some(SshParams {
            host: "bastion".into(),
            port: 22,
            username: "u".into(),
            key_path: "k".into(),
            fingerprint: String::new(),
            passphrase_ref: Some("tn-pp".into()),
        });
        p.create = Some(true);
        let p = p.for_engine().unwrap();
        assert!(p.secret_ref.is_none() && p.ssh.is_none() && p.host.is_empty());
        let config = p.to_config().unwrap();
        assert_eq!(config.driver_id, "sqlite");
        assert_eq!(config.database, "/tmp/x.db");
        assert_eq!(
            config
                .options
                .get(tuplenest_driver_sqlite::OPTION_CREATE)
                .map(String::as_str),
            Some("true")
        );
        assert_eq!(cache_key_of(&p), "sqlite:/tmp/x.db");
    }

    #[test]
    fn a_saved_sqlite_profile_keeps_its_tag_and_read_only_flag() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.db");
        std::fs::write(&path, b"").unwrap();
        let app = app_with_sqlite_profile(&path.display().to_string());
        // The same file, spelled differently, is the same profile.
        let roundabout = format!("{}/./app.db", dir.path().display());
        let mut p = sqlite_params(&roundabout);
        p.environment = Some("dev".into());
        p.read_only = Some(false);
        let p = with_profile_policy(&app, p);
        assert_eq!(p.environment.as_deref(), Some("prod"));
        assert_eq!(p.read_only, Some(true));
        // Another file is not.
        let other = with_profile_policy(&app, sqlite_params("/elsewhere/other.db"));
        assert_eq!(other.read_only, None);
        // A PostgreSQL target never matches a SQLite profile.
        let r = app
            .store
            .lock()
            .unwrap()
            .connection_get("s1")
            .unwrap()
            .unwrap();
        let mut pg = sqlite_params(&path.display().to_string());
        pg.engine = None;
        assert!(!profile_matches(&r, &pg));
        assert_eq!(record_cache_key(&r), format!("sqlite:{}", path.display()));
    }

    struct Rows(StdMutex<Vec<Vec<CellValue>>>);

    #[async_trait]
    impl BatchSink for Rows {
        async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
            self.0.lock().unwrap().extend(batch.rows);
            Ok(())
        }
    }

    #[tokio::test]
    async fn the_session_slot_runs_queries_transactions_and_cancel_on_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.db").display().to_string();
        let mut p = sqlite_params(&path);
        p.create = Some(true);
        let (session, tunnel) = open_session(&p.for_engine().unwrap()).await.unwrap();
        assert!(tunnel.is_none());
        assert_eq!(session.engine(), Engine::Sqlite);
        let state =
            PgState::new(tuplenest_metadata_cache::MetadataCache::open_in_memory().unwrap());
        *state.cancel.lock().unwrap() = Some(session.cancel_handle());
        *state.session.lock().await = Some(session);

        let mut slot = lock_session(&state).await.unwrap();
        let s = slot.as_mut().unwrap();
        let run = |sql: &str| QueryRequest {
            execution_id: ExecutionId::new(),
            sql: sql.into(),
            params: vec![],
            row_limit: RESULT_STORE_CAP as u64,
        };
        let sink = Rows(StdMutex::new(vec![]));
        s.execute(run("CREATE TABLE t (x)"), &sink).await.unwrap();
        s.begin(Default::default()).await.unwrap();
        assert!(s.server_in_transaction().await.unwrap());
        s.execute(run("INSERT INTO t VALUES (1)"), &sink)
            .await
            .unwrap();
        s.rollback().await.unwrap();
        assert!(!s.server_in_transaction().await.unwrap());
        s.execute(run("SELECT count(*) FROM t"), &sink)
            .await
            .unwrap();
        assert_eq!(*sink.0.lock().unwrap(), vec![vec![CellValue::Int(0)]]);
        // PostgreSQL-only: refused with a reason, not a broken answer.
        let e = s.admin_backend(1, 0, false).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::Unsupported);
        let e = s
            .metadata(MetadataRequest::ServerActivity)
            .await
            .unwrap_err();
        assert_eq!(e.category, ErrorCategory::Unsupported);
        drop(slot);
        // Cancel goes to the SQLite interrupt; nothing running is not an error.
        let handle = state.cancel.lock().unwrap().clone().unwrap();
        handle.cancel().await.unwrap();
    }

    #[test]
    fn a_sqlite_code_is_shown_by_name_where_a_sqlstate_goes() {
        let e = DriverError::new(ErrorCategory::ConstraintViolation, "Constraint violation")
            .with_native_code("SQLITE_CONSTRAINT_UNIQUE");
        assert_eq!(
            err_to_string(&e),
            "Constraint violation [SQLITE_CONSTRAINT_UNIQUE]"
        );
        assert!(persisted_error(&e).starts_with("Constraint violation [SQLITE_CONSTRAINT_UNIQUE]"));
    }
}
