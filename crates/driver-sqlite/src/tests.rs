use std::collections::BTreeMap;
use std::sync::Mutex as StdMutex;

use super::*;

fn config(path: &std::path::Path, read_only: bool) -> ConnectionConfig {
    ConnectionConfig {
        driver_id: "sqlite".into(),
        name: "t".into(),
        environment: Environment::Dev,
        read_only,
        host: String::new(),
        port: 0,
        database: path.display().to_string(),
        username: String::new(),
        secret_ref: None,
        tls_mode: TlsMode::Disabled,
        tls_ca_path: None,
        options: BTreeMap::from([(OPTION_CREATE.to_string(), "true".to_string())]),
        default_statement_timeout_ms: 0,
    }
}

#[derive(Default)]
struct Collect {
    batches: StdMutex<Vec<RowBatch>>,
}

#[async_trait]
impl BatchSink for Collect {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        self.batches.lock().unwrap().push(batch);
        Ok(())
    }
}

impl Collect {
    fn rows(&self) -> Vec<Vec<CellValue>> {
        self.batches
            .lock()
            .unwrap()
            .iter()
            .flat_map(|b| b.rows.clone())
            .collect()
    }
    fn columns(&self) -> Vec<ColumnMeta> {
        self.batches
            .lock()
            .unwrap()
            .iter()
            .find(|b| !b.columns.is_empty())
            .map(|b| b.columns.clone())
            .unwrap_or_default()
    }
}

fn req(sql: &str) -> QueryRequest {
    QueryRequest {
        execution_id: ExecutionId::new(),
        sql: sql.into(),
        params: vec![],
        row_limit: 0,
    }
}

async fn run_sql(s: &mut SqliteSession, sql: &str) -> Result<ExecutionSummary, Box<DriverError>> {
    s.execute(req(sql), &Collect::default()).await
}

async fn fresh() -> (tempfile::TempDir, SqliteSession) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.db");
    let s = SqliteDriver
        .connect_concrete(config(&path, false))
        .await
        .unwrap();
    (dir, s)
}

#[tokio::test]
async fn values_map_exactly_and_declared_types_are_reported() {
    let (_d, mut s) = fresh().await;
    run_sql(
        &mut s,
        "CREATE TABLE t (i INTEGER, r REAL, s TEXT, b BLOB, n VARCHAR(10))",
    )
    .await
    .unwrap();
    run_sql(
        &mut s,
        "INSERT INTO t VALUES (9007199254740993, 1.5, 'héllo', x'00ff', NULL)",
    )
    .await
    .unwrap();
    let sink = Collect::default();
    s.execute(req("SELECT i, r, s, b, n, 1 + 1 AS e FROM t"), &sink)
        .await
        .unwrap();
    let rows = sink.rows();
    assert_eq!(
        rows[0],
        vec![
            CellValue::Int(9_007_199_254_740_993),
            CellValue::Float(1.5),
            CellValue::Text("héllo".into()),
            CellValue::Bytes(vec![0, 255].into()),
            CellValue::Null,
            CellValue::Int(2),
        ]
    );
    let types: Vec<String> = sink.columns().into_iter().map(|c| c.db_type).collect();
    // Declared types as declared; an expression gets its value's class.
    assert_eq!(
        types,
        ["INTEGER", "REAL", "TEXT", "BLOB", "VARCHAR(10)", "INTEGER"]
    );
}

#[tokio::test]
async fn a_read_stops_at_the_cap_and_says_there_was_more() {
    let (_d, mut s) = fresh().await;
    let mut r =
        req("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT x FROM n");
    // An endless series: only stopping at the cap ever returns.
    r.row_limit = 2_500;
    let sink = Collect::default();
    let summary = s.execute(r, &sink).await.unwrap();
    assert_eq!(summary.rows_returned, 2_500);
    assert!(summary.more_rows);
    assert_eq!(sink.rows().len(), 2_500);
    // Batches are bounded and contiguous, and the last says so.
    let batches = sink.batches.lock().unwrap();
    assert!(batches.iter().all(|b| b.rows.len() <= BATCH_SIZE));
    assert!(batches.last().unwrap().is_last);
    for (i, b) in batches.iter().enumerate() {
        assert_eq!(b.sequence, i as u64);
    }
}

#[tokio::test]
async fn exactly_the_cap_is_not_more() {
    let (_d, mut s) = fresh().await;
    let mut r = req("SELECT 1 UNION ALL SELECT 2");
    r.row_limit = 2;
    let summary = s.execute(r, &Collect::default()).await.unwrap();
    assert_eq!(summary.rows_returned, 2);
    assert!(!summary.more_rows);
}

#[tokio::test]
async fn a_write_is_never_cut_short_by_the_cap() {
    let (_d, mut s) = fresh().await;
    run_sql(&mut s, "CREATE TABLE t (x INTEGER)").await.unwrap();
    let mut r = req(
        "INSERT INTO t WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 50) \
         SELECT x FROM n RETURNING x",
    );
    r.row_limit = 10;
    let summary = s.execute(r, &Collect::default()).await.unwrap();
    assert_eq!(summary.rows_returned, 50);
    assert!(!summary.more_rows);
    assert_eq!(summary.rows_affected, Some(50));
}

