//! Local SQLite application store (master spec §53.1, Phase 0 schema v1).
//!
//! Stores settings, workspaces, layouts, and tabs. Never stores secrets.

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use thiserror::Error;

mod dashboards;
pub use dashboards::{DashboardChart, DashboardRecord, MAX_CHARTS, REFRESH_CHOICES};
mod backups;
pub use backups::BackupRecord;
mod notebooks;
pub use notebooks::{NotebookRecord, NotebookSummary, MAX_CELLS, RESULT_ROWS};
mod open_tabs;
pub use open_tabs::{
    cap_open_tabs, OpenTab, OpenTabs, OpenTabsSaved, MAX_OPEN_TABS, MAX_OPEN_TABS_BYTES,
    OPEN_TABS_KEY, RESTORE_TABS_KEY,
};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("store schema version {found} is newer than supported version {supported}")]
    FutureSchema { found: i64, supported: i64 },
    #[error("invalid JSON in store: {0}")]
    Json(#[from] serde_json::Error),
    /// A write the store's own rules refuse (not a database failure).
    #[error("{0}")]
    Refused(String),
}

const SCHEMA_VERSION: i64 = 12;

const MIGRATION_V1: &str = r#"
CREATE TABLE meta        (key TEXT PRIMARY KEY, value TEXT);
CREATE TABLE settings    (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE workspaces  (id TEXT PRIMARY KEY, name TEXT NOT NULL, created_at INTEGER, updated_at INTEGER);
CREATE TABLE layouts     (workspace_id TEXT PRIMARY KEY REFERENCES workspaces(id),
                          layout_json TEXT NOT NULL, updated_at INTEGER);
CREATE TABLE tabs        (id TEXT PRIMARY KEY,
                          workspace_id TEXT REFERENCES workspaces(id),
                          kind TEXT NOT NULL, title TEXT, position INTEGER,
                          pinned INTEGER DEFAULT 0, state_json TEXT);
"#;

/// Phase 1 (E1.2): connection profiles. `secret_ref` is a keychain
/// reference — the secret itself never touches SQLite.
const MIGRATION_V2: &str = r#"
CREATE TABLE connections (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, driver TEXT NOT NULL DEFAULT 'postgres',
  environment TEXT CHECK (environment IN ('dev','test','staging','prod')),
  color TEXT, read_only INTEGER DEFAULT 0,
  host TEXT, port INTEGER, database TEXT, username TEXT,
  secret_ref TEXT,
  tls_mode TEXT NOT NULL DEFAULT 'verify-full', tls_ca_path TEXT,
  ssh_json TEXT,
  options_json TEXT, created_at INTEGER, updated_at INTEGER
);
"#;

/// Phase 1 (E1.5): query history. `sql_text` is NULL for prod-tagged
/// connections when text exclusion applies.
const MIGRATION_V3: &str = r#"
CREATE TABLE query_history (
  id TEXT PRIMARY KEY,
  connection_key TEXT NOT NULL,
  sql_text TEXT,
  status TEXT NOT NULL CHECK (status IN ('success','error','cancelled')),
  error_text TEXT,
  rows_returned INTEGER NOT NULL DEFAULT 0,
  rows_affected INTEGER,
  started_at INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  favorite INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_history_search ON query_history(connection_key, started_at DESC);
"#;

/// Phase 2/6: reusable SQL snippets and a prod audit trail.
const MIGRATION_V4: &str = r#"
CREATE TABLE snippets (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, body TEXT NOT NULL,
  tags TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE audit_log (
  id TEXT PRIMARY KEY, connection_key TEXT NOT NULL, environment TEXT,
  sql_text TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE INDEX idx_audit_conn ON audit_log(connection_key, at DESC);
"#;

/// Repair for databases that recorded v4 without ever getting v4's tables.
///
/// A build recorded `schema_version = 4` on databases that do not have
/// `snippets` or `audit_log`. Because the runner trusts the recorded number,
/// v4 could never run again on those files: saving a snippet failed with "no
/// such table" forever, and — worse — the production audit log silently
/// recorded nothing.
///
/// Everything here is `IF NOT EXISTS`, so it is a no-op on a database that
/// really did get v4, and it repairs one that did not. Migrations from here on
/// are written this way: a version number is a claim about the schema, and
/// this is what it costs when the claim is wrong.
const MIGRATION_V5: &str = r#"
CREATE TABLE IF NOT EXISTS snippets (
  id TEXT PRIMARY KEY, name TEXT NOT NULL, body TEXT NOT NULL,
  tags TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS audit_log (
  id TEXT PRIMARY KEY, connection_key TEXT NOT NULL, environment TEXT,
  sql_text TEXT NOT NULL, at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_audit_conn ON audit_log(connection_key, at DESC);
"#;

/// Phase 6: a per-profile ceiling on how long one statement may run.
///
/// The driver has honoured `default_statement_timeout_ms` since Phase 0 and
/// has a live test for it, but nothing ever set it: the value was hard-coded
/// to 0 on the way through, so the feature existed and was unreachable. This
/// column is what makes it reachable.
///
/// `ALTER TABLE ... ADD COLUMN` is not idempotent in SQLite, so this checks
/// first — the lesson recorded above V5 is that a version number is a claim
/// about the schema, and a migration should survive that claim being wrong.
const MIGRATION_V6_COLUMN: &str = "statement_timeout_ms";

/// Indexes for the two things that run on every executed statement: the
/// history prune and the audit prune. Without them each one read and sorted
/// its whole table, SQL text and all, to find the rows past the cap.
///
/// - `idx_history_started` lets the history panel walk newest-first and stop
///   at its `LIMIT` (plain ascending: scanned backwards it yields
///   `started_at DESC, rowid DESC`, which is exactly the list's order).
/// - `idx_history_prune` is partial, so it holds only what the prune may
///   delete and answers it without touching the table.
/// - `idx_audit_at` does both jobs for the audit log, which has no filter.
///
/// `IF NOT EXISTS`, per the note above V5.
const MIGRATION_V7: &str = r#"
CREATE INDEX IF NOT EXISTS idx_history_started ON query_history(started_at);
CREATE INDEX IF NOT EXISTS idx_history_prune ON query_history(started_at) WHERE favorite = 0;
CREATE INDEX IF NOT EXISTS idx_audit_at ON audit_log(at);
"#;

/// MCP server: which saved profiles an AI tool may reach, and how.
///
/// One row per profile that has been opted in; no row means `off`. So every
/// profile that existed before this table — and every one created after — is
/// invisible to MCP clients until the user chooses otherwise. Deleting the
/// profile deletes its row (`foreign_keys` is on).
///
/// `actor` on the audit log and on history says who sent a statement: NULL is
/// the app's own window, `MCP · <client>` an AI tool through `tuplenest mcp`.
/// Added with a column check, per the note above V6.
const MIGRATION_V8: &str = r#"
CREATE TABLE IF NOT EXISTS mcp_access (
  connection_id TEXT PRIMARY KEY REFERENCES connections(id) ON DELETE CASCADE,
  access TEXT NOT NULL CHECK (access IN ('read_only','read_write')),
  updated_at INTEGER NOT NULL
);
"#;

/// Which database engine a profile connects to.
///
/// `driver` has been on the table since v2, written as `postgres` by every
/// build and read by none: nothing could tell what it was allowed to hold.
/// `engine` is the column that decides, and SQLite itself refuses a value
/// the app has no driver for. Every existing profile is PostgreSQL. `driver`
/// is kept equal to it (the store is never downgraded: see `FutureSchema`).
/// Added with a column check, per the note above V6.
const MIGRATION_V9: &str = "ALTER TABLE connections ADD COLUMN engine TEXT NOT NULL \
     DEFAULT 'postgres' CHECK (engine IN ('postgres', 'sqlite'))";

/// The engines a profile may name (the CHECK above).
pub const ENGINES: [&str; 2] = ["postgres", "sqlite"];

/// Audit entries kept; older ones are pruned on insert.
const AUDIT_RETENTION: i64 = 5000;

/// Page cache ceiling in KiB. SQLite's default is ~2 MB per connection, which
/// this store never needs: it holds a few small tables and is read in short
/// bursts. Negative means "KiB" rather than "pages" to `PRAGMA cache_size`.
const CACHE_KIB: i64 = 256;

/// Checkpoint after this many WAL pages (~1 MiB at the 4 KiB page size) and
/// truncate the WAL file back to the same size, so it cannot sit at a
/// high-water mark on disk for the life of the install.
const WAL_AUTOCHECKPOINT_PAGES: i64 = 256;
const WAL_SIZE_LIMIT_BYTES: i64 = 1024 * 1024;

pub struct Store {
    conn: Connection,
}

/// Restrict a SQLite database and its WAL/SHM siblings to owner-only (0600) on
/// Unix. This file holds connection profiles, full query history and the prod
/// audit log; the shipped umask left it 0644 (world-readable). The containing
/// directory is also locked to 0700 by the app on startup, but 0600 here is
/// defense-in-depth for the case where the file is later copied out. No-op on
/// Windows, which relies on the user-profile ACL. (Security review FILE-02.)
pub fn secure_sqlite_files(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for suffix in ["", "-wal", "-shm"] {
            let p = if suffix.is_empty() {
                path.to_path_buf()
            } else {
                let mut s = path.as_os_str().to_owned();
                s.push(suffix);
                std::path::PathBuf::from(s)
            };
            if let Ok(meta) = std::fs::metadata(&p) {
                let mut perms = meta.permissions();
                perms.set_mode(0o600);
                let _ = std::fs::set_permissions(&p, perms);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let store = Self::init(Connection::open(path)?)?;
        secure_sqlite_files(path);
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.pragma_update(None, "journal_mode", "WAL")?;
        // FULL, not NORMAL: this file holds the production audit log, and a
        // power cut must not drop the last entries. One fsync per statement
        // run is a price worth paying for that.
        conn.pragma_update(None, "synchronous", "FULL")?;
        conn.pragma_update(None, "cache_size", -CACHE_KIB)?;
        conn.pragma_update(None, "wal_autocheckpoint", WAL_AUTOCHECKPOINT_PAGES)?;
        conn.pragma_update(None, "journal_size_limit", WAL_SIZE_LIMIT_BYTES)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // The app and an MCP server (`tuplenest-desktop mcp`) can have this
        // file open at once. Without a timeout the second writer fails at
        // once with SQLITE_BUSY — and on a production statement a failed
        // audit write means the statement is refused.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn schema_version(&self) -> Result<i64, StoreError> {
        let exists: Option<String> = self
            .conn
            .query_row(
                "SELECT name FROM sqlite_master WHERE type='table' AND name='meta'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(0);
        }
        let v: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key='schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(v.and_then(|s| s.parse().ok()).unwrap_or(0))
    }

    /// Does `table` already have `column`? SQLite has no `ADD COLUMN IF NOT
    /// EXISTS`, and re-running one is a hard error rather than a no-op.
    fn column_exists(&self, table: &str, column: &str) -> Result<bool, StoreError> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name == column {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        let current = self.schema_version()?;
        if current > SCHEMA_VERSION {
            // Downgrade is refused with a clear error (Phase 0 acceptance test).
            return Err(StoreError::FutureSchema {
                found: current,
                supported: SCHEMA_VERSION,
            });
        }
        if current < 1 {
            self.conn.execute_batch(MIGRATION_V1)?;
        }
        if current < 2 {
            self.conn.execute_batch(MIGRATION_V2)?;
        }
        if current < 3 {
            self.conn.execute_batch(MIGRATION_V3)?;
        }
        if current < 4 {
            self.conn.execute_batch(MIGRATION_V4)?;
        }
        if current < 5 {
            self.conn.execute_batch(MIGRATION_V5)?;
        }
        if current < 6 && !self.column_exists("connections", MIGRATION_V6_COLUMN)? {
            self.conn.execute_batch(
                "ALTER TABLE connections ADD COLUMN statement_timeout_ms INTEGER NOT NULL DEFAULT 0",
            )?;
        }
        if current < 7 {
            self.conn.execute_batch(MIGRATION_V7)?;
        }
        if current < 8 {
            self.conn.execute_batch(MIGRATION_V8)?;
            for table in ["audit_log", "query_history"] {
                if !self.column_exists(table, "actor")? {
                    self.conn
                        .execute_batch(&format!("ALTER TABLE {table} ADD COLUMN actor TEXT"))?;
                }
            }
        }
        if current < 9 && !self.column_exists("connections", "engine")? {
            self.conn.execute_batch(MIGRATION_V9)?;
        }
        if current < 10 {
            self.conn.execute_batch(dashboards::MIGRATION_V10)?;
        }
        if current < 11 {
            self.conn.execute_batch(notebooks::MIGRATION_V11)?;
        }
        if current < 12 {
            self.conn.execute_batch(backups::MIGRATION_V12)?;
        }
        if current < SCHEMA_VERSION {
            self.conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', ?1)",
                params![SCHEMA_VERSION.to_string()],
            )?;
        }
        Ok(())
    }

    // --- Settings -----------------------------------------------------------

    pub fn setting_set<T: serde::Serialize>(&self, key: &str, value: &T) -> Result<(), StoreError> {
        let json = serde_json::to_string(value)?;
        self.conn
            .prepare_cached(
                "INSERT INTO settings (key, value_json, updated_at)
                 VALUES (?1, ?2, unixepoch())
                 ON CONFLICT(key) DO UPDATE SET value_json=?2, updated_at=unixepoch()",
            )?
            .execute(params![key, json])?;
        Ok(())
    }

    pub fn setting_get<T: serde::de::DeserializeOwned>(
        &self,
        key: &str,
    ) -> Result<Option<T>, StoreError> {
        let json: Option<String> = self
            .conn
            .prepare_cached("SELECT value_json FROM settings WHERE key=?1")?
            .query_row(params![key], |r| r.get(0))
            .optional()?;
        Ok(match json {
            Some(j) => Some(serde_json::from_str(&j)?),
            None => None,
        })
    }

    // --- Workspaces and layout ------------------------------------------------

    pub fn workspace_upsert(&self, id: &str, name: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO workspaces (id, name, created_at, updated_at)
             VALUES (?1, ?2, unixepoch(), unixepoch())
             ON CONFLICT(id) DO UPDATE SET name=?2, updated_at=unixepoch()",
            params![id, name],
        )?;
        Ok(())
    }

    pub fn layout_save(&self, workspace_id: &str, layout_json: &str) -> Result<(), StoreError> {
        // Validate it is JSON before persisting.
        let _: serde_json::Value = serde_json::from_str(layout_json)?;
        self.conn
            .prepare_cached(
                "INSERT INTO layouts (workspace_id, layout_json, updated_at)
                 VALUES (?1, ?2, unixepoch())
                 ON CONFLICT(workspace_id) DO UPDATE SET layout_json=?2, updated_at=unixepoch()",
            )?
            .execute(params![workspace_id, layout_json])?;
        Ok(())
    }

    pub fn layout_load(&self, workspace_id: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT layout_json FROM layouts WHERE workspace_id=?1",
                params![workspace_id],
                |r| r.get(0),
            )
            .optional()?)
    }

    // --- Tabs ------------------------------------------------------------------

    pub fn tabs_replace(
        &mut self,
        workspace_id: &str,
        tabs: &[TabRecord],
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM tabs WHERE workspace_id=?1",
            params![workspace_id],
        )?;
        {
            // Prepared once for the whole batch, not once per tab.
            let mut insert = tx.prepare_cached(
                "INSERT INTO tabs (id, workspace_id, kind, title, position, pinned, state_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for t in tabs {
                insert.execute(params![
                    t.id,
                    workspace_id,
                    t.kind,
                    t.title,
                    t.position,
                    t.pinned as i64,
                    t.state_json
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn tabs_list(&self, workspace_id: &str) -> Result<Vec<TabRecord>, StoreError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, kind, title, position, pinned, state_json
             FROM tabs WHERE workspace_id=?1 ORDER BY position",
        )?;
        let rows = stmt
            .query_map(params![workspace_id], |r| {
                Ok(TabRecord {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    position: r.get(3)?,
                    pinned: r.get::<_, i64>(4)? != 0,
                    state_json: r.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // --- Connections (schema v2, E1.2) --------------------------------------

    /// Insert or update a connection profile. `record.secret_ref` must be a
    /// keychain reference — this store never sees secret values.
    pub fn connection_upsert(&self, record: &ConnectionRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO connections
               (id, name, engine, driver, environment, color, read_only,
                host, port, database, username, secret_ref,
                tls_mode, tls_ca_path, ssh_json, options_json,
                statement_timeout_ms, created_at, updated_at)
             VALUES (?1,?2,?3,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,unixepoch(),unixepoch())
             ON CONFLICT(id) DO UPDATE SET
               name=?2, engine=?3, driver=?3, environment=?4, color=?5, read_only=?6,
               host=?7, port=?8, database=?9, username=?10, secret_ref=?11,
               tls_mode=?12, tls_ca_path=?13, ssh_json=?14, options_json=?15,
               statement_timeout_ms=?16,
               updated_at=unixepoch()",
            params![
                record.id,
                record.name,
                record.engine,
                record.environment,
                record.color,
                record.read_only as i64,
                record.host,
                record.port as i64,
                record.database,
                record.username,
                record.secret_ref,
                record.tls_mode,
                record.tls_ca_path,
                record.ssh_json,
                record.options_json,
                record.statement_timeout_ms as i64,
            ],
        )?;
        Ok(())
    }

    pub fn connection_get(&self, id: &str) -> Result<Option<ConnectionRecord>, StoreError> {
        let row = self
            .conn
            .query_row(
                &format!("{CONNECTION_SELECT} WHERE id = ?1"),
                params![id],
                Self::row_to_connection,
            )
            .optional()?;
        Ok(row)
    }

    pub fn connection_list(&self) -> Result<Vec<ConnectionRecord>, StoreError> {
        let mut stmt = self
            .conn
            .prepare(&format!("{CONNECTION_SELECT} ORDER BY name COLLATE NOCASE"))?;
        let rows = stmt
            .query_map([], Self::row_to_connection)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Deletes the profile; returns its secret_ref (if any) so the caller
    /// can remove the keychain entry too.
    pub fn connection_delete(&self, id: &str) -> Result<Option<String>, StoreError> {
        let secret_ref: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT secret_ref FROM connections WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .optional()?;
        self.conn
            .execute("DELETE FROM connections WHERE id = ?1", params![id])?;
        Ok(secret_ref.flatten())
    }

    // --- Query history (schema v3, E1.5) ------------------------------------

    /// Records one execution. Retention: keeps the newest `retention`
    /// non-favorite entries; favorites are never pruned.
    pub fn history_add(&self, entry: &HistoryEntry, retention: usize) -> Result<(), StoreError> {
        // This runs after every statement the user executes, so: one
        // transaction (one commit instead of two), cached statements, and a
        // prune that reads only `idx_history_prune` past the cap instead of
        // scanning and sorting the whole table.
        let tx = self.conn.unchecked_transaction()?;
        tx.prepare_cached(
            "INSERT INTO query_history
               (id, connection_key, sql_text, status, error_text,
                rows_returned, rows_affected, started_at, duration_ms, favorite, actor)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        )?
        .execute(params![
            entry.id,
            entry.connection_key,
            entry.sql_text,
            entry.status,
            entry.error_text,
            entry.rows_returned as i64,
            entry.rows_affected.map(|v| v as i64),
            entry.started_at,
            entry.duration_ms as i64,
            entry.favorite as i64,
            entry.actor,
        ])?;
        tx.prepare_cached(HISTORY_PRUNE_SQL)?
            .execute(params![retention as i64])?;
        tx.commit()?;
        Ok(())
    }

    /// Newest-first history, optionally filtered by a case-insensitive
    /// substring of the SQL text.
    pub fn history_list(
        &self,
        search: Option<&str>,
        limit: usize,
    ) -> Result<Vec<HistoryEntry>, StoreError> {
        let like = search.map(|s| format!("%{s}%"));
        let mut stmt = self.conn.prepare_cached(HISTORY_LIST_SQL)?;
        let rows = stmt
            .query_map(params![like, limit as i64], Self::row_to_history)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn history_set_favorite(&self, id: &str, favorite: bool) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE query_history SET favorite = ?2 WHERE id = ?1",
            params![id, favorite as i64],
        )?;
        Ok(())
    }

    /// Clears history; favorites survive unless `include_favorites`.
    pub fn history_clear(&self, include_favorites: bool) -> Result<(), StoreError> {
        if include_favorites {
            self.conn.execute("DELETE FROM query_history", [])?;
        } else {
            self.conn
                .execute("DELETE FROM query_history WHERE favorite = 0", [])?;
        }
        Ok(())
    }

    // --- Snippets (schema v4, Phase 2) --------------------------------------

    pub fn snippet_upsert(&self, s: &SnippetRecord) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO snippets (id, name, body, tags, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, unixepoch(), unixepoch())
             ON CONFLICT(id) DO UPDATE SET name=?2, body=?3, tags=?4, updated_at=unixepoch()",
            params![s.id, s.name, s.body, s.tags],
        )?;
        Ok(())
    }

    pub fn snippet_list(&self) -> Result<Vec<SnippetRecord>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, body, tags FROM snippets ORDER BY name COLLATE NOCASE")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(SnippetRecord {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    body: r.get(2)?,
                    tags: r.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn snippet_delete(&self, id: &str) -> Result<(), StoreError> {
        self.conn
            .execute("DELETE FROM snippets WHERE id = ?1", params![id])?;
        Ok(())
    }

    // --- Audit log (schema v4, Phase 6) -------------------------------------

    /// Appends a full-text audit entry (used for prod connections where the
    /// history intentionally omits the SQL). Keeps the newest 5,000.
    pub fn audit_add(
        &self,
        connection_key: &str,
        environment: Option<&str>,
        sql_text: &str,
    ) -> Result<(), StoreError> {
        self.audit_add_by(connection_key, environment, sql_text, None)
    }

    /// [`Store::audit_add`] with who sent the statement: None is the app's
    /// own window, `Some("MCP · Claude Desktop")` an AI tool.
    pub fn audit_add_by(
        &self,
        connection_key: &str,
        environment: Option<&str>,
        sql_text: &str,
        actor: Option<&str>,
    ) -> Result<(), StoreError> {
        // Same shape as `history_add`: one commit, and a prune that walks
        // `idx_audit_at` rather than sorting every retained row.
        let tx = self.conn.unchecked_transaction()?;
        tx.prepare_cached(
            "INSERT INTO audit_log (id, connection_key, environment, sql_text, at, actor)
             VALUES (?1, ?2, ?3, ?4, unixepoch(), ?5)",
        )?
        .execute(params![
            uuid::Uuid::new_v4().to_string(),
            connection_key,
            environment,
            sql_text,
            actor
        ])?;
        tx.prepare_cached(AUDIT_PRUNE_SQL)?
            .execute(params![AUDIT_RETENTION])?;
        tx.commit()?;
        Ok(())
    }

    pub fn audit_list(&self, limit: usize) -> Result<Vec<AuditEntry>, StoreError> {
        let mut stmt = self.conn.prepare_cached(AUDIT_LIST_SQL)?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(AuditEntry {
                    connection_key: r.get(0)?,
                    environment: r.get(1)?,
                    sql_text: r.get(2)?,
                    at: r.get(3)?,
                    actor: r.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn row_to_history(r: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
        Ok(HistoryEntry {
            id: r.get(0)?,
            connection_key: r.get(1)?,
            sql_text: r.get(2)?,
            status: r.get(3)?,
            error_text: r.get(4)?,
            rows_returned: r.get::<_, i64>(5)? as u64,
            rows_affected: r.get::<_, Option<i64>>(6)?.map(|v| v as u64),
            started_at: r.get(7)?,
            duration_ms: r.get::<_, i64>(8)? as u64,
            favorite: r.get::<_, i64>(9)? != 0,
            actor: r.get(10)?,
        })
    }

    // ---- MCP access policy ------------------------------------------------

    /// The access an MCP client has to this profile, after the rules: a
    /// profile that no longer exists is `Off`, and a stored `ReadWrite` is
    /// held to `ReadOnly` when the profile is now tagged prod or staging, or
    /// read-only (see [`McpAccess::effective`]).
    pub fn mcp_access_get(&self, connection_id: &str) -> Result<McpAccess, StoreError> {
        let Some(profile) = self.connection_get(connection_id)? else {
            return Ok(McpAccess::Off);
        };
        Ok(McpAccess::effective(
            self.mcp_access_stored(connection_id)?,
            &profile,
        ))
    }

    fn mcp_access_stored(&self, connection_id: &str) -> Result<McpAccess, StoreError> {
        let raw: Option<String> = self
            .conn
            .prepare_cached("SELECT access FROM mcp_access WHERE connection_id = ?1")?
            .query_row(params![connection_id], |r| r.get(0))
            .optional()?;
        Ok(raw
            .as_deref()
            .map_or(McpAccess::Off, McpAccess::parse_or_off))
    }

    /// Every profile with its effective MCP access, `Off` ones included.
    pub fn mcp_access_list(&self) -> Result<Vec<(ConnectionRecord, McpAccess)>, StoreError> {
        self.connection_list()?
            .into_iter()
            .map(|p| {
                let stored = self.mcp_access_stored(&p.id)?;
                let access = McpAccess::effective(stored, &p);
                Ok((p, access))
            })
            .collect()
    }

    /// Sets a profile's MCP access. Refuses `ReadWrite` for a profile tagged
    /// prod or staging, or marked read-only: in this version an AI tool can
    /// at most read those.
    pub fn mcp_access_set(&self, connection_id: &str, access: McpAccess) -> Result<(), StoreError> {
        let profile = self
            .connection_get(connection_id)?
            .ok_or_else(|| StoreError::Refused("no saved connection with that id".into()))?;
        if access == McpAccess::ReadWrite && McpAccess::read_write_refused(&profile) {
            return Err(StoreError::Refused(
                "read and write is not available for a connection tagged prod or staging, \
                 or marked read-only; choose read only or off"
                    .into(),
            ));
        }
        match access {
            McpAccess::Off => {
                self.conn.execute(
                    "DELETE FROM mcp_access WHERE connection_id = ?1",
                    params![connection_id],
                )?;
            }
            _ => {
                self.conn.execute(
                    "INSERT INTO mcp_access (connection_id, access, updated_at)
                     VALUES (?1, ?2, unixepoch())
                     ON CONFLICT(connection_id) DO UPDATE SET access = ?2, updated_at = unixepoch()",
                    params![connection_id, access.as_str()],
                )?;
            }
        }
        Ok(())
    }

    fn row_to_connection(r: &rusqlite::Row<'_>) -> rusqlite::Result<ConnectionRecord> {
        Ok(ConnectionRecord {
            id: r.get(0)?,
            name: r.get(1)?,
            engine: r.get(2)?,
            environment: r.get(3)?,
            color: r.get(4)?,
            read_only: r.get::<_, i64>(5)? != 0,
            host: r.get(6)?,
            port: r.get::<_, i64>(7)? as u16,
            database: r.get(8)?,
            username: r.get(9)?,
            secret_ref: r.get(10)?,
            tls_mode: r.get(11)?,
            tls_ca_path: r.get(12)?,
            ssh_json: r.get(13)?,
            options_json: r.get(14)?,
            statement_timeout_ms: r.get::<_, i64>(15)?.max(0) as u64,
        })
    }
}

const HISTORY_LIST_SQL: &str = "SELECT id, connection_key, sql_text, status, error_text,
               rows_returned, rows_affected, started_at, duration_ms, favorite, actor
        FROM query_history
        WHERE (?1 IS NULL OR sql_text LIKE ?1)
        ORDER BY started_at DESC, rowid DESC LIMIT ?2";

/// Deletes every non-favorite past the newest `?1`. `LIMIT -1 OFFSET n` is
/// SQLite's spelling of "everything after the first n".
const HISTORY_PRUNE_SQL: &str = "DELETE FROM query_history WHERE rowid IN (
          SELECT rowid FROM query_history WHERE favorite = 0
          ORDER BY started_at DESC LIMIT -1 OFFSET ?1)";

const AUDIT_PRUNE_SQL: &str = "DELETE FROM audit_log WHERE rowid IN (
          SELECT rowid FROM audit_log ORDER BY at DESC LIMIT -1 OFFSET ?1)";

const AUDIT_LIST_SQL: &str =
    "SELECT connection_key, environment, sql_text, at, actor FROM audit_log
        ORDER BY at DESC LIMIT ?1";

const CONNECTION_SELECT: &str = "SELECT id, name, engine, environment, color, read_only,
        host, port, database, username, secret_ref,
        tls_mode, tls_ca_path, ssh_json, options_json, statement_timeout_ms FROM connections";

/// A saved connection profile. Never contains a secret value.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRecord {
    pub id: String,
    pub name: String,
    /// `postgres` or `sqlite` (see [`ENGINES`]). For SQLite, `database` is
    /// the file's path and host, port, user, password, TLS and SSH are unused.
    #[serde(default = "default_engine")]
    pub engine: String,
    pub environment: Option<String>,
    pub color: Option<String>,
    pub read_only: bool,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: String,
    /// Opaque keychain reference (see credential-store), never the secret.
    pub secret_ref: Option<String>,
    pub tls_mode: String,
    pub tls_ca_path: Option<String>,
    pub ssh_json: Option<String>,
    pub options_json: Option<String>,
    /// Server-side ceiling on a single statement, in milliseconds. 0 means no
    /// limit, matching PostgreSQL's own meaning for `statement_timeout`.
    #[serde(default)]
    pub statement_timeout_ms: u64,
}

fn default_engine() -> String {
    "postgres".into()
}

/// A reusable SQL snippet (Phase 2).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnippetRecord {
    pub id: String,
    pub name: String,
    pub body: String,
    pub tags: Option<String>,
}

/// A prod audit entry (Phase 6): full SQL text, always retained.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEntry {
    pub connection_key: String,
    pub environment: Option<String>,
    pub sql_text: String,
    pub at: i64,
    /// Who sent it: None is the app's window, `MCP · <client>` an AI tool.
    #[serde(default)]
    pub actor: Option<String>,
}

/// How far an MCP client (an AI tool talking to `tuplenest-desktop mcp`) may
/// reach into one saved profile. `Off` — the default — hides it entirely.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpAccess {
    Off,
    ReadOnly,
    ReadWrite,
}

impl McpAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            McpAccess::Off => "off",
            McpAccess::ReadOnly => "read_only",
            McpAccess::ReadWrite => "read_write",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" => Some(McpAccess::Off),
            "read_only" => Some(McpAccess::ReadOnly),
            "read_write" => Some(McpAccess::ReadWrite),
            _ => None,
        }
    }

    /// Anything unrecognised in the table is no access, not some access.
    fn parse_or_off(s: &str) -> Self {
        Self::parse(s).unwrap_or(McpAccess::Off)
    }

    /// Is read and write withheld from this profile? Everything but a dev or
    /// test profile: prod, staging, an untagged one (which may well be a
    /// production database nobody tagged), and one marked read-only.
    pub fn read_write_refused(profile: &ConnectionRecord) -> bool {
        profile.read_only || !matches!(profile.environment.as_deref(), Some("dev" | "test"))
    }

    /// The access that applies now. A profile set to read and write and later
    /// re-tagged prod (or marked read-only) drops to read only rather than
    /// keeping a grant the setter would refuse today.
    pub fn effective(stored: McpAccess, profile: &ConnectionRecord) -> McpAccess {
        if stored == McpAccess::ReadWrite && Self::read_write_refused(profile) {
            McpAccess::ReadOnly
        } else {
            stored
        }
    }
}

/// One recorded execution. `sql_text` may be None (prod text exclusion).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub connection_key: String,
    pub sql_text: Option<String>,
    /// 'success' | 'error' | 'cancelled'
    pub status: String,
    pub error_text: Option<String>,
    pub rows_returned: u64,
    pub rows_affected: Option<u64>,
    /// Unix seconds.
    pub started_at: i64,
    pub duration_ms: u64,
    pub favorite: bool,
    /// Who sent it: None is the app's window, `MCP · <client>` an AI tool.
    #[serde(default)]
    pub actor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabRecord {
    pub id: String,
    pub kind: String,
    pub title: Option<String>,
    pub position: i64,
    pub pinned: bool,
    pub state_json: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(store: &Store, sql: &str) -> String {
        let mut stmt = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        // The plan does not depend on the values, only on there being some.
        let nulls = vec![rusqlite::types::Null; stmt.parameter_count()];
        let rows = stmt
            .query_map(rusqlite::params_from_iter(nulls), |r| r.get::<_, String>(3))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        rows.join(" | ")
    }

    /// The connection is set up small and durable, and stays that way. These
    /// are per-connection settings, so a regression here is silent: SQLite
    /// just goes back to a 2 MB cache and an fsync per commit.
    #[test]
    fn connection_is_tuned_for_a_small_durable_store() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("tuned.db")).unwrap();
        let pragma = |name: &str| -> i64 {
            store
                .conn
                .query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
                .unwrap()
        };
        let mode: String = store
            .conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mode, "wal");
        assert_eq!(pragma("synchronous"), 2, "FULL");
        assert_eq!(pragma("cache_size"), -CACHE_KIB);
        assert_eq!(pragma("wal_autocheckpoint"), WAL_AUTOCHECKPOINT_PAGES);
        assert_eq!(pragma("journal_size_limit"), WAL_SIZE_LIMIT_BYTES);
        assert_eq!(pragma("foreign_keys"), 1);
    }

    /// The per-statement prunes and the newest-first lists must be answered
    /// from an index, with no sort step. If a query or index is reworded so
    /// the planner falls back to scanning and sorting, this fails.
    #[test]
    fn history_and_audit_hot_paths_use_indexes_without_sorting() {
        let store = Store::open_in_memory().unwrap();
        for (sql, index) in [
            (HISTORY_LIST_SQL, "idx_history_started"),
            (HISTORY_PRUNE_SQL, "idx_history_prune"),
            (AUDIT_LIST_SQL, "idx_audit_at"),
            (AUDIT_PRUNE_SQL, "idx_audit_at"),
        ] {
            let plan = plan(&store, sql);
            assert!(plan.contains(index), "{sql}\n  plan: {plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{sql}\n  plan: {plan}");
        }
    }

    #[test]
    fn migrates_fresh_store_to_current() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    }

    /// An existing user's database must survive the upgrade with its profiles
    /// intact. Built by hand at v5 rather than by calling `migrate` with the
    /// current code, so this keeps testing the real upgrade path after v6 stops
    /// being the newest version.
    #[test]
    fn upgrades_a_v5_database_without_losing_profiles() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_V1).unwrap();
        conn.execute_batch(MIGRATION_V2).unwrap();
        conn.execute_batch(MIGRATION_V3).unwrap();
        conn.execute_batch(MIGRATION_V4).unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '5')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO connections (id, name, driver, environment, host, port, database,
                                      username, tls_mode)
             VALUES ('old', 'Existing profile', 'postgres', 'prod', 'db.internal', 5432,
                     'app', 'reader', 'verify-full')",
            [],
        )
        .unwrap();

        // Sanity: the column really is absent before the upgrade, so the
        // assertions below are about the migration and not about nothing.
        let store = Store { conn };
        assert!(!store
            .column_exists("connections", "statement_timeout_ms")
            .unwrap());

        let store = Store::init(store.conn).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);

        let rec = store.connection_get("old").unwrap().unwrap();
        assert_eq!(rec.name, "Existing profile");
        assert_eq!(rec.host, "db.internal");
        // Existing profiles keep PostgreSQL's own meaning of "no limit".
        assert_eq!(rec.statement_timeout_ms, 0);
    }

    /// Opening twice must not try to add the column a second time — SQLite
    /// treats a duplicate ADD COLUMN as an error, not a no-op.
    #[test]
    fn migrating_an_already_current_database_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tuplenest.db");
        {
            let store = Store::open(&path).unwrap();
            store
                .connection_upsert(&sample_connection("c1", "One"))
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(store.connection_list().unwrap().len(), 1);
    }

    #[test]
    fn a_timeout_survives_a_round_trip() {
        let store = Store::open_in_memory().unwrap();
        let mut rec = sample_connection("c1", "Prod");
        rec.statement_timeout_ms = 30_000;
        store.connection_upsert(&rec).unwrap();
        assert_eq!(
            store
                .connection_get("c1")
                .unwrap()
                .unwrap()
                .statement_timeout_ms,
            30_000
        );

        // And an edit back to "no limit" must stick, or a user could never
        // remove a ceiling they had set.
        rec.statement_timeout_ms = 0;
        store.connection_upsert(&rec).unwrap();
        assert_eq!(
            store
                .connection_get("c1")
                .unwrap()
                .unwrap()
                .statement_timeout_ms,
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn on_disk_db_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tuplenest.db");
        let store = Store::open(&path).unwrap();
        // Force the WAL/SHM siblings into existence with a write.
        store.setting_set("k", &serde_json::json!("v")).unwrap();
        secure_sqlite_files(&path);
        for suffix in ["", "-wal", "-shm"] {
            let p = std::path::PathBuf::from(format!("{}{}", path.display(), suffix));
            if let Ok(meta) = std::fs::metadata(&p) {
                assert_eq!(
                    meta.permissions().mode() & 0o777,
                    0o600,
                    "{p:?} must be owner-only, not world-readable"
                );
            }
        }
    }

    #[test]
    fn fresh_store_has_the_tables_its_version_claims() {
        // The version number is a claim about the schema. Recording 4 without
        // creating v4's tables is exactly the bug that shipped: every snippet
        // save failed, and the prod audit log recorded nothing at all.
        let store = Store::open_in_memory().unwrap();
        store.snippet_list().expect("snippets table missing");
        store
            .conn
            .query_row("SELECT count(*) FROM audit_log", [], |r| r.get::<_, i64>(0))
            .expect("audit_log table missing");
    }

    #[test]
    fn repairs_a_store_that_recorded_v4_without_v4s_tables() {
        // A real database from this machine: schema_version = 4, no snippets
        // and no audit_log. The runner trusts the number, so v4 could never
        // run again and the feature was broken forever.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("broken.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch(MIGRATION_V2).unwrap();
            conn.execute_batch(MIGRATION_V3).unwrap();
            // v4 skipped, but claimed:
            conn.execute(
                "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '4')",
                [],
            )
            .unwrap();
        }

        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        store
            .snippet_list()
            .expect("snippets should have been repaired");

        // And it actually works now, rather than merely existing.
        store
            .snippet_upsert(&SnippetRecord {
                id: "s1".into(),
                name: "recent users".into(),
                body: "select * from users".into(),
                tags: None,
            })
            .unwrap();
        assert_eq!(store.snippet_list().unwrap().len(), 1);
    }

    #[test]
    fn repair_leaves_a_healthy_v4_store_alone() {
        // The repair is IF NOT EXISTS, so it must not disturb a database that
        // really did get v4 — including the rows already in it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ok.db");
        {
            let store = Store::open(&path).unwrap();
            store
                .snippet_upsert(&SnippetRecord {
                    id: "keep".into(),
                    name: "keep me".into(),
                    body: "select 1".into(),
                    tags: None,
                })
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        let all = store.snippet_list().unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "keep me");
    }

    #[test]
    fn upgrades_v1_store_to_v2_preserving_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v1.db");
        // Build a genuine v1 store on disk.
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '1')",
                [],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO settings (key, value_json, updated_at) VALUES ('theme','\"dark\"',0)",
                [],
            )
            .unwrap();
        }
        // Reopen: must migrate to the current version and keep old data.
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(
            store.setting_get::<String>("theme").unwrap().unwrap(),
            "dark"
        );
        assert!(store.connection_list().unwrap().is_empty());
    }

    #[test]
    fn read_write_for_ai_tools_is_only_for_dev_and_test() {
        let with = |env: Option<&str>, read_only: bool| ConnectionRecord {
            environment: env.map(str::to_owned),
            read_only,
            ..sample_connection("c", "c")
        };
        for env in [Some("dev"), Some("test")] {
            assert!(!McpAccess::read_write_refused(&with(env, false)), "{env:?}");
            assert!(
                McpAccess::read_write_refused(&with(env, true)),
                "{env:?} read-only"
            );
        }
        // Untagged may well be production nobody tagged.
        for env in [Some("prod"), Some("staging"), None, Some(""), Some("qa")] {
            assert!(McpAccess::read_write_refused(&with(env, false)), "{env:?}");
            assert_eq!(
                McpAccess::effective(McpAccess::ReadWrite, &with(env, false)),
                McpAccess::ReadOnly
            );
        }
    }

    fn sample_connection(id: &str, name: &str) -> ConnectionRecord {
        ConnectionRecord {
            id: id.into(),
            name: name.into(),
            engine: "postgres".into(),
            environment: Some("dev".into()),
            color: Some("#3fa7ff".into()),
            read_only: false,
            host: "localhost".into(),
            port: 5432,
            database: "postgres".into(),
            username: "talaat".into(),
            secret_ref: Some("tn-secret-abc".into()),
            tls_mode: "disabled".into(),
            tls_ca_path: None,
            ssh_json: None,
            options_json: None,
            statement_timeout_ms: 0,
        }
    }

    /// v8 → v9: every existing profile is PostgreSQL, and the store refuses
    /// an engine it has no driver for.
    #[test]
    fn upgrades_a_v8_database_every_profile_postgres() {
        let conn = Connection::open_in_memory().unwrap();
        for m in [MIGRATION_V1, MIGRATION_V2, MIGRATION_V3, MIGRATION_V4] {
            conn.execute_batch(m).unwrap();
        }
        conn.execute_batch(
            "ALTER TABLE connections ADD COLUMN statement_timeout_ms INTEGER NOT NULL DEFAULT 0",
        )
        .unwrap();
        conn.execute_batch(MIGRATION_V7).unwrap();
        conn.execute_batch(MIGRATION_V8).unwrap();
        for table in ["audit_log", "query_history"] {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN actor TEXT"))
                .unwrap();
        }
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '8')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO connections (id, name, driver, environment, host, port, database,
                                      username, tls_mode)
             VALUES ('old', 'Existing', 'postgres', 'prod', 'db.internal', 5432, 'app',
                     'reader', 'verify-full')",
            [],
        )
        .unwrap();
        let store = Store { conn };
        assert!(!store.column_exists("connections", "engine").unwrap());

        let store = Store::init(store.conn).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let rec = store.connection_get("old").unwrap().unwrap();
        assert_eq!(rec.engine, "postgres");
        assert_eq!(rec.host, "db.internal");

        // Re-running is a no-op, not a duplicate ADD COLUMN.
        let store = Store::init(store.conn).unwrap();
        assert_eq!(store.connection_list().unwrap().len(), 1);

        let mut bad = sample_connection("x", "x");
        bad.engine = "oracle".into();
        assert!(store.connection_upsert(&bad).is_err());
    }

    #[test]
    fn a_sqlite_profile_round_trips_with_its_path() {
        let store = Store::open_in_memory().unwrap();
        let rec = ConnectionRecord {
            engine: "sqlite".into(),
            host: String::new(),
            port: 0,
            database: "/home/me/app.db".into(),
            username: String::new(),
            secret_ref: None,
            ..sample_connection("s1", "Local file")
        };
        store.connection_upsert(&rec).unwrap();
        assert_eq!(store.connection_get("s1").unwrap().unwrap(), rec);
        // The legacy column follows.
        let driver: String = store
            .conn
            .query_row("SELECT driver FROM connections WHERE id = 's1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(driver, "sqlite");
        // A record serialized by an older frontend, without `engine`.
        let json = serde_json::to_value(&rec).unwrap();
        let mut obj = json.as_object().unwrap().clone();
        obj.remove("engine");
        let back: ConnectionRecord = serde_json::from_value(obj.into()).unwrap();
        assert_eq!(back.engine, "postgres");
    }

    #[test]
    fn connection_crud_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        let mut rec = sample_connection("c1", "Local PG");
        store.connection_upsert(&rec).unwrap();
        assert_eq!(store.connection_get("c1").unwrap().unwrap(), rec);

        // Update in place keeps a single row.
        rec.name = "Local PG (renamed)".into();
        rec.read_only = true;
        store.connection_upsert(&rec).unwrap();
        let listed = store.connection_list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0], rec);

        // List is name-sorted, case-insensitive.
        store
            .connection_upsert(&sample_connection("c2", "aurora"))
            .unwrap();
        let names: Vec<_> = store
            .connection_list()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, vec!["aurora", "Local PG (renamed)"]);

        // Delete returns the secret_ref for keychain cleanup.
        let secret_ref = store.connection_delete("c1").unwrap();
        assert_eq!(secret_ref.as_deref(), Some("tn-secret-abc"));
        assert!(store.connection_get("c1").unwrap().is_none());
        // Idempotent delete.
        assert!(store.connection_delete("c1").unwrap().is_none());
    }

    fn history(id: &str, started_at: i64, sql: Option<&str>, favorite: bool) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            connection_key: "talaat@localhost:5432/postgres".into(),
            sql_text: sql.map(String::from),
            status: "success".into(),
            error_text: None,
            rows_returned: 42,
            rows_affected: None,
            started_at,
            duration_ms: 7,
            favorite,
            actor: None,
        }
    }

    #[test]
    fn history_roundtrip_search_and_favorite() {
        let store = Store::open_in_memory().unwrap();
        store
            .history_add(&history("h1", 100, Some("select * from users"), false), 100)
            .unwrap();
        store
            .history_add(
                &history("h2", 200, Some("update orders set x=1"), false),
                100,
            )
            .unwrap();
        store
            .history_add(&history("h3", 300, None, false), 100) // prod: no text
            .unwrap();

        // Newest first.
        let all = store.history_list(None, 10).unwrap();
        assert_eq!(
            all.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["h3", "h2", "h1"]
        );
        assert_eq!(all[0].sql_text, None);
        assert_eq!(all[2].rows_returned, 42);

        // Search hits SQL text only.
        let hits = store.history_list(Some("users"), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "h1");

        // Favorite toggle round-trips.
        store.history_set_favorite("h1", true).unwrap();
        assert!(store.history_list(Some("users"), 10).unwrap()[0].favorite);
    }

    #[test]
    fn history_retention_prunes_oldest_but_spares_favorites() {
        let store = Store::open_in_memory().unwrap();
        store
            .history_add(&history("old-fav", 1, Some("select 1"), true), 3)
            .unwrap();
        for i in 0..5 {
            store
                .history_add(
                    &history(&format!("h{i}"), 10 + i, Some("select 2"), false),
                    3,
                )
                .unwrap();
        }
        let ids: Vec<_> = store
            .history_list(None, 100)
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect();
        // 3 newest non-favorites kept + the favorite, regardless of age.
        assert_eq!(ids, vec!["h4", "h3", "h2", "old-fav"]);

        // Clear keeps favorites by default, removes them when asked.
        store.history_clear(false).unwrap();
        let ids: Vec<_> = store
            .history_list(None, 100)
            .unwrap()
            .into_iter()
            .map(|h| h.id)
            .collect();
        assert_eq!(ids, vec!["old-fav"]);
        store.history_clear(true).unwrap();
        assert!(store.history_list(None, 100).unwrap().is_empty());
    }

    #[test]
    fn upgrades_v2_store_to_v3() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v2.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch(MIGRATION_V2).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '2')",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(store.history_list(None, 10).unwrap().is_empty());
    }

    #[test]
    fn snippets_and_audit_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        store
            .snippet_upsert(&SnippetRecord {
                id: "s1".into(),
                name: "count rows".into(),
                body: "select count(*) from ".into(),
                tags: Some("util".into()),
            })
            .unwrap();
        store
            .snippet_upsert(&SnippetRecord {
                id: "s1".into(),
                name: "count rows".into(),
                body: "select count(*) from orders".into(),
                tags: None,
            })
            .unwrap();
        let list = store.snippet_list().unwrap();
        assert_eq!(list.len(), 1, "upsert keeps one row");
        assert_eq!(list[0].body, "select count(*) from orders");
        store.snippet_delete("s1").unwrap();
        assert!(store.snippet_list().unwrap().is_empty());

        store
            .audit_add("app@prod:5432/pay", Some("prod"), "delete from t")
            .unwrap();
        let audit = store.audit_list(10).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].sql_text, "delete from t");
        assert_eq!(audit[0].environment.as_deref(), Some("prod"));
    }

    #[test]
    fn upgrades_v3_store_to_v4() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v3.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(MIGRATION_V1).unwrap();
            conn.execute_batch(MIGRATION_V2).unwrap();
            conn.execute_batch(MIGRATION_V3).unwrap();
            conn.execute(
                "INSERT INTO meta (key, value) VALUES ('schema_version', '3')",
                [],
            )
            .unwrap();
        }
        let store = Store::open(&path).unwrap();
        // Against the constant, not a literal: a version bump is not a reason
        // for this test to fail, and pinning the number here is what let the
        // v4 gap go unnoticed.
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert!(store.snippet_list().unwrap().is_empty());
        assert!(store.audit_list(10).unwrap().is_empty());
    }

    #[test]
    fn every_profile_starts_with_mcp_off() {
        let store = Store::open_in_memory().unwrap();
        store
            .connection_upsert(&sample_connection("c1", "dev db"))
            .unwrap();
        assert_eq!(store.mcp_access_get("c1").unwrap(), McpAccess::Off);
        assert_eq!(store.mcp_access_get("missing").unwrap(), McpAccess::Off);
        let list = store.mcp_access_list().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].1, McpAccess::Off);
    }

    #[test]
    fn mcp_access_round_trips_and_off_removes_the_row() {
        let store = Store::open_in_memory().unwrap();
        store
            .connection_upsert(&sample_connection("c1", "dev db"))
            .unwrap();
        store.mcp_access_set("c1", McpAccess::ReadWrite).unwrap();
        assert_eq!(store.mcp_access_get("c1").unwrap(), McpAccess::ReadWrite);
        store.mcp_access_set("c1", McpAccess::ReadOnly).unwrap();
        assert_eq!(store.mcp_access_get("c1").unwrap(), McpAccess::ReadOnly);
        store.mcp_access_set("c1", McpAccess::Off).unwrap();
        assert_eq!(store.mcp_access_get("c1").unwrap(), McpAccess::Off);
        let rows: i64 = store
            .conn
            .query_row("SELECT count(*) FROM mcp_access", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn mcp_access_parses_only_its_own_names() {
        for a in [McpAccess::Off, McpAccess::ReadOnly, McpAccess::ReadWrite] {
            assert_eq!(McpAccess::parse(a.as_str()), Some(a));
        }
        assert_eq!(McpAccess::parse("rw"), None);
        assert_eq!(McpAccess::parse_or_off("admin"), McpAccess::Off);
    }

    #[test]
    fn read_write_is_refused_for_prod_staging_and_read_only_profiles() {
        let store = Store::open_in_memory().unwrap();
        for (id, env, read_only) in [
            ("p", Some("prod"), false),
            ("s", Some("staging"), false),
            ("r", Some("dev"), true),
        ] {
            let mut rec = sample_connection(id, id);
            rec.environment = env.map(String::from);
            rec.read_only = read_only;
            store.connection_upsert(&rec).unwrap();
            let err = store.mcp_access_set(id, McpAccess::ReadWrite).unwrap_err();
            assert!(matches!(err, StoreError::Refused(_)), "{id}: {err}");
            assert_eq!(store.mcp_access_get(id).unwrap(), McpAccess::Off);
            store.mcp_access_set(id, McpAccess::ReadOnly).unwrap();
            assert_eq!(store.mcp_access_get(id).unwrap(), McpAccess::ReadOnly);
        }
        assert!(matches!(
            store.mcp_access_set("nope", McpAccess::ReadOnly),
            Err(StoreError::Refused(_))
        ));
    }

    #[test]
    fn a_grant_drops_to_read_only_when_the_profile_becomes_prod() {
        let store = Store::open_in_memory().unwrap();
        let mut rec = sample_connection("c1", "was dev");
        store.connection_upsert(&rec).unwrap();
        store.mcp_access_set("c1", McpAccess::ReadWrite).unwrap();
        rec.environment = Some("prod".into());
        store.connection_upsert(&rec).unwrap();
        assert_eq!(store.mcp_access_get("c1").unwrap(), McpAccess::ReadOnly);
        assert_eq!(store.mcp_access_list().unwrap()[0].1, McpAccess::ReadOnly);
    }

    #[test]
    fn deleting_a_profile_deletes_its_mcp_grant() {
        let store = Store::open_in_memory().unwrap();
        store
            .connection_upsert(&sample_connection("c1", "dev db"))
            .unwrap();
        store.mcp_access_set("c1", McpAccess::ReadOnly).unwrap();
        store.connection_delete("c1").unwrap();
        store
            .connection_upsert(&sample_connection("c1", "dev db again"))
            .unwrap();
        assert_eq!(store.mcp_access_get("c1").unwrap(), McpAccess::Off);
    }

    #[test]
    fn audit_and_history_record_the_actor() {
        let store = Store::open_in_memory().unwrap();
        store
            .audit_add_by("k", Some("staging"), "select 1", Some("MCP · Claude"))
            .unwrap();
        store.audit_add("k", Some("prod"), "select 2").unwrap();
        let audit = store.audit_list(10).unwrap();
        let actors: Vec<_> = audit.iter().map(|a| a.actor.clone()).collect();
        assert!(actors.contains(&Some("MCP · Claude".into())));
        assert!(actors.contains(&None));

        let mut h = history("h1", 1, Some("select 1"), false);
        h.actor = Some("MCP · Cursor".into());
        store.history_add(&h, 10).unwrap();
        assert_eq!(
            store.history_list(None, 10).unwrap()[0].actor.as_deref(),
            Some("MCP · Cursor")
        );
    }

    /// A v7 database with history and audit rows upgrades to v8: rows kept,
    /// actor NULL (they came from the app), MCP off for every profile.
    #[test]
    fn upgrades_a_v7_database_with_mcp_off_and_rows_kept() {
        let conn = Connection::open_in_memory().unwrap();
        for m in [
            MIGRATION_V1,
            MIGRATION_V2,
            MIGRATION_V3,
            MIGRATION_V4,
            MIGRATION_V5,
        ] {
            conn.execute_batch(m).unwrap();
        }
        conn.execute_batch(
            "ALTER TABLE connections ADD COLUMN statement_timeout_ms INTEGER NOT NULL DEFAULT 0",
        )
        .unwrap();
        conn.execute_batch(MIGRATION_V7).unwrap();
        conn.execute_batch(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '7');
             INSERT INTO connections (id, name, driver, environment, host, port, database,
                                      username, tls_mode)
               VALUES ('old', 'Existing', 'postgres', 'dev', 'h', 5432, 'd', 'u', 'disabled');
             INSERT INTO audit_log (id, connection_key, environment, sql_text, at)
               VALUES ('a1', 'k', 'prod', 'delete from t where id = 1', 5);
             INSERT INTO query_history (id, connection_key, sql_text, status,
                                        rows_returned, started_at, duration_ms)
               VALUES ('h1', 'k', 'select 1', 'success', 1, 5, 1);",
        )
        .unwrap();
        let store = Store::init(conn).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        let audit = store.audit_list(10).unwrap();
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].actor, None);
        assert_eq!(store.history_list(None, 10).unwrap()[0].actor, None);
        assert_eq!(store.mcp_access_get("old").unwrap(), McpAccess::Off);
        // Re-running the migration on an upgraded file is a no-op.
        store.migrate().unwrap();
    }

    #[test]
    fn connection_rejects_invalid_environment() {
        let store = Store::open_in_memory().unwrap();
        let mut rec = sample_connection("c1", "bad env");
        rec.environment = Some("production".into()); // not in CHECK list
        assert!(store.connection_upsert(&rec).is_err());
    }

    #[test]
    fn refuses_future_schema() {
        let store = Store::open_in_memory().unwrap();
        store
            .conn
            .execute("UPDATE meta SET value='999' WHERE key='schema_version'", [])
            .unwrap();
        let err = store.migrate().unwrap_err();
        assert!(matches!(err, StoreError::FutureSchema { found: 999, .. }));
    }

    #[test]
    fn settings_roundtrip_json() {
        let store = Store::open_in_memory().unwrap();
        store.setting_set("theme", &"dark").unwrap();
        store
            .setting_set("density", &serde_json::json!({"rows": "compact"}))
            .unwrap();
        assert_eq!(
            store.setting_get::<String>("theme").unwrap().unwrap(),
            "dark"
        );
        assert!(store.setting_get::<String>("missing").unwrap().is_none());
    }

    #[test]
    fn layout_roundtrip_and_validation() {
        let store = Store::open_in_memory().unwrap();
        store.workspace_upsert("ws1", "Default").unwrap();
        store.layout_save("ws1", r#"{"split":"vertical"}"#).unwrap();
        assert_eq!(
            store.layout_load("ws1").unwrap().unwrap(),
            r#"{"split":"vertical"}"#
        );
        assert!(store.layout_save("ws1", "not-json").is_err());
    }

    #[test]
    fn tabs_replace_and_restore_ordered() {
        let mut store = Store::open_in_memory().unwrap();
        store.workspace_upsert("ws1", "Default").unwrap();
        let tabs = vec![
            TabRecord {
                id: "t1".into(),
                kind: "sql".into(),
                title: Some("query 1".into()),
                position: 0,
                pinned: true,
                state_json: None,
            },
            TabRecord {
                id: "t2".into(),
                kind: "table".into(),
                title: None,
                position: 1,
                pinned: false,
                state_json: Some(r#"{"table":"users"}"#.into()),
            },
        ];
        store.tabs_replace("ws1", &tabs).unwrap();
        assert_eq!(store.tabs_list("ws1").unwrap(), tabs);
    }
}