#[tokio::test]
async fn rows_affected_is_this_statements_count() {
    let (_d, mut s) = fresh().await;
    run_sql(&mut s, "CREATE TABLE t (x INTEGER)").await.unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (1), (2), (3)")
        .await
        .unwrap();
    let up = run_sql(&mut s, "UPDATE t SET x = x + 1 WHERE x > 1")
        .await
        .unwrap();
    assert_eq!(up.rows_affected, Some(2));
    // DDL after DML: not the stale count of the UPDATE.
    let ddl = run_sql(&mut s, "CREATE TABLE u (y)").await.unwrap();
    assert_eq!(ddl.rows_affected, Some(0));
}

#[tokio::test]
async fn numbered_placeholders_bind_by_number_not_by_appearance() {
    let (_d, mut s) = fresh().await;
    let sink = Collect::default();
    let mut r = req("SELECT $2 AS b, $1 AS a, $2 AS b2");
    r.params = vec![ParamValue::Text("one".into()), ParamValue::Int(2)];
    s.execute(r, &sink).await.unwrap();
    assert_eq!(
        sink.rows()[0],
        vec![
            CellValue::Int(2),
            CellValue::Text("one".into()),
            CellValue::Int(2)
        ]
    );
}

#[tokio::test]
async fn several_statements_are_refused_not_half_run() {
    let (_d, mut s) = fresh().await;
    run_sql(&mut s, "CREATE TABLE t (x)").await.unwrap();
    let err = run_sql(&mut s, "INSERT INTO t VALUES (1); DROP TABLE t")
        .await
        .unwrap_err();
    assert_eq!(err.category, ErrorCategory::Syntax);
    let sink = Collect::default();
    s.execute(req("SELECT count(*) FROM t"), &sink)
        .await
        .unwrap();
    assert_eq!(sink.rows()[0], vec![CellValue::Int(0)]);
}

#[tokio::test]
async fn errors_carry_a_category_and_the_extended_code() {
    let (_d, mut s) = fresh().await;
    let e = run_sql(&mut s, "SELEC 1").await.unwrap_err();
    assert_eq!(e.category, ErrorCategory::Syntax);
    assert_eq!(e.native_code.as_deref(), Some("SQLITE_ERROR"));
    let e = run_sql(&mut s, "SELECT * FROM nope").await.unwrap_err();
    assert_eq!(e.category, ErrorCategory::SchemaMissing);
    run_sql(&mut s, "CREATE TABLE t (x INTEGER PRIMARY KEY, y UNIQUE)")
        .await
        .unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (1, 'a')")
        .await
        .unwrap();
    let e = run_sql(&mut s, "INSERT INTO t VALUES (2, 'a')")
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::ConstraintViolation);
    assert_eq!(e.native_code.as_deref(), Some("SQLITE_CONSTRAINT_UNIQUE"));
    assert!(e.original_message.unwrap().contains("t.y"));
    // Foreign keys are enforced.
    run_sql(&mut s, "CREATE TABLE c (p INTEGER REFERENCES t(x))")
        .await
        .unwrap();
    let e = run_sql(&mut s, "INSERT INTO c VALUES (99)")
        .await
        .unwrap_err();
    assert_eq!(
        e.native_code.as_deref(),
        Some("SQLITE_CONSTRAINT_FOREIGNKEY")
    );
}

#[tokio::test]
async fn a_missing_file_is_not_created_unless_asked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing.db");
    let mut cfg = config(&path, false);
    cfg.options.clear();
    let e = SqliteDriver
        .connect_concrete(cfg.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(e.category, ErrorCategory::DatabaseMissing);
    assert!(!path.exists());
    let report = SqliteDriver.test(cfg).await.unwrap();
    assert!(!report.passed());
}

#[tokio::test]
async fn a_file_that_is_not_a_database_fails_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.txt");
    std::fs::write(
        &path,
        "this is not a database, just some text that is long enough",
    )
    .unwrap();
    let e = SqliteDriver
        .connect_concrete(config(&path, false))
        .await
        .err()
        .unwrap();
    assert_eq!(e.native_code.as_deref(), Some("SQLITE_NOTADB"));
}

#[tokio::test]
async fn cancel_interrupts_a_running_statement() {
    let (_d, mut s) = fresh().await;
    let handle = s.cancel_handle();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        handle.cancel().await.unwrap();
    });
    let started = Instant::now();
    // Endless and producing no rows: only an interrupt ends it.
    let e = run_sql(
        &mut s,
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n",
    )
    .await
    .unwrap_err();
    canceller.await.unwrap();
    assert_eq!(e.category, ErrorCategory::Cancelled);
    assert_eq!(e.native_code.as_deref(), Some("SQLITE_INTERRUPT"));
    assert!(started.elapsed() < Duration::from_secs(5));
    // The session is fine afterwards.
    run_sql(&mut s, "SELECT 1").await.unwrap();
}

#[tokio::test]
async fn a_statement_timeout_is_reported_as_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(&dir.path().join("t.db"), false);
    cfg.default_statement_timeout_ms = 100;
    let mut s = SqliteDriver.connect_concrete(cfg).await.unwrap();
    let e = run_sql(
        &mut s,
        "WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n) SELECT count(*) FROM n",
    )
    .await
    .unwrap_err();
    assert_eq!(e.category, ErrorCategory::StatementTimeout);
}

#[tokio::test]
async fn transactions_begin_commit_rollback_and_typed_begin_is_seen() {
    let (_d, mut s) = fresh().await;
    run_sql(&mut s, "CREATE TABLE t (x)").await.unwrap();
    s.begin(TransactionOptions::default()).await.unwrap();
    assert!(s.in_transaction().await.unwrap());
    run_sql(&mut s, "INSERT INTO t VALUES (1)").await.unwrap();
    s.rollback().await.unwrap();
    assert!(!s.in_transaction().await.unwrap());
    assert_eq!(
        s.commit().await.unwrap_err().category,
        ErrorCategory::Internal
    );
    // A BEGIN typed in the editor is a transaction too.
    run_sql(&mut s, "BEGIN").await.unwrap();
    assert!(s.in_transaction().await.unwrap());
    run_sql(&mut s, "SAVEPOINT sp").await.unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (2)").await.unwrap();
    run_sql(&mut s, "RELEASE SAVEPOINT sp").await.unwrap();
    s.commit().await.unwrap();
    let sink = Collect::default();
    s.execute(req("SELECT x FROM t"), &sink).await.unwrap();
    assert_eq!(sink.rows(), vec![vec![CellValue::Int(2)]]);
}

async fn read_only_on(dir: &tempfile::TempDir) -> SqliteSession {
    let path = dir.path().join("ro.db");
    {
        let mut w = SqliteDriver
            .connect_concrete(config(&path, false))
            .await
            .unwrap();
        run_sql(&mut w, "CREATE TABLE t (x)").await.unwrap();
        run_sql(&mut w, "INSERT INTO t VALUES (1)").await.unwrap();
    }
    SqliteDriver
        .connect_concrete(config(&path, true))
        .await
        .unwrap()
}

#[tokio::test]
async fn read_only_refuses_writes() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = read_only_on(&dir).await;
    for sql in [
        "INSERT INTO t VALUES (2)",
        "UPDATE t SET x = 3",
        "DELETE FROM t",
        "DROP TABLE t",
        "CREATE TABLE u (y)",
        "CREATE TEMP TABLE scratch (y)",
    ] {
        let e = run_sql(&mut s, sql).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::ReadOnlyViolation, "{sql}: {e:?}");
    }
    run_sql(&mut s, "SELECT * FROM t").await.unwrap();
}

/// Phase 2 safety verification, guarantee 2: on SQLite the engine judges
/// each statement, so a write behind a comment or a CTE, or inside a
/// transaction, is refused like any other, and the file is unchanged.
#[tokio::test]
async fn read_only_refuses_writes_behind_comments_ctes_and_transactions() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = read_only_on(&dir).await;
    let pragma = Collect::default();
    s.execute(req("PRAGMA query_only"), &pragma).await.unwrap();
    assert_eq!(pragma.rows(), vec![vec![CellValue::Int(1)]]);
    for sql in [
        "/* note */ INSERT INTO t VALUES (2)",
        "-- note\nDELETE FROM t",
        "/* a */ /* b */ UPDATE t SET x = 9",
        "WITH c AS (SELECT 1) DELETE FROM t",
        "WITH c AS (SELECT 9 AS v) UPDATE t SET x = (SELECT v FROM c)",
        "WITH c AS (SELECT 3) INSERT INTO t SELECT * FROM c",
        "REPLACE INTO t VALUES (4)",
        "PRAGMA user_version = 7",
    ] {
        let e = run_sql(&mut s, sql).await.unwrap_err();
        assert_eq!(e.category, ErrorCategory::ReadOnlyViolation, "{sql}: {e:?}");
    }
    // A transaction does not make the session writable.
    let _ = run_sql(&mut s, "BEGIN IMMEDIATE").await;
    let e = run_sql(&mut s, "INSERT INTO t VALUES (5)")
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::ReadOnlyViolation, "{e:?}");
    let _ = run_sql(&mut s, "ROLLBACK").await;
    let sink = Collect::default();
    s.execute(req("SELECT count(*), min(x) FROM t"), &sink)
        .await
        .unwrap();
    assert_eq!(
        sink.rows(),
        vec![vec![CellValue::Int(1), CellValue::Int(1)]]
    );
}

#[tokio::test]
async fn read_only_holds_after_query_only_is_switched_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = read_only_on(&dir).await;
    // The pragma itself may run; it lasts until the next statement at most,
    // and the file is opened read-only besides.
    let _ = run_sql(&mut s, "PRAGMA query_only = OFF").await;
    let e = run_sql(&mut s, "INSERT INTO t VALUES (2)")
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::ReadOnlyViolation);
    let sink = Collect::default();
    s.execute(req("PRAGMA query_only"), &sink).await.unwrap();
    assert_eq!(sink.rows(), vec![vec![CellValue::Int(1)]]);
}

#[tokio::test]
async fn read_only_refuses_writes_through_attach_and_vacuum_into() {
    let dir = tempfile::tempdir().unwrap();
    let other = dir.path().join("other.db");
    {
        let mut w = SqliteDriver
            .connect_concrete(config(&other, false))
            .await
            .unwrap();
        run_sql(&mut w, "CREATE TABLE o (z)").await.unwrap();
    }
    let mut s = read_only_on(&dir).await;
    let lit = other.display().to_string().replace('\'', "''");
    run_sql(&mut s, &format!("ATTACH '{lit}' AS o"))
        .await
        .unwrap();
    let e = run_sql(&mut s, "INSERT INTO o.o VALUES (1)")
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::ReadOnlyViolation, "{e:?}");
    // A URI asking for read-write does not get it either.
    let uri = format!("file:{}?mode=rw", other.display());
    if run_sql(&mut s, &format!("ATTACH '{uri}' AS o2"))
        .await
        .is_ok()
    {
        let e = run_sql(&mut s, "INSERT INTO o2.o VALUES (1)")
            .await
            .unwrap_err();
        assert_eq!(e.category, ErrorCategory::ReadOnlyViolation);
    }
    // A new file the read-only database would be copied into.
    let copy = dir.path().join("copy.db");
    let e = run_sql(
        &mut s,
        &format!(
            "VACUUM INTO '{}'",
            copy.display().to_string().replace('\'', "''")
        ),
    )
    .await
    .unwrap_err();
    assert_eq!(e.category, ErrorCategory::ReadOnlyViolation);
    assert!(!copy.exists());
    // Nothing was written to the attached file.
    let mut w = SqliteDriver
        .connect_concrete(config(&other, false))
        .await
        .unwrap();
    let sink = Collect::default();
    w.execute(req("SELECT count(*) FROM o"), &sink)
        .await
        .unwrap();
    assert_eq!(sink.rows(), vec![vec![CellValue::Int(0)]]);
}

#[tokio::test]
async fn read_only_never_creates_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nope.db");
    assert!(SqliteDriver
        .connect_concrete(config(&path, true))
        .await
        .is_err());
    assert!(!path.exists());
}

#[tokio::test]
async fn metadata_lists_schemas_objects_and_columns() {
    let (dir, mut s) = fresh().await;
    run_sql(
        &mut s,
        "CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL UNIQUE, \
         full TEXT GENERATED ALWAYS AS (email || '!') VIRTUAL)",
    )
    .await
    .unwrap();
    run_sql(
        &mut s,
        "CREATE TABLE logs (msg TEXT, user_id INTEGER REFERENCES users(id))",
    )
    .await
    .unwrap();
    run_sql(&mut s, "CREATE INDEX logs_user ON logs (user_id)")
        .await
        .unwrap();
    run_sql(&mut s, "CREATE VIEW v AS SELECT email FROM users")
        .await
        .unwrap();
    run_sql(
        &mut s,
        "CREATE TABLE kv (k TEXT PRIMARY KEY, v) WITHOUT ROWID",
    )
    .await
    .unwrap();
    let other = dir.path().join("aux.db").display().to_string();
    run_sql(&mut s, &format!("ATTACH '{other}' AS aux"))
        .await
        .unwrap();

    let schemas = s.metadata(MetadataRequest::ListSchemas).await.unwrap();
    assert_eq!(schemas.payload, serde_json::json!(["main", "aux"]));

    let objects = s
        .metadata(MetadataRequest::ListObjects {
            schema: "main".into(),
        })
        .await
        .unwrap()
        .payload;
    let names: Vec<(&str, &str)> = objects
        .as_array()
        .unwrap()
        .iter()
        .map(|o| (o["name"].as_str().unwrap(), o["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        names,
        [
            ("kv", "table"),
            ("logs", "table"),
            ("users", "table"),
            ("v", "view")
        ]
    );

    let users = s
        .metadata(MetadataRequest::DescribeObject {
            schema: "main".into(),
            name: "users".into(),
        })
        .await
        .unwrap()
        .payload;
    let cols = users["columns"].as_array().unwrap();
    assert_eq!(cols[0]["name"], "id");
    assert_eq!(cols[0]["primaryKey"], true);
    assert_eq!(cols[1]["nullable"], false);
    assert_eq!(cols[2]["generated"], true);

    // No declared key: the rowid is the key, and is not itself editable.
    let logs = s
        .metadata(MetadataRequest::DescribeObject {
            schema: "main".into(),
            name: "logs".into(),
        })
        .await
        .unwrap()
        .payload;
    let lc = logs["columns"].as_array().unwrap();
    assert_eq!(lc[0]["name"], "rowid");
    assert_eq!(lc[0]["primaryKey"], true);
    assert_eq!(lc[0]["generated"], true);
    assert_eq!(logs["indexes"][0]["name"], "logs_user");

    // WITHOUT ROWID: its declared key, no rowid.
    let kv = s
        .metadata(MetadataRequest::DescribeObject {
            schema: "main".into(),
            name: "kv".into(),
        })
        .await
        .unwrap()
        .payload;
    assert!(kv["columns"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["name"] != "rowid"));

    let rels = s
        .metadata(MetadataRequest::Relationships {
            schema: "main".into(),
        })
        .await
        .unwrap()
        .payload;
    assert_eq!(rels[0]["from"], "logs");
    assert_eq!(rels[0]["to"], "users");

    let cons = s
        .metadata(MetadataRequest::ListConstraints {
            schema: "main".into(),
            table: "users".into(),
        })
        .await
        .unwrap()
        .payload;
    let kinds: Vec<&str> = cons
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["primary key", "unique"]);

    let found = s
        .metadata(MetadataRequest::SearchObjects {
            term: "mail".into(),
            limit: 10,
        })
        .await
        .unwrap()
        .payload;
    assert!(found["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|i| i["column"] == "email" && i["name"] == "users"));

    // A name is a value, never SQL.
    let e = s
        .metadata(MetadataRequest::ObjectDetails {
            schema: "main\".sqlite_schema; --".into(),
            name: "users".into(),
            object_kind: "table".into(),
        })
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::SchemaMissing);

    let e = s
        .metadata(MetadataRequest::ServerActivity)
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::Unsupported);
}

/// Every metadata payload, byte for byte, for a schema with single- and
/// multi-column foreign keys, automatic, partial and expression indexes, a
/// WITHOUT ROWID table, a view and an attached database. The expected JSON
/// was recorded from the driver before the large-schema changes to these
/// queries (`metadata_golden.json`), so it pins that they changed no result.
#[tokio::test]
async fn metadata_payloads_match_the_recorded_ones() {
    let (dir, mut s) = fresh().await;
    for sql in [
        "CREATE TABLE parent (id INTEGER PRIMARY KEY, code TEXT UNIQUE, a INT, b INT, \
         UNIQUE (a, b))",
        "CREATE TABLE Child (id INTEGER PRIMARY KEY, parent_id INT REFERENCES parent(id), \
         a INT, b INT, note TEXT, FOREIGN KEY (a, b) REFERENCES parent(a, b))",
        // Created against `child`, not `Child`: sqlite_schema keeps the
        // table's own spelling either way.
        "CREATE INDEX child_parent ON child (parent_id)",
        "CREATE UNIQUE INDEX child_note ON Child (note) WHERE note IS NOT NULL",
        "CREATE INDEX child_expr ON Child (lower(note))",
        "CREATE TABLE kv (k TEXT, n INT, code TEXT REFERENCES parent(code), \
         PRIMARY KEY (k, n)) WITHOUT ROWID",
        "CREATE TABLE plain (rowid TEXT, x)",
        "CREATE VIEW v AS SELECT c.id, p.code FROM Child c JOIN parent p ON p.id = c.parent_id",
    ] {
        run_sql(&mut s, sql).await.unwrap();
    }
    let other = dir.path().join("aux.db").display().to_string();
    run_sql(&mut s, &format!("ATTACH '{other}' AS aux"))
        .await
        .unwrap();
    for sql in [
        "CREATE TABLE aux.items (id INTEGER PRIMARY KEY, up INT REFERENCES items(id), \
         sku TEXT NOT NULL UNIQUE)",
        "CREATE INDEX aux.items_up ON items (up)",
        // The same name as a main table: each schema answers for its own.
        "CREATE TABLE aux.parent (id TEXT PRIMARY KEY, item INT REFERENCES items(id))",
    ] {
        run_sql(&mut s, sql).await.unwrap();
    }

    let mut got = Vec::new();
    let mut ask = |label: String, r: Result<MetadataResponse, Box<DriverError>>| {
        got.push(serde_json::json!([
            label,
            match r {
                Ok(r) => r.payload,
                Err(e) => serde_json::json!({ "error": format!("{:?}", e.category) }),
            }
        ]));
    };
    for schema in ["main", "aux", "nope"] {
        ask(
            format!("Relationships {schema}"),
            s.metadata(MetadataRequest::Relationships {
                schema: schema.into(),
            })
            .await,
        );
        for name in [
            "parent", "Child", "child", "CHILD", "kv", "plain", "v", "items", "missing",
        ] {
            let (schema, name) = (schema.to_string(), name.to_string());
            ask(
                format!("DescribeObject {schema}.{name}"),
                s.metadata(MetadataRequest::DescribeObject {
                    schema: schema.clone(),
                    name: name.clone(),
                })
                .await,
            );
            ask(
                format!("ListIndexes {schema}.{name}"),
                s.metadata(MetadataRequest::ListIndexes {
                    schema: schema.clone(),
                    table: name.clone(),
                })
                .await,
            );
            ask(
                format!("ListConstraints {schema}.{name}"),
                s.metadata(MetadataRequest::ListConstraints {
                    schema: schema.clone(),
                    table: name.clone(),
                })
                .await,
            );
            ask(
                format!("ObjectDetails {schema}.{name}"),
                s.metadata(MetadataRequest::ObjectDetails {
                    schema,
                    name,
                    object_kind: "table".into(),
                })
                .await,
            );
        }
    }
    let got = serde_json::Value::Array(got);
    let want: serde_json::Value =
        serde_json::from_str(include_str!("testdata/metadata_golden.json")).unwrap();
    assert_eq!(got, want, "{}", serde_json::to_string_pretty(&got).unwrap());
}

#[tokio::test]
async fn explain_query_plan_returns_rows() {
    let (_d, mut s) = fresh().await;
    run_sql(&mut s, "CREATE TABLE t (x INTEGER PRIMARY KEY)")
        .await
        .unwrap();
    let sink = Collect::default();
    s.execute(req("EXPLAIN QUERY PLAN SELECT * FROM t WHERE x = 1"), &sink)
        .await
        .unwrap();
    let cols: Vec<String> = sink.columns().into_iter().map(|c| c.name).collect();
    assert!(cols.contains(&"detail".to_string()), "{cols:?}");
    assert!(!sink.rows().is_empty());
}

/// A sink that fills up after the first batch, as the app's store does.
struct FullAfterOne {
    seen: StdMutex<usize>,
}

#[async_trait]
impl BatchSink for FullAfterOne {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        *self.seen.lock().unwrap() += batch.rows.len();
        Ok(())
    }
    fn wants_rows(&self) -> bool {
        *self.seen.lock().unwrap() == 0
    }
}

#[tokio::test]
async fn a_full_sink_gets_counts_not_rows() {
    let (_d, mut s) = fresh().await;
    let sink = FullAfterOne {
        seen: StdMutex::new(0),
    };
    let summary = s
        .execute(
            req("WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 5000) SELECT x FROM n"),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(summary.rows_returned, 5000);
    assert_eq!(*sink.seen.lock().unwrap(), BATCH_SIZE);
}

fn dry(sql: &str, verb: DmlVerb, with_returning: Option<&str>) -> DryRunRequest {
    DryRunRequest {
        query: req(sql),
        verb,
        with_returning: with_returning.map(str::to_string),
    }
}

async fn ints(s: &mut SqliteSession, sql: &str) -> Vec<Vec<CellValue>> {
    let sink = Collect::default();
    s.execute(req(sql), &sink).await.unwrap();
    sink.rows()
}

async fn dry_run_table() -> (tempfile::TempDir, SqliteSession) {
    let (d, mut s) = fresh().await;
    run_sql(
        &mut s,
        "CREATE TABLE t (id INTEGER PRIMARY KEY, x INTEGER NOT NULL)",
    )
    .await
    .unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (1, 10), (2, 20), (3, 30)")
        .await
        .unwrap();
    (d, s)
}

#[tokio::test]
async fn dry_run_returns_the_new_rows_and_changes_nothing() {
    let (_d, mut s) = dry_run_table().await;
    let sink = Collect::default();
    let out = s
        .dry_run(
            dry(
                "UPDATE t SET x = x + 1 WHERE id >= 2",
                DmlVerb::Update,
                Some("UPDATE t SET x = x + 1 WHERE id >= 2\nRETURNING *"),
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.scope, DryRunScope::Transaction);
    assert_eq!(out.rows, DryRunRows::Added);
    assert_eq!(out.execution.rows_affected, Some(2));
    assert_eq!(
        sink.rows(),
        vec![
            vec![CellValue::Int(2), CellValue::Int(21)],
            vec![CellValue::Int(3), CellValue::Int(31)],
        ]
    );
    assert!(!s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT x FROM t ORDER BY id").await,
        vec![
            vec![CellValue::Int(10)],
            vec![CellValue::Int(20)],
            vec![CellValue::Int(30)]
        ]
    );
}

#[tokio::test]
async fn dry_run_of_a_delete_shows_the_rows_it_would_remove() {
    let (_d, mut s) = dry_run_table().await;
    let sink = Collect::default();
    let out = s
        .dry_run(
            dry(
                "DELETE FROM t WHERE id = 1",
                DmlVerb::Delete,
                Some("DELETE FROM t WHERE id = 1\nRETURNING *"),
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(1));
    assert_eq!(
        sink.rows(),
        vec![vec![CellValue::Int(1), CellValue::Int(10)]]
    );
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(3)]]
    );
}

#[tokio::test]
async fn dry_run_inside_a_transaction_rolls_back_only_its_savepoint() {
    let (_d, mut s) = dry_run_table().await;
    run_sql(&mut s, "BEGIN").await.unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (4, 40)")
        .await
        .unwrap();
    let out = s
        .dry_run(
            dry(
                "DELETE FROM t",
                DmlVerb::Delete,
                Some("DELETE FROM t\nRETURNING *"),
            ),
            &Collect::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.scope, DryRunScope::Savepoint);
    assert_eq!(out.execution.rows_affected, Some(4));
    // The user's transaction is still open, with their insert in it.
    assert!(s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(4)]]
    );
    s.rollback().await.unwrap();
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(3)]]
    );
}

#[tokio::test]
async fn dry_run_that_fails_still_rolls_back() {
    let (_d, mut s) = dry_run_table().await;
    // Row 1 changes, then row 2 breaks NOT NULL: the statement fails partway.
    let failing = "UPDATE t SET x = CASE id WHEN 1 THEN 0 ELSE NULL END";
    let e = s
        .dry_run(
            dry(
                failing,
                DmlVerb::Update,
                Some(&format!("{failing}\nRETURNING *")),
            ),
            &Collect::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::ConstraintViolation);
    assert!(!s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT x FROM t WHERE id = 1").await,
        vec![vec![CellValue::Int(10)]]
    );

    // Inside a transaction too, and the user's work survives.
    run_sql(&mut s, "BEGIN").await.unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (4, 40)")
        .await
        .unwrap();
    s.dry_run(dry(failing, DmlVerb::Update, None), &Collect::default())
        .await
        .unwrap_err();
    assert!(s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t WHERE x = 0").await,
        vec![vec![CellValue::Int(0)]]
    );
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(4)]]
    );
    s.rollback().await.unwrap();
}

/// An INSERT that never ends: only an interrupt stops it.
const ENDLESS_INSERT: &str = "INSERT INTO t (x) \
     WITH RECURSIVE n(v) AS (SELECT 1 UNION ALL SELECT v + 1 FROM n) SELECT v FROM n";

async fn cancelled_dry_run(s: &mut SqliteSession) -> Box<DriverError> {
    let handle = s.cancel_handle();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        handle.cancel().await.unwrap();
    });
    let e = s
        .dry_run(
            dry(ENDLESS_INSERT, DmlVerb::Insert, None),
            &Collect::default(),
        )
        .await
        .unwrap_err();
    canceller.await.unwrap();
    e
}

#[tokio::test]
async fn a_cancelled_dry_run_is_rolled_back() {
    let (_d, mut s) = dry_run_table().await;
    let e = cancelled_dry_run(&mut s).await;
    assert_eq!(e.category, ErrorCategory::Cancelled);
    assert!(!s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(3)]]
    );
}

#[tokio::test]
async fn a_cancelled_dry_run_inside_a_transaction_says_what_became_of_it() {
    let (_d, mut s) = dry_run_table().await;
    run_sql(&mut s, "BEGIN").await.unwrap();
    run_sql(&mut s, "INSERT INTO t VALUES (4, 40)")
        .await
        .unwrap();
    let e = cancelled_dry_run(&mut s).await;
    if s.in_transaction().await.unwrap() {
        // Undone to the savepoint: the user's insert is still there.
        assert_eq!(e.category, ErrorCategory::Cancelled);
        assert_eq!(
            ints(&mut s, "SELECT count(*) FROM t").await,
            vec![vec![CellValue::Int(4)]]
        );
        s.rollback().await.unwrap();
    } else {
        // SQLite ended the whole transaction: said so, not passed off as a cancel.
        assert_eq!(e.title, "SQLite rolled back your whole transaction");
        assert_eq!(
            ints(&mut s, "SELECT count(*) FROM t").await,
            vec![vec![CellValue::Int(3)]]
        );
    }
}

#[tokio::test]
async fn dry_run_leaves_a_statements_own_returning_unchanged() {
    let (_d, mut s) = dry_run_table().await;
    let sink = Collect::default();
    let out = s
        .dry_run(
            dry(
                "INSERT INTO t (x) VALUES (50) RETURNING x * 2 AS doubled",
                DmlVerb::Insert,
                None,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.rows, DryRunRows::Own);
    assert_eq!(sink.columns()[0].name, "doubled");
    assert_eq!(sink.rows(), vec![vec![CellValue::Int(100)]]);
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(3)]]
    );
}

#[tokio::test]
async fn a_read_only_connection_offers_no_dry_run() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = read_only_on(&dir).await;
    let e = s
        .dry_run(
            dry(
                "DELETE FROM t",
                DmlVerb::Delete,
                Some("DELETE FROM t\nRETURNING *"),
            ),
            &Collect::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::Authorization);
}

/* ---------------- data dictionary ---------------- */

const DICT_SCHEMA: &[&str] = &[
    "CREATE TABLE users (
        id INTEGER PRIMARY KEY,
        email TEXT NOT NULL UNIQUE,
        -- a CHECK in a comment is not a constraint: CHECK (nope)
        note TEXT DEFAULT 'CHECK (not one either)',
        age INTEGER CONSTRAINT adult CHECK (age >= 18),
        twice INTEGER GENERATED ALWAYS AS (age * 2) VIRTUAL,
        CHECK (length(email) > 3)
    )",
    "CREATE TABLE \"order|items\" (
        order_id INTEGER NOT NULL,
        user_id INTEGER REFERENCES users ON DELETE CASCADE,
        sku TEXT,
        PRIMARY KEY (order_id, sku),
        CONSTRAINT \"sku ok\" CHECK (sku <> '')
    )",
    "CREATE INDEX order_items_user ON \"order|items\" (user_id)",
    "CREATE VIEW adults AS SELECT id, email FROM users WHERE age >= 18",
];

async fn dictionary_db(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let path = dir.path().join("dict.db");
    let mut s = SqliteDriver
        .connect_concrete(config(&path, false))
        .await
        .unwrap();
    for sql in DICT_SCHEMA {
        run_sql(&mut s, sql).await.unwrap();
    }
    path
}

fn names(ns: &[&str]) -> Vec<String> {
    ns.iter().map(|s| s.to_string()).collect()
}

#[tokio::test]
async fn dictionary_reads_columns_keys_checks_and_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dictionary_db(&dir).await;
    let s = SqliteDriver
        .connect_concrete(config(&path, false))
        .await
        .unwrap();
    let t = s
        .dictionary_tables(
            "main",
            &names(&["users", "order|items", "adults", "missing"]),
        )
        .await
        .unwrap();
    // In the order asked for; a name that is not there is left out.
    let got: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(got, ["users", "order|items", "adults"]);

    let users = &t[0];
    let cols: Vec<(&str, &str, bool, Option<&str>)> = users
        .columns
        .iter()
        .map(|c| {
            (
                c.name.as_str(),
                c.db_type.as_str(),
                c.nullable,
                c.default.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        cols,
        [
            ("id", "INTEGER", true, None),
            ("email", "TEXT", false, None),
            ("note", "TEXT", true, Some("'CHECK (not one either)'")),
            ("age", "INTEGER", true, None),
            ("twice", "INTEGER", true, Some("GENERATED ALWAYS (VIRTUAL)")),
        ]
    );
    assert_eq!(users.primary_key.as_ref().unwrap().columns, ["id"]);
    assert_eq!(users.uniques.len(), 1);
    assert_eq!(users.uniques[0].columns, ["email"]);
    // Both checks, the named one with its name; nothing from the comment or
    // the string default.
    let checks: Vec<(Option<&str>, &str)> = users
        .checks
        .iter()
        .map(|c| (c.name.as_deref(), c.definition.as_str()))
        .collect();
    assert_eq!(
        checks,
        [
            (Some("adult"), "CHECK (age >= 18)"),
            (None, "CHECK (length(email) > 3)"),
        ]
    );
    // SQLite keeps no sizes or comments; never analyzed, so no estimate.
    assert_eq!(users.total_bytes, None);
    assert_eq!(users.rows_estimate, None);
    assert!(users.columns.iter().all(|c| c.comment.is_none()));

    let items = &t[1];
    assert_eq!(
        items.primary_key.as_ref().unwrap().columns,
        ["order_id", "sku"]
    );
    assert_eq!(items.foreign_keys.len(), 1);
    let fk = &items.foreign_keys[0];
    assert_eq!(fk.columns, ["user_id"]);
    assert_eq!(
        (fk.ref_schema.as_str(), fk.ref_table.as_str()),
        ("main", "users")
    );
    // `REFERENCES users` with no column list is users' key.
    assert_eq!(fk.ref_columns, ["id"]);
    assert_eq!(
        fk.definition,
        "FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE"
    );
    assert_eq!(items.checks[0].name.as_deref(), Some("sku ok"));
    assert!(items
        .indexes
        .iter()
        .any(|i| i.name == "order_items_user" && i.definition.contains("CREATE INDEX")));

    let view = &t[2];
    assert_eq!(view.columns.len(), 2);
    assert!(view.primary_key.is_none() && view.indexes.is_empty() && view.checks.is_empty());
}

#[tokio::test]
async fn dictionary_works_read_only_and_reads_estimates_from_analyze() {
    let dir = tempfile::tempdir().unwrap();
    let path = dictionary_db(&dir).await;
    {
        let mut w = SqliteDriver
            .connect_concrete(config(&path, false))
            .await
            .unwrap();
        run_sql(
            &mut w,
            "INSERT INTO users (id, email, age) VALUES (1, 'a@b.c', 20), (2, 'd@e.f', 30)",
        )
        .await
        .unwrap();
        run_sql(&mut w, "ANALYZE").await.unwrap();
    }
    let s = SqliteDriver
        .connect_concrete(config(&path, true))
        .await
        .unwrap();
    let t = s
        .dictionary_tables("main", &names(&["users", "order|items"]))
        .await
        .unwrap();
    assert_eq!(t[0].rows_estimate, Some(2));
    // Analyzed, but empty: no entry, or an entry of 0.
    assert!(
        matches!(t[1].rows_estimate, None | Some(0)),
        "{:?}",
        t[1].rows_estimate
    );
}

#[tokio::test]
async fn dictionary_refuses_an_unknown_schema_and_an_oversized_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dictionary_db(&dir).await;
    let s = SqliteDriver
        .connect_concrete(config(&path, false))
        .await
        .unwrap();
    let e = s
        .dictionary_tables("nope", &names(&["users"]))
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::SchemaMissing);
    let many: Vec<String> = (0..=DICTIONARY_PAGE_MAX).map(|i| format!("t{i}")).collect();
    assert!(s.dictionary_tables("main", &many).await.is_err());
}

#[test]
fn check_clauses_are_found_and_strings_are_not_mistaken_for_them() {
    let sql = "CREATE TABLE t (a INT CHECK (a > (1 + 2)), b TEXT DEFAULT ')CHECK(', \
               [check x] INT, \"c\"\"q\" INT, CONSTRAINT [n m] check(b <> 'it''s'))";
    let found = crate::metadata::check_constraints(sql);
    let got: Vec<(Option<&str>, &str)> = found
        .iter()
        .map(|c| (c.name.as_deref(), c.definition.as_str()))
        .collect();
    assert_eq!(
        got,
        [
            (None, "CHECK (a > (1 + 2))"),
            (Some("n m"), "CHECK (b <> 'it''s')"),
        ]
    );
}

/// A deferred foreign key is checked at COMMIT, which a dry run never
/// reaches: a statement that would fail there fails the dry run.
#[tokio::test]
async fn dry_run_fails_when_a_deferred_foreign_key_would_fail_at_commit() {
    let (_d, mut s) = dry_run_table().await;
    run_sql(
        &mut s,
        "CREATE TABLE child (id INTEGER PRIMARY KEY, \
         p INTEGER REFERENCES t(id) DEFERRABLE INITIALLY DEFERRED)",
    )
    .await
    .unwrap();
    run_sql(&mut s, "INSERT INTO child VALUES (1, 2)")
        .await
        .unwrap();

    let err = s
        .dry_run(
            dry(
                "DELETE FROM t WHERE id = 2",
                DmlVerb::Delete,
                Some("DELETE FROM t WHERE id = 2\nRETURNING *"),
            ),
            &Collect::default(),
        )
        .await
        .unwrap_err();
    assert!(err.title.contains("deferred foreign key"), "{err:?}");
    // Rolled back all the same.
    assert!(!s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(3)]]
    );

    // A row nothing references still dry-runs.
    let out = s
        .dry_run(
            dry(
                "DELETE FROM t WHERE id = 3",
                DmlVerb::Delete,
                Some("DELETE FROM t WHERE id = 3\nRETURNING *"),
            ),
            &Collect::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(1));
}

/// After a dry run whose rollback could not be confirmed, nothing but a
/// ROLLBACK runs, and COMMIT is refused.
#[tokio::test]
async fn an_unresolved_dry_run_allows_only_a_rollback() {
    let (_d, mut s) = dry_run_table().await;
    run_sql(&mut s, "BEGIN").await.unwrap();
    run_sql(&mut s, "DELETE FROM t WHERE id = 1").await.unwrap();
    s.mark_dry_run_unresolved_for_test();

    let refused = |e: Box<DriverError>| assert!(e.title.contains("not rolled back"), "{e:?}");
    refused(s.commit().await.unwrap_err());
    refused(run_sql(&mut s, "COMMIT").await.unwrap_err());
    refused(run_sql(&mut s, "SELECT 1").await.unwrap_err());
    refused(run_sql(&mut s, "ROLLBACK TO x").await.unwrap_err());
    refused(
        s.dry_run(
            dry(
                "DELETE FROM t",
                DmlVerb::Delete,
                Some("DELETE FROM t\nRETURNING *"),
            ),
            &Collect::default(),
        )
        .await
        .unwrap_err(),
    );
    assert!(s.in_transaction().await.unwrap());

    run_sql(&mut s, "rollback;").await.unwrap();
    assert!(!s.in_transaction().await.unwrap());
    assert_eq!(
        ints(&mut s, "SELECT count(*) FROM t").await,
        vec![vec![CellValue::Int(3)]]
    );
    run_sql(&mut s, "SELECT 1").await.unwrap();
}
