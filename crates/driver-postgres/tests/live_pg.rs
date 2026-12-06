//! Live PostgreSQL contract tests (Phase 0 exit criteria E0.9).
//!
//! These run against a real server and are ignored by default:
//!     cargo test -p tuplenest-driver-postgres -- --ignored
//!
//! Connection comes from TUPLENEST_TEST_PG_* env vars, defaulting to the
//! local development server (current OS user, database `postgres`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tuplenest_driver_api::*;
use tuplenest_driver_postgres::PostgresDriver;

mod support;

fn test_config() -> ConnectionConfig {
    ConnectionConfig {
        driver_id: "postgres".into(),
        name: "local".into(),
        environment: Environment::Dev,
        read_only: false,
        host: std::env::var("TUPLENEST_TEST_PG_HOST").unwrap_or_else(|_| "localhost".into()),
        port: std::env::var("TUPLENEST_TEST_PG_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(5432),
        database: std::env::var("TUPLENEST_TEST_PG_DB").unwrap_or_else(|_| "postgres".into()),
        username: std::env::var("TUPLENEST_TEST_PG_USER")
            .or_else(|_| std::env::var("USER"))
            .unwrap_or_else(|_| "postgres".into()),
        secret_ref: None,
        tls_mode: TlsMode::Disabled,
        tls_ca_path: None,
        options: BTreeMap::new(),
        default_statement_timeout_ms: 0,
    }
}

fn req(sql: impl Into<String>) -> QueryRequest {
    QueryRequest {
        execution_id: ExecutionId::new(),
        sql: sql.into(),
        params: vec![],
        row_limit: 0,
    }
}

struct NullSink;

#[async_trait]
impl BatchSink for NullSink {
    async fn deliver(&self, _batch: RowBatch) -> Result<(), Box<DriverError>> {
        Ok(())
    }
}

#[derive(Default)]
struct CountingSink {
    batches: AtomicU64,
    rows: AtomicU64,
    max_batch_rows: AtomicU64,
    checksum: AtomicU64,
    sequences: Mutex<Vec<u64>>,
}

#[async_trait]
impl BatchSink for CountingSink {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        self.batches.fetch_add(1, Ordering::SeqCst);
        self.rows
            .fetch_add(batch.rows.len() as u64, Ordering::SeqCst);
        self.max_batch_rows
            .fetch_max(batch.rows.len() as u64, Ordering::SeqCst);
        for row in &batch.rows {
            if let CellValue::Int(v) = row[0] {
                self.checksum.fetch_add(v as u64, Ordering::SeqCst);
            }
        }
        self.sequences.lock().unwrap().push(batch.sequence);
        Ok(())
    }
}

/// Collects every cell so type rendering can be asserted on.
#[derive(Default)]
struct CollectSink {
    rows: Mutex<Vec<Vec<CellValue>>>,
}

#[async_trait]
impl BatchSink for CollectSink {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        self.rows.lock().unwrap().extend(batch.rows);
        Ok(())
    }
}

/// Run `sql` and return the first row's cells.
async fn first_row(sql: &str) -> Vec<CellValue> {
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    let sink = CollectSink::default();
    session.execute(req(sql), &sink).await.unwrap();
    let rows = sink.rows.lock().unwrap();
    rows.first().cloned().unwrap_or_default()
}

fn text_of(c: &CellValue) -> String {
    match c {
        CellValue::Text(s) => s.clone(),
        CellValue::Int(i) => i.to_string(),
        CellValue::Float(f) => f.to_string(),
        CellValue::Bool(b) => b.to_string(),
        CellValue::Json(j) => j.to_string(),
        CellValue::Null => "NULL".into(),
        CellValue::Bytes(b) => format!("\\x{}", hex::encode(b)),
        CellValue::Other(o) => o.rendered.clone(),
    }
}

/// json and jsonb cells are the text the server sent: exactly what `::text`
/// and psql show. (Audit TN-019: they used to be parsed and re-serialized,
/// which re-sorted keys, dropped duplicated keys and rounded big numbers.)
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn json_cells_are_exactly_the_text_the_server_sends() {
    let docs = [
        r#"{"bb": 1,  "a": [1, 2.50, null, true], "a": {"z": "é\nA", "y": 1e2}}"#,
        r#"{"b": {"dd": 1, "c": 2}, "aa": [], "": {}, "n": -0.0, "big": 12345678901234567890123}"#,
        r#"{"10": 1, "9": 2, "b": 3, "a": 4}"#,
        r#"{"n": 0.1000000000000000055511151231257827, "e": 1E400}"#,
        r#"[ ]"#,
        r#" "just a string with \"quotes\" and \\ " "#,
        "null",
        "42",
    ];
    for doc in docs {
        let sql_doc = doc.replace('\'', "''");
        for ty in ["json", "jsonb"] {
            let row = first_row(&format!(
                "SELECT '{sql_doc}'::{ty}, ('{sql_doc}'::{ty})::text"
            ))
            .await;
            let (CellValue::Json(cell), CellValue::Text(server_text)) = (&row[0], &row[1]) else {
                panic!("{ty} {doc}: expected a JSON cell and its text, got {row:?}");
            };
            // Only whitespace around the whole document is not carried.
            assert_eq!(cell.get(), server_text.trim(), "{ty} {doc}");
        }
    }
    // Spelled out, so the comparison above is not all there is.
    let row = first_row(&format!(
        "SELECT '{}'::json, '{}'::jsonb, NULL::jsonb, 'null'::jsonb",
        docs[0], docs[0]
    ))
    .await;
    // json: the document as written — both `a` keys, the spacing, `2.50`, `1e2`.
    assert_eq!(text_of(&row[0]), docs[0]);
    // jsonb: the server's own normal form.
    assert_eq!(
        text_of(&row[1]),
        r#"{"a": {"y": 100, "z": "é\nA"}, "bb": 1}"#
    );
    // SQL NULL and a JSON null are different cells.
    assert_eq!(row[2], CellValue::Null);
    assert!(matches!(&row[3], CellValue::Json(j) if j.get() == "null"));

    // No digit of a big number is lost, in either type.
    let big = first_row(
        "SELECT '{\"n\": 12345678901234567890123.000000000000000000001}'::json,
                '{\"n\": 12345678901234567890123.000000000000000000001}'::jsonb",
    )
    .await;
    for cell in &big {
        assert!(
            text_of(cell).contains("12345678901234567890123.000000000000000000001"),
            "{cell:?}"
        );
    }
}

// Regression: these types all rendered as "<unsupported in PoC>", which made
// real tables unreadable — 7 of 22 columns on the reporter's table.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn renders_timestamps_and_dates() {
    let cells = first_row(
        "select '2024-01-15 10:30:00'::timestamp,
                '2024-01-15 10:30:00+00'::timestamptz,
                '2024-01-15'::date,
                '10:30:00'::time",
    )
    .await;
    assert_eq!(text_of(&cells[0]), "2024-01-15 10:30:00");
    assert!(
        text_of(&cells[1]).starts_with("2024-01-15T10:30:00"),
        "{:?}",
        cells[1]
    );
    assert_eq!(text_of(&cells[2]), "2024-01-15");
    assert_eq!(text_of(&cells[3]), "10:30:00");
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn renders_user_defined_enums() {
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    session
        .execute(req("drop type if exists tn_test_mood cascade"), &NullSink)
        .await
        .unwrap();
    session
        .execute(
            req("create type tn_test_mood as enum ('happy','sad')"),
            &NullSink,
        )
        .await
        .unwrap();

    let cells = first_row("select 'happy'::tn_test_mood").await;
    assert_eq!(text_of(&cells[0]), "happy");

    let mut s2 = PostgresDriver.connect(test_config()).await.unwrap();
    s2.execute(req("drop type if exists tn_test_mood cascade"), &NullSink)
        .await
        .unwrap();
}

// Regression: rust_decimal is 96-bit (~28 digits) and silently failed on
// values Postgres stores happily, falling back to a hex dump. numeric is
// decoded from the wire format instead, which is exact at any precision.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn renders_numeric_without_losing_precision() {
    let cells = first_row(
        "select '123456789012345678901234567890.12345'::numeric,
                '125000.50'::numeric,
                '-42.001'::numeric,
                '0.00001234'::numeric,
                '0'::numeric,
                '12'::numeric,
                'NaN'::numeric",
    )
    .await;
    assert_eq!(text_of(&cells[0]), "123456789012345678901234567890.12345");
    assert_eq!(
        text_of(&cells[1]),
        "125000.50",
        "trailing zero must survive"
    );
    assert_eq!(text_of(&cells[2]), "-42.001");
    assert_eq!(
        text_of(&cells[3]),
        "0.00001234",
        "leading zeros after the point"
    );
    assert_eq!(text_of(&cells[4]), "0");
    assert_eq!(text_of(&cells[5]), "12");
    assert_eq!(text_of(&cells[6]), "NaN");
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn renders_arrays_and_network_types() {
    let cells = first_row(
        "select array[1,2,3]::int4[],
                array['a',null,'c']::text[],
                '192.168.1.1'::inet",
    )
    .await;
    assert_eq!(text_of(&cells[0]), "{1,2,3}");
    assert_eq!(text_of(&cells[1]), "{a,NULL,c}");
    assert_eq!(text_of(&cells[2]), "192.168.1.1");
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn renders_interval_money_and_xml_via_fallback() {
    let cells =
        first_row("select '1 day 2 hours'::interval, '<a>b</a>'::xml, '$1.50'::money").await;
    // Not "unsupported" — the fallback decodes the wire value.
    for c in &cells {
        let t = text_of(c);
        assert!(!t.contains("unsupported"), "got {t:?}");
    }
    assert_eq!(
        text_of(&cells[1]),
        "<a>b</a>",
        "xml is sent as text on the wire"
    );
}

/// `money` is shown as the exact decimal the server means, at the fractional
/// digits of the session's `lc_monetary` — the same value as `money::numeric`
/// — not as hex and not at an assumed two decimals.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn money_is_its_exact_value_at_the_servers_scale() {
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();

    // Whatever this server's locale is, the cell must agree with the server's
    // own numeric conversion of the same value, digit for digit.
    let sink = CollectSink::default();
    session
        .execute(
            req(
                "select '1234.56'::money, '-1234.56'::money, '0.05'::money, null::money, \
                 array['1.50'::money, null, '-2'::money], \
                 ('1234.56'::money)::numeric::text, ('-1234.56'::money)::numeric::text, \
                 ('0.05'::money)::numeric::text, null::text, \
                 (array['1.50'::money, null, '-2'::money])::numeric[]::text",
            ),
            &sink,
        )
        .await
        .unwrap();
    let row = sink.rows.lock().unwrap()[0].clone();
    for cell in [0, 1, 2, 4] {
        assert!(
            matches!(row[cell], CellValue::Text(_)),
            "money must be text, got {:?}",
            row[cell]
        );
        assert_eq!(text_of(&row[cell]), text_of(&row[cell + 5]));
    }
    assert!(matches!(row[3], CellValue::Null));

    // Under a locale with known digits, the literal values. `C` sets no
    // currency fraction, so PostgreSQL uses 2. Asked per result, so the SET
    // is seen at once.
    session
        .execute(req("set lc_monetary = 'C'"), &NullSink)
        .await
        .unwrap();
    let sink = CollectSink::default();
    session
        .execute(
            req(
                "select '1234.56'::money, '-1234.56'::money, '0.05'::money, '-7'::money, \
                 '-92233720368547758.08'::money, '92233720368547758.07'::money",
            ),
            &sink,
        )
        .await
        .unwrap();
    let row = sink.rows.lock().unwrap()[0].clone();
    let texts: Vec<String> = row.iter().map(text_of).collect();
    assert_eq!(
        texts,
        [
            "1234.56",
            "-1234.56",
            "0.05",
            "-7.00",
            "-92233720368547758.08",
            "92233720368547758.07"
        ]
    );
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn nulls_of_exotic_types_are_null_not_rendered() {
    let cells = first_row("select null::timestamp, null::numeric, null::inet, null::int4[]").await;
    for c in &cells {
        assert!(matches!(c, CellValue::Null), "expected Null, got {c:?}");
    }
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn staged_connection_test_reports_server_version() {
    let report = PostgresDriver.test(test_config()).await.unwrap();
    assert!(report.passed(), "stages: {:?}", report.stages);
    assert!(report.server_version.is_some());
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn streams_100k_rows_in_bounded_ordered_batches_without_corruption() {
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    let sink = CountingSink::default();
    let n: u64 = 100_000;
    let summary = session
        .execute(
            req(format!(
                "SELECT g::int8 AS id FROM generate_series(1, {n}) g"
            )),
            &sink,
        )
        .await
        .unwrap();

    assert_eq!(summary.status, ExecutionStatus::Success);
    assert_eq!(summary.rows_returned, n);
    assert_eq!(sink.rows.load(Ordering::SeqCst), n);
    assert!(
        sink.max_batch_rows.load(Ordering::SeqCst) <= 1_000,
        "batches must be bounded"
    );
    let seqs = sink.sequences.lock().unwrap();
    for (i, s) in seqs.iter().enumerate() {
        assert_eq!(*s, i as u64, "sequence numbers must be contiguous");
    }
    assert_eq!(
        sink.checksum.load(Ordering::SeqCst),
        n * (n + 1) / 2,
        "checksum mismatch — rows lost or duplicated"
    );
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn cancellation_terminates_server_side_query_quickly() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let handle = session.cancel_handle();

    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        handle.cancel().await
    });

    let started = Instant::now();
    let err = session
        .execute(req("SELECT pg_sleep(30)"), &NullSink)
        .await
        .expect_err("execution must fail with cancellation");

    canceller
        .await
        .unwrap()
        .expect("cancel request should succeed");
    assert_eq!(err.category, ErrorCategory::Cancelled, "got: {err:?}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn syntax_error_is_normalized_with_sqlstate_and_position() {
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    let err = session
        .execute(req("SELEC 1"), &NullSink)
        .await
        .unwrap_err();
    assert_eq!(err.category, ErrorCategory::Syntax);
    assert_eq!(err.native_code.as_deref(), Some("42601"));
    assert!(err.query_range.is_some());
}

/// The server's DETAIL and the constraint name must survive normalization.
///
/// Exists because they didn't: `normalize_error` kept only `message()`, so a
/// duplicate-key failure reached the UI as "Constraint violation" with no key,
/// no value, no constraint — and an unmapped SQLSTATE as the bare words
/// "Database error". A beta user reported exactly that. Only a live server
/// can prove this, because tokio-postgres's DbError cannot be constructed in
/// a unit test.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn constraint_violation_keeps_detail_and_constraint_name() {
    let mut s = PostgresDriver.connect(test_config()).await.unwrap();
    s.execute(
        req("DROP TABLE IF EXISTS public.tuplenest_errdet"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("CREATE TABLE public.tuplenest_errdet (id int8 PRIMARY KEY)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("INSERT INTO public.tuplenest_errdet VALUES (1)"),
        &NullSink,
    )
    .await
    .unwrap();
    let err = s
        .execute(
            req("INSERT INTO public.tuplenest_errdet VALUES (1)"),
            &NullSink,
        )
        .await
        .unwrap_err();

    assert_eq!(err.category, ErrorCategory::ConstraintViolation);
    assert_eq!(err.native_code.as_deref(), Some("23505"));
    let msg = err.original_message.as_deref().unwrap_or_default();
    assert!(
        msg.contains("Detail: Key (id)=(1) already exists."),
        "server DETAIL missing from: {msg}"
    );
    assert!(
        msg.contains("constraint \"tuplenest_errdet_pkey\""),
        "constraint name missing from: {msg}"
    );

    s.execute(req("DROP TABLE public.tuplenest_errdet"), &NullSink)
        .await
        .unwrap();
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn transactions_visible_only_after_commit() {
    let mut a = PostgresDriver.connect(test_config()).await.unwrap();
    a.execute(req("DROP TABLE IF EXISTS public.tuplenest_poc"), &NullSink)
        .await
        .unwrap();
    a.execute(
        req("CREATE TABLE public.tuplenest_poc (id int8 PRIMARY KEY)"),
        &NullSink,
    )
    .await
    .unwrap();

    a.begin(TransactionOptions::default()).await.unwrap();
    a.execute(
        req("INSERT INTO public.tuplenest_poc VALUES (1)"),
        &NullSink,
    )
    .await
    .unwrap();
    a.rollback().await.unwrap();

    a.begin(TransactionOptions::default()).await.unwrap();
    a.execute(
        req("INSERT INTO public.tuplenest_poc VALUES (2)"),
        &NullSink,
    )
    .await
    .unwrap();
    a.commit().await.unwrap();

    let sink = CountingSink::default();
    let summary = a
        .execute(
            req("SELECT id FROM public.tuplenest_poc ORDER BY id"),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(summary.rows_returned, 1, "rollback row must not be visible");
    assert_eq!(
        sink.checksum.load(Ordering::SeqCst),
        2,
        "only the committed row remains"
    );
    a.execute(req("DROP TABLE public.tuplenest_poc"), &NullSink)
        .await
        .unwrap();
}

// --- TLS live tests (E1.2) --------------------------------------------------
// Require a server with ssl=on and a certificate whose SAN covers `localhost`,
// signed by the CA at TUPLENEST_TEST_PG_SSL_CA (CI builds one; see ci.yml and
// CONTRIBUTING). Without that variable the tests that need TLS skip instead of
// failing — the default used to be a path on the maintainer's own machine.

fn ca_path() -> String {
    std::env::var("TUPLENEST_TEST_PG_SSL_CA").expect("TUPLENEST_TEST_PG_SSL_CA")
}

fn tls_server_provisioned() -> bool {
    let on = std::env::var("TUPLENEST_TEST_PG_SSL_CA").is_ok();
    if !on {
        eprintln!("skipping: set TUPLENEST_TEST_PG_SSL_CA to the CA of an ssl=on server to run");
    }
    on
}

fn tls_config(mode: TlsMode, ca: Option<String>) -> ConnectionConfig {
    let mut c = test_config();
    c.tls_mode = mode;
    c.tls_ca_path = ca;
    c
}

/// Grabs the first cell of the first row as rendered text.
struct FirstCellSink(Mutex<Option<String>>);

#[async_trait]
impl BatchSink for FirstCellSink {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        let mut slot = self.0.lock().unwrap();
        if slot.is_none() {
            if let Some(row) = batch.rows.first() {
                let rendered = match &row[0] {
                    CellValue::Bool(b) => b.to_string(),
                    CellValue::Text(t) => t.clone(),
                    other => format!("{other:?}"),
                };
                *slot = Some(rendered);
            }
        }
        Ok(())
    }
}

#[tokio::test]
#[ignore]
async fn live_tls_verify_full_with_ca_passes_and_encrypts() {
    if !tls_server_provisioned() {
        return;
    }
    let config = tls_config(TlsMode::VerifyFull, Some(ca_path()));
    let report = PostgresDriver
        .test_with_password(&config, None)
        .await
        .unwrap();
    assert!(
        report.passed(),
        "verify-full with CA should pass: {:?}",
        report.stages
    );

    // Prove the session channel is actually encrypted.
    let mut session = PostgresDriver.connect_concrete(config).await.unwrap();
    let sink = FirstCellSink(Mutex::new(None));
    session
        .execute(
            req("select ssl::text from pg_stat_ssl where pid = pg_backend_pid()"),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(sink.0.lock().unwrap().as_deref(), Some("true"));
}

#[tokio::test]
#[ignore]
async fn live_tls_verify_full_without_ca_fails_closed() {
    // Self-signed server cert is not in the system trust store: the
    // handshake must fail — never silently downgrade to plaintext.
    let config = tls_config(TlsMode::VerifyFull, None);
    let report = PostgresDriver
        .test_with_password(&config, None)
        .await
        .unwrap();
    assert!(!report.passed(), "must fail closed on untrusted cert");

    let err = PostgresDriver.connect_concrete(config).await.err();
    assert!(err.is_some(), "connect must also fail closed");
}

#[tokio::test]
#[ignore]
async fn live_tls_prefer_encrypts_without_verification() {
    if !tls_server_provisioned() {
        return;
    }
    let mut session = PostgresDriver
        .connect_concrete(tls_config(TlsMode::Prefer, None))
        .await
        .expect("prefer mode should connect to self-signed server");
    let sink = FirstCellSink(Mutex::new(None));
    session
        .execute(
            req("select ssl::text from pg_stat_ssl where pid = pg_backend_pid()"),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(sink.0.lock().unwrap().as_deref(), Some("true"));
}

// --- TLS downgrade / SSL-stripping tests (security review NET-01) -----------
// These need a PLAINTEXT server (ssl=off) — distinct from the ssl=on server the
// tests above use. Point them at one with TUPLENEST_TEST_PG_PLAINTEXT_PORT
// (default 5433). The whole reason these exist: before the ssl_mode fix, a
// verify-full connection to a no-TLS server SILENTLY SUCCEEDED in plaintext.
// After the fix, the verify modes must refuse it.

fn plaintext_config(mode: TlsMode) -> ConnectionConfig {
    let mut c = test_config();
    c.tls_mode = mode;
    c.tls_ca_path = None;
    c.port = std::env::var("TUPLENEST_TEST_PG_PLAINTEXT_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(5433);
    c
}

/// These four tests need a DEDICATED plaintext (ssl=off) server, separate from
/// the ssl=on server the other live tests use. They must only run where one is
/// actually provisioned — set TUPLENEST_TEST_PG_PLAINTEXT=1 to opt in. This is
/// deliberately a hard gate, not a "connect and skip if it fails": a refuse
/// test that passes because there is nothing to connect to is a false pass,
/// the exact can't-fail trap this suite exists to avoid. CI does not set up a
/// plaintext instance, so it skips all four rather than passing them for the
/// wrong reason. Verified locally against a real ssl=off cluster on :5433.
fn plaintext_server_provisioned() -> bool {
    let on = std::env::var("TUPLENEST_TEST_PG_PLAINTEXT").is_ok();
    if !on {
        eprintln!("skipping: set TUPLENEST_TEST_PG_PLAINTEXT=1 with an ssl=off server to run");
    }
    on
}

#[tokio::test]
#[ignore = "requires a plaintext (ssl=off) PostgreSQL server"]
async fn live_tls_verify_full_refuses_a_plaintext_server() {
    if !plaintext_server_provisioned() {
        return;
    }
    // The NET-01 regression. A server that does not offer TLS must NOT be
    // reached over plaintext when the user asked for verify-full.
    let config = plaintext_config(TlsMode::VerifyFull);
    let report = PostgresDriver
        .test_with_password(&config, None)
        .await
        .unwrap();
    assert!(
        !report.passed(),
        "verify-full must fail closed against a no-TLS server, not downgrade: {:?}",
        report.stages
    );
    assert!(
        PostgresDriver.connect_concrete(config).await.is_err(),
        "connect must also refuse plaintext under verify-full"
    );
}

#[tokio::test]
#[ignore = "requires a plaintext (ssl=off) PostgreSQL server"]
async fn live_tls_verify_ca_refuses_a_plaintext_server() {
    if !plaintext_server_provisioned() {
        return;
    }
    let config = plaintext_config(TlsMode::VerifyCa);
    let report = PostgresDriver
        .test_with_password(&config, None)
        .await
        .unwrap();
    assert!(
        !report.passed(),
        "verify-ca must fail closed against a no-TLS server: {:?}",
        report.stages
    );
    assert!(
        PostgresDriver.connect_concrete(config).await.is_err(),
        "connect must also refuse plaintext under verify-ca"
    );
}

#[tokio::test]
#[ignore = "requires a plaintext (ssl=off) PostgreSQL server"]
async fn live_tls_prefer_allows_a_plaintext_server() {
    if !plaintext_server_provisioned() {
        return;
    }
    // Prefer's documented behavior: try TLS, accept plaintext if unavailable.
    // This must still succeed after the fix — the fix only tightens verify-*.
    let report = PostgresDriver
        .test_with_password(&plaintext_config(TlsMode::Prefer), None)
        .await
        .unwrap();
    assert!(
        report.passed(),
        "prefer must still connect to a plaintext server: {:?}",
        report.stages
    );
}

#[tokio::test]
#[ignore = "requires a plaintext (ssl=off) PostgreSQL server"]
async fn live_tls_disabled_connects_to_a_plaintext_server() {
    if !plaintext_server_provisioned() {
        return;
    }
    let report = PostgresDriver
        .test_with_password(&plaintext_config(TlsMode::Disabled), None)
        .await
        .unwrap();
    assert!(
        report.passed(),
        "disabled must connect to a plaintext server: {:?}",
        report.stages
    );
}

#[tokio::test]
#[ignore]
async fn live_tls_cancel_works_over_tls() {
    if !tls_server_provisioned() {
        return;
    }
    let mut session = PostgresDriver
        .connect_concrete(tls_config(TlsMode::VerifyFull, Some(ca_path())))
        .await
        .unwrap();
    let handle = session.cancel_handle();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        handle.cancel().await.unwrap();
    });
    let started = Instant::now();
    let result = session.execute(req("select pg_sleep(30)"), &NullSink).await;
    canceller.await.unwrap();
    assert!(result.is_err(), "sleep must be cancelled");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "cancel must interrupt promptly over TLS"
    );
}

// --- Metadata live tests (E1.3) ----------------------------------------------

#[tokio::test]
#[ignore]
async fn live_metadata_schema_objects_columns_roundtrip() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    // Fixture: table with PK, nullable column, comment; and a view.
    //
    // Dropped first, and schema-qualified throughout. Unqualified DDL lands in
    // whatever schema the role's search_path names first — on a developer's own
    // database that is their application schema, not `public`, which is the
    // schema every assertion below asks about. And a run that panics never
    // reaches its cleanup, so without this the next run fails on "already
    // exists" and looks like a driver bug.
    session
        .execute(
            req("DROP VIEW IF EXISTS public.tuplenest_meta_v"),
            &NullSink,
        )
        .await
        .unwrap();
    session
        .execute(req("DROP TABLE IF EXISTS public.tuplenest_meta"), &NullSink)
        .await
        .unwrap();
    session
        .execute(
            req("CREATE TABLE public.tuplenest_meta (id bigint PRIMARY KEY, note text, qty int NOT NULL)"),
            &NullSink,
        )
        .await
        .unwrap();
    session
        .execute(
            req("COMMENT ON COLUMN public.tuplenest_meta.note IS 'free text'"),
            &NullSink,
        )
        .await
        .unwrap();
    session
        .execute(
            req("CREATE VIEW public.tuplenest_meta_v AS SELECT id FROM public.tuplenest_meta"),
            &NullSink,
        )
        .await
        .unwrap();

    // Schemas include public.
    let schemas = session
        .metadata(MetadataRequest::ListSchemas)
        .await
        .unwrap();
    let list: Vec<String> = serde_json::from_value(schemas.payload).unwrap();
    assert!(list.contains(&"public".to_string()));

    // Objects include our table and view with correct kinds.
    let objects = session
        .metadata(MetadataRequest::ListObjects {
            schema: "public".into(),
        })
        .await
        .unwrap();
    let objs = objects.payload.as_array().unwrap().clone();
    let find = |n: &str| {
        objs.iter()
            .find(|o| o["name"] == n)
            .unwrap_or_else(|| panic!("{n} missing"))
            .clone()
    };
    assert_eq!(find("tuplenest_meta")["kind"], "table");
    assert_eq!(find("tuplenest_meta_v")["kind"], "view");

    // Columns: types, nullability, PK, comment.
    let desc = session
        .metadata(MetadataRequest::DescribeObject {
            schema: "public".into(),
            name: "tuplenest_meta".into(),
        })
        .await
        .unwrap();
    let cols = desc.payload["columns"].as_array().unwrap().clone();
    assert_eq!(cols.len(), 3);
    assert_eq!(cols[0]["name"], "id");
    assert_eq!(cols[0]["dbType"], "bigint");
    assert_eq!(cols[0]["primaryKey"], true);
    assert_eq!(cols[0]["nullable"], false);
    assert_eq!(cols[1]["name"], "note");
    assert_eq!(cols[1]["nullable"], true);
    assert_eq!(cols[1]["comment"], "free text");
    assert_eq!(cols[2]["name"], "qty");
    assert_eq!(cols[2]["nullable"], false);

    // Unknown relation is a clean error, not a panic.
    assert!(session
        .metadata(MetadataRequest::DescribeObject {
            schema: "public".into(),
            name: "no_such_relation".into(),
        })
        .await
        .is_err());

    session
        .execute(req("DROP VIEW public.tuplenest_meta_v"), &NullSink)
        .await
        .unwrap();
    session
        .execute(req("DROP TABLE public.tuplenest_meta"), &NullSink)
        .await
        .unwrap();
}

// --- Data dictionary (0.2.2) --------------------------------------------------

/// Its own schema, dropped first (a panicking run never reaches its cleanup)
/// and at the end.
const DICT_FIXTURE: &[&str] = &[
    "DROP SCHEMA IF EXISTS tuplenest_dict CASCADE",
    "CREATE SCHEMA tuplenest_dict",
    "CREATE TABLE tuplenest_dict.\"Users\" (
        id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
        email text NOT NULL UNIQUE,
        note text DEFAULT 'it''s <b>&</b> | `x`',
        score int CHECK (score >= 0),
        twice int GENERATED ALWAYS AS (score * 2) STORED
    )",
    "COMMENT ON TABLE tuplenest_dict.\"Users\" IS 'People <script>alert(1)</script>'",
    "COMMENT ON COLUMN tuplenest_dict.\"Users\".email IS 'login | contact'",
    "CREATE TABLE tuplenest_dict.orders (
        id serial PRIMARY KEY,
        user_id bigint REFERENCES tuplenest_dict.\"Users\" (id) ON DELETE CASCADE,
        status text NOT NULL CONSTRAINT status_ok CHECK (status IN ('new', 'done'))
    )",
    "CREATE INDEX orders_status ON tuplenest_dict.orders (status)",
    "CREATE TABLE tuplenest_dict.events (id int, at date, PRIMARY KEY (id, at)) PARTITION BY RANGE (at)",
    "CREATE TABLE tuplenest_dict.events_2026 PARTITION OF tuplenest_dict.events
        FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')",
    "CREATE TABLE tuplenest_dict.events_2027 PARTITION OF tuplenest_dict.events
        FOR VALUES FROM ('2027-01-01') TO ('2028-01-01')",
    // A key to a partitioned table: the catalog also holds one row per
    // referenced partition, which must not show as more keys.
    "CREATE TABLE tuplenest_dict.event_refs (
        event_id int, at date,
        FOREIGN KEY (event_id, at) REFERENCES tuplenest_dict.events (id, at)
    )",
    "CREATE VIEW tuplenest_dict.v_users AS SELECT id, email FROM tuplenest_dict.\"Users\"",
    "INSERT INTO tuplenest_dict.orders (status) VALUES ('new'), ('done'), ('new')",
    "INSERT INTO tuplenest_dict.events VALUES (1, '2026-05-01'), (2, '2027-05-01')",
    "ANALYZE tuplenest_dict.orders",
    "ANALYZE tuplenest_dict.events",
];

async fn check_dictionary(session: &tuplenest_driver_postgres::PostgresSession) {
    let names: Vec<String> = [
        "Users",
        "orders",
        "events",
        "event_refs",
        "v_users",
        "events_2026",
        "gone",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let t = session
        .dictionary_tables("tuplenest_dict", &names)
        .await
        .unwrap();
    // In the order asked; a name that does not exist is left out. (A
    // partition is described if asked for by name; the app never asks.)
    let got: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        got,
        [
            "Users",
            "orders",
            "events",
            "event_refs",
            "v_users",
            "events_2026"
        ]
    );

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
            ("id", "bigint", false, Some("GENERATED ALWAYS AS IDENTITY")),
            ("email", "text", false, None),
            ("note", "text", true, Some("'it''s <b>&</b> | `x`'::text")),
            ("score", "integer", true, None),
            (
                "twice",
                "integer",
                true,
                Some("GENERATED ALWAYS AS ((score * 2)) STORED")
            ),
        ]
    );
    assert_eq!(users.columns[1].comment.as_deref(), Some("login | contact"));
    assert_eq!(users.primary_key.as_ref().unwrap().columns, ["id"]);
    assert_eq!(
        users.primary_key.as_ref().unwrap().name.as_deref(),
        Some("Users_pkey")
    );
    assert_eq!(users.uniques.len(), 1);
    assert_eq!(users.uniques[0].columns, ["email"]);
    // Only the CHECK: on 18 the NOT NULL of `email` is a constraint row too,
    // and is already said by the column's Nullable.
    assert_eq!(users.checks.len(), 1);
    assert_eq!(users.checks[0].definition, "CHECK ((score >= 0))");
    assert_eq!(users.indexes.len(), 2);
    // Never analyzed: unknown on 14 and later, 0 on 13.
    assert!(
        matches!(users.rows_estimate, None | Some(0)),
        "{:?}",
        users.rows_estimate
    );
    assert!(users.total_bytes.unwrap() > 0);

    let orders = &t[1];
    assert!(orders.columns[0]
        .default
        .as_deref()
        .unwrap()
        .starts_with("nextval("));
    assert_eq!(orders.foreign_keys.len(), 1);
    let fk = &orders.foreign_keys[0];
    assert_eq!(fk.columns, ["user_id"]);
    assert_eq!(
        (fk.ref_schema.as_str(), fk.ref_table.as_str()),
        ("tuplenest_dict", "Users")
    );
    assert_eq!(fk.ref_columns, ["id"]);
    assert!(
        fk.definition.contains("ON DELETE CASCADE"),
        "{}",
        fk.definition
    );
    assert_eq!(orders.checks[0].name.as_deref(), Some("status_ok"));
    assert!(orders.indexes.iter().any(|i| i.name == "orders_status"
        && i.definition
            .contains("CREATE INDEX orders_status ON tuplenest_dict.orders")));
    assert_eq!(orders.rows_estimate, Some(3));

    let events = &t[2];
    // A partitioned table's estimate and size are its partitions'.
    assert_eq!(events.rows_estimate, Some(2));
    assert!(events.total_bytes.unwrap() > 0);
    assert_eq!(events.primary_key.as_ref().unwrap().columns, ["id", "at"]);

    let refs = &t[3];
    assert_eq!(refs.foreign_keys.len(), 1, "{:?}", refs.foreign_keys);
    assert_eq!(refs.foreign_keys[0].ref_table, "events");
    assert_eq!(refs.foreign_keys[0].ref_columns, ["id", "at"]);

    let view = &t[4];
    assert_eq!(view.columns.len(), 2);
    assert_eq!(view.rows_estimate, None);
    assert_eq!(view.total_bytes, None);
    assert!(view.primary_key.is_none() && view.indexes.is_empty());
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn live_dictionary_reads_structure_on_read_write_and_read_only_sessions() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    for sql in DICT_FIXTURE {
        session.execute(req(*sql), &NullSink).await.unwrap();
    }
    check_dictionary(&session).await;

    // The same reads on a read-only profile's session.
    let mut ro = test_config();
    ro.read_only = true;
    let ro_session = PostgresDriver.connect_concrete(ro).await.unwrap();
    check_dictionary(&ro_session).await;
    drop(ro_session);

    // Bounded: a page larger than the cap is refused before any query.
    let many: Vec<String> = (0..=DICTIONARY_PAGE_MAX).map(|i| format!("t{i}")).collect();
    assert!(session
        .dictionary_tables("tuplenest_dict", &many)
        .await
        .is_err());

    session
        .execute(req("DROP SCHEMA tuplenest_dict CASCADE"), &NullSink)
        .await
        .unwrap();
}

// --- Fault injection (E1.1) ---------------------------------------------------

#[tokio::test]
#[ignore]
async fn killed_backend_yields_network_error_and_broken_session() {
    let mut victim = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let mut killer = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    // Learn the victim's backend pid.
    let sink = FirstCellSink(Mutex::new(None));
    victim
        .execute(req("select pg_backend_pid()::text"), &sink)
        .await
        .unwrap();
    let pid = sink.0.lock().unwrap().clone().unwrap();

    // Kill it server-side from the second session.
    killer
        .execute(
            req(format!("select pg_terminate_backend({pid})")),
            &NullSink,
        )
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;

    // The victim's next statement must fail with a normalized network-class
    // error — never hang, never silently reconnect and re-run.
    let err = victim
        .execute(req("select 1"), &NullSink)
        .await
        .expect_err("statement on killed backend must fail");
    assert!(
        matches!(
            err.category,
            ErrorCategory::Network | ErrorCategory::DriverFailure
        ),
        "expected network-class category, got {:?}: {err}",
        err.category
    );

    // And the session stays broken on subsequent use.
    assert!(victim.execute(req("select 2"), &NullSink).await.is_err());
}

/// An idle session whose backend is terminated says so by itself — no
/// statement has to fail first — and a session dropped on purpose does not.
#[tokio::test]
#[ignore]
async fn terminated_idle_backend_fires_the_close_watch_without_a_statement() {
    let mut victim = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let killer = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let watch = victim.take_close_watch().expect("first take");
    assert!(victim.take_close_watch().is_none(), "taken once");

    // An open transaction: what the server rolls back when it kills us.
    victim.begin(TransactionOptions::default()).await.unwrap();
    let sink = FirstCellSink(Mutex::new(None));
    victim
        .execute(req("select pg_backend_pid()::text"), &sink)
        .await
        .unwrap();
    let pid: i32 = sink.0.lock().unwrap().clone().unwrap().parse().unwrap();

    let started = backend_started(&killer, pid).await;
    // The same pid with another session's start time is not this session:
    // nothing is done to it.
    assert_eq!(
        killer.admin_backend(pid, started - 1, true).await.unwrap(),
        None
    );
    assert_eq!(
        killer.admin_backend(pid, started, true).await.unwrap(),
        Some(true)
    );

    // Nothing is sent on the victim; the watch alone must notice.
    let lost = tokio::time::timeout(Duration::from_secs(5), watch.wait())
        .await
        .expect("the watch fires promptly")
        .expect("a terminate is a lost connection, not a clean close");
    assert_eq!(lost.sqlstate.as_deref(), Some("57P01"), "{lost:?}");
    assert!(lost.message.contains("ended this session"), "{lost:?}");

    // The server really did roll it back: the backend is gone.
    let still_there = killer.admin_backend(pid, started, false).await.unwrap();
    assert_eq!(still_there, None, "pid {pid} should no longer exist");

    // An intentional close: dropping the session ends the connection cleanly.
    let mut other = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let watch = other.take_close_watch().unwrap();
    drop(other);
    let end = tokio::time::timeout(Duration::from_secs(5), watch.wait())
        .await
        .expect("the watch resolves on drop");
    assert_eq!(end, None, "a dropped session is not a lost one");
}

// --- Monitoring (Phase 6) ---------------------------------------------------

#[tokio::test]
#[ignore]
async fn live_server_activity_reports_sessions_and_db_stats() {
    let session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    // Open a second connection so there is at least one other session.
    let _other = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    let resp = session
        .metadata(MetadataRequest::ServerActivity)
        .await
        .unwrap();
    let p = resp.payload;
    assert!(p["sessions"].is_array(), "sessions array present");
    assert!(p["locks"].is_array(), "locks array present");
    // db stats populated
    assert!(p["db"]["backends"].as_i64().unwrap() >= 1);
    assert!(!p["db"]["size"].as_str().unwrap().is_empty());
}

#[tokio::test]
#[ignore]
async fn live_terminate_backend_kills_target_session() {
    let admin = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let mut victim = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    let sink = FirstCellSink(Mutex::new(None));
    victim
        .execute(req("select pg_backend_pid()::text"), &sink)
        .await
        .unwrap();
    let pid: i32 = sink.0.lock().unwrap().clone().unwrap().parse().unwrap();

    let started = backend_started(&admin, pid).await;
    let ok = admin.admin_backend(pid, started, true).await.unwrap();
    assert_eq!(ok, Some(true), "pg_terminate_backend returned true");
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Victim's next statement fails — its backend is gone.
    assert!(victim.execute(req("select 1"), &NullSink).await.is_err());
}

#[tokio::test]
#[ignore]
async fn live_relationships_lists_foreign_keys() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    // Dropped first: a panicking run leaves these behind, and the child holds
    // the foreign key so it has to go first.
    session
        .execute(req("DROP TABLE IF EXISTS public.tn_child"), &NullSink)
        .await
        .unwrap();
    session
        .execute(req("DROP TABLE IF EXISTS public.tn_parent"), &NullSink)
        .await
        .unwrap();
    session
        .execute(
            req("CREATE TABLE public.tn_parent (id int primary key)"),
            &NullSink,
        )
        .await
        .unwrap();
    session
        .execute(
            req("CREATE TABLE public.tn_child (id int primary key, parent_id int references public.tn_parent(id))"),
            &NullSink,
        )
        .await
        .unwrap();

    let resp = session
        .metadata(MetadataRequest::Relationships {
            schema: "public".into(),
        })
        .await
        .unwrap();
    let fks = resp.payload.as_array().unwrap().clone();
    let hit = fks
        .iter()
        .find(|f| f["from"] == "tn_child" && f["to"] == "tn_parent");
    assert!(hit.is_some(), "child→parent FK present: {fks:?}");

    session
        .execute(req("DROP TABLE public.tn_child"), &NullSink)
        .await
        .unwrap();
    session
        .execute(req("DROP TABLE public.tn_parent"), &NullSink)
        .await
        .unwrap();
}

// --- Query parameters (Phase 3) ---------------------------------------------

fn req_params(sql: impl Into<String>, params: Vec<ParamValue>) -> QueryRequest {
    QueryRequest {
        execution_id: ExecutionId::new(),
        sql: sql.into(),
        params,
        row_limit: 0,
    }
}

#[tokio::test]
#[ignore]
async fn live_typed_parameters_bind_correctly() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    // Real-world shape: params matched against typed columns (the common
    // `where col = $n` case). Postgres infers each param type from context.
    session
        .execute(req("DROP TABLE IF EXISTS public.tn_param"), &NullSink)
        .await
        .unwrap();
    session
        .execute(
            req(
                "CREATE TABLE public.tn_param (id int4 primary key, name text, active bool, score float4)",
            ),
            &NullSink,
        )
        .await
        .unwrap();
    session
        .execute(
            req_params(
                "INSERT INTO public.tn_param VALUES ($1, $2, $3, $4)",
                vec![
                    ParamValue::Int(7), // i64 → adapts to int4 column
                    ParamValue::Text("alice".into()),
                    ParamValue::Bool(true),
                    ParamValue::Float(9.5),
                ],
            ),
            &NullSink,
        )
        .await
        .unwrap();

    // Read it back filtering by an int4 column with an i64 param.
    let sink = FirstCellSink(Mutex::new(None));
    session
        .execute(
            req_params(
                "SELECT name FROM public.tn_param WHERE id = $1 AND active = $2",
                vec![ParamValue::Int(7), ParamValue::Bool(true)],
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(sink.0.lock().unwrap().as_deref(), Some("alice"));

    // Null parameter: rows where name = $1 with $1 null returns nothing.
    #[derive(Default)]
    struct Counter(std::sync::atomic::AtomicU64);
    #[async_trait]
    impl BatchSink for Counter {
        async fn deliver(&self, b: RowBatch) -> Result<(), Box<DriverError>> {
            self.0.fetch_add(b.rows.len() as u64, Ordering::SeqCst);
            Ok(())
        }
    }
    let counter = Counter::default();
    session
        .execute(
            req_params(
                "SELECT * FROM public.tn_param WHERE name = $1",
                vec![ParamValue::Null],
            ),
            &counter,
        )
        .await
        .unwrap();
    assert_eq!(
        counter.0.load(Ordering::SeqCst),
        0,
        "= null matches nothing"
    );

    session
        .execute(req("DROP TABLE public.tn_param"), &NullSink)
        .await
        .unwrap();
}

// --- read-only sessions -----------------------------------------------------

/// A read-only profile must be enforced by the *server*, not by us guessing
/// which statements write. This is the test that the flag is not decorative:
/// before it, `read_only` was collected from the profile, carried all the way
/// into `ConnectionConfig`, and then hard-coded to `false` on the way to the
/// session — so the whole feature was a no-op.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_session_refuses_writes_at_the_server() {
    let mut cfg = test_config();
    cfg.read_only = true;
    let mut s = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");

    // Reads still work — read-only must not mean useless.
    s.execute(req("SELECT 1"), &NullSink)
        .await
        .expect("a read-only session must still read");

    let err = s
        .execute(req("CREATE TEMP TABLE tn_ro_probe (id int)"), &NullSink)
        .await
        .expect_err("a write must be refused on a read-only session");

    // 25006 read_only_sql_transaction. The message comes from PostgreSQL,
    // which is the point: no statement can talk its way past it.
    let msg = format!("{err:?}").to_lowercase();
    assert!(
        msg.contains("read-only") || msg.contains("read only"),
        "expected a read-only refusal from the server, got: {msg}"
    );
}

/// TN-032. A COMMIT of a failed transaction is sent before the read-only
/// checks, so it must carry nothing else: it used to go out through the
/// simple protocol, which ran `BEGIN READ WRITE; DELETE …` after it.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_session_cannot_write_behind_the_commit_of_a_failed_transaction() {
    let mut rw = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS tn032",
        "CREATE TABLE tn032 (id int)",
        "INSERT INTO tn032 VALUES (1)",
    ] {
        rw.execute(req(sql), &NullSink).await.unwrap();
    }
    let mut cfg = test_config();
    cfg.read_only = true;
    let mut s = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");
    for smuggled in [
        "COMMIT; BEGIN READ WRITE; DELETE FROM tn032; COMMIT",
        "END; DELETE FROM tn032",
    ] {
        s.execute(req("BEGIN"), &NullSink).await.unwrap();
        s.execute(req("SELECT 1/0"), &NullSink).await.unwrap_err();
        s.execute(req(smuggled), &NullSink)
            .await
            .expect_err("more than one statement behind a failed COMMIT");
        s.execute(req("ROLLBACK"), &NullSink).await.ok();
        let sink = CollectSink::default();
        rw.execute(req("SELECT count(*) FROM tn032"), &sink)
            .await
            .unwrap();
        assert_eq!(text_of(&sink.rows.lock().unwrap()[0][0]), "1", "{smuggled}");
    }
    rw.execute(req("DROP TABLE tn032"), &NullSink)
        .await
        .unwrap();
}

/// The connect-time `READ ONLY` is only a session default, and one statement
/// can change it. Each of these used to turn a read-only profile writable;
/// the write after it must still be refused.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_session_cannot_be_switched_back_to_read_write() {
    for flip in [
        "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
        "SET default_transaction_read_only = off",
        "RESET ALL",
        "SELECT set_config('default_transaction_read_only', 'off', false)",
        "BEGIN READ WRITE",
        "START TRANSACTION ISOLATION LEVEL READ COMMITTED, READ WRITE",
    ] {
        let mut cfg = test_config();
        cfg.read_only = true;
        let mut s = PostgresDriver
            .connect_concrete_with_password(cfg, None)
            .await
            .expect("connect");
        // The flip itself may be refused or may run; either way the write
        // that follows must not.
        let _ = s.execute(req(flip), &NullSink).await;
        let write = s
            .execute(req("CREATE TEMP TABLE tn_ro_flip (id int)"), &NullSink)
            .await;
        assert!(
            write.is_err(),
            "write succeeded after `{flip}` on a read-only session"
        );
        // And an open transaction can always be closed again.
        s.execute(req("ROLLBACK"), &NullSink)
            .await
            .unwrap_or_else(|e| panic!("ROLLBACK refused after `{flip}`: {e:?}"));
        s.execute(req("SELECT 1"), &NullSink)
            .await
            .unwrap_or_else(|e| panic!("reads broken after `{flip}`: {e:?}"));
    }
}

/// Batches are cut by bytes as well as rows, bytea/json cells over 1 MB are
/// not decoded, and a sink that is full stops being fed — while the summary
/// still counts every row. 600 rows of 1 MB bytea used to be decoded into one
/// batch (882 MB peak) before the store's 256 MB budget could apply.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn large_cells_are_bounded_before_they_are_decoded() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");

    let sink = CountingSink::default();
    s.execute(
        req("SELECT decode(repeat('ab', 1000000), 'hex') FROM generate_series(1, 40)"),
        &sink,
    )
    .await
    .unwrap();
    assert_eq!(sink.rows.load(Ordering::SeqCst), 40);
    assert!(
        sink.max_batch_rows.load(Ordering::SeqCst) <= 5,
        "a 4 MB batch holds at most 4 rows of 1 MB, got {}",
        sink.max_batch_rows.load(Ordering::SeqCst)
    );

    let cell = FirstCellSink(Mutex::new(None));
    s.execute(req("SELECT decode(repeat('ab', 2000000), 'hex')"), &cell)
        .await
        .unwrap();
    let shown = cell.0.lock().unwrap().clone().unwrap_or_default();
    assert!(
        shown.contains("too large to show"),
        "a 2 MB bytea must not be decoded: {shown:.80}"
    );

    // Each cut cell, or cell shown as a placeholder, is counted, so nothing downstream takes the
    // display text for the data; whole cells are not.
    let out = s
        .execute(
            req("SELECT repeat('x', 2000000) AS t, decode(repeat('ab', 2000000), 'hex') AS b, 'ok' AS small"),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!(out.cells_truncated, 2);
    let out = s.execute(req("SELECT 'ok'"), &NullSink).await.unwrap();
    assert_eq!(out.cells_truncated, 0);

    struct FullAfterOne(AtomicU64);
    #[async_trait]
    impl BatchSink for FullAfterOne {
        async fn deliver(&self, b: RowBatch) -> Result<(), Box<DriverError>> {
            self.0.fetch_add(b.rows.len() as u64, Ordering::SeqCst);
            Ok(())
        }
        fn wants_rows(&self) -> bool {
            self.0.load(Ordering::SeqCst) == 0
        }
    }
    let full = FullAfterOne(AtomicU64::new(0));
    let summary = s
        .execute(req("SELECT g FROM generate_series(1, 5000) g"), &full)
        .await
        .unwrap();
    assert_eq!(summary.rows_returned, 5000, "every row is still counted");
    assert!(
        full.0.load(Ordering::SeqCst) < 5000,
        "a full sink must stop being fed"
    );
}

/// Row edits bind every value as text and cast it (`$n::text::uuid`), the shape
/// `buildUpdate` emits. Binary-bound text was refused for uuid, timestamptz and
/// numeric ("error serializing parameter"), which made editing most real tables
/// impossible; this is the shape that must work, NULLs and big integers included.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn row_edits_bind_as_text_and_cast_for_every_common_type() {
    use tuplenest_driver_api::ParamValue::{Null, Text};
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(
        req("CREATE TEMP TABLE tn_edit (id uuid PRIMARY KEY, ts timestamptz, n numeric(12,2), t text, b int8)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("INSERT INTO tn_edit VALUES ('6f1c3e1e-1c1a-4b9b-9a43-6b0c6d5b9f10', now(), 1.50, NULL, 9007199254740993)"),
        &NullSink,
    )
    .await
    .unwrap();
    let mut r = req(
        "UPDATE tn_edit SET ts = $1::text::timestamptz, n = $2::text::numeric(12,2), b = $3::text::int8 \
         WHERE id = $4::text::uuid AND t IS NOT DISTINCT FROM $5::text::text AND b IS NOT DISTINCT FROM $6::text::int8",
    );
    r.params = vec![
        Text("2026-02-02T00:00:00Z".into()),
        Text("12.30".into()),
        Text("9007199254740995".into()),
        Text("6f1c3e1e-1c1a-4b9b-9a43-6b0c6d5b9f10".into()),
        Null,
        Text("9007199254740993".into()),
    ];
    let done = s
        .execute(r, &NullSink)
        .await
        .expect("cast-bound row edit must serialize");
    assert_eq!(done.rows_affected, Some(1));
    let sink = FirstCellSink(Mutex::new(None));
    s.execute(req("SELECT b::text FROM tn_edit"), &sink)
        .await
        .unwrap();
    assert_eq!(
        sink.0.lock().unwrap().as_deref(),
        Some("9007199254740995"),
        "bigint must be exact"
    );
}

/// A COMMIT that fails at a deferred constraint rolls the transaction back.
/// The driver used to have cleared its flag *and* left the UI believing the
/// transaction was open; afterwards it must agree with the server, and a new
/// transaction must work.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_failed_commit_leaves_the_driver_agreeing_with_the_server() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(
        req("CREATE TEMP TABLE IF NOT EXISTS tn_parent (id int PRIMARY KEY)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("CREATE TEMP TABLE IF NOT EXISTS tn_child (p int REFERENCES tn_parent DEFERRABLE INITIALLY DEFERRED)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.begin(TransactionOptions::default()).await.unwrap();
    s.execute(req("INSERT INTO tn_child VALUES (42)"), &NullSink)
        .await
        .unwrap();
    assert!(
        s.commit().await.is_err(),
        "the deferred FK must fail at COMMIT"
    );
    assert!(
        !s.server_in_transaction().await.unwrap(),
        "the server rolled it back"
    );
    // Not wedged: a fresh transaction opens and commits.
    s.begin(TransactionOptions::default())
        .await
        .expect("begin after a failed commit");
    s.commit().await.expect("commit after a failed commit");
}

/// The driver's transaction flag only knows about `begin()`. Commit must end
/// a transaction the user opened by typing BEGIN, and `begin()` must work
/// again after the user ended its transaction by typing COMMIT.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn transaction_commands_follow_the_server_not_the_flag() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.commit().await.expect("Commit must end a typed BEGIN");
    assert!(!s.server_in_transaction().await.unwrap());

    s.begin(TransactionOptions::default()).await.unwrap();
    s.execute(req("COMMIT"), &NullSink).await.unwrap();
    s.begin(TransactionOptions::default())
        .await
        .expect("begin after a typed COMMIT must not say 'already open'");
    s.rollback().await.unwrap();
    assert!(
        s.commit().await.is_err(),
        "with nothing open, Commit still says so"
    );
}

/// A bigint past 2^53 travels from the WebView as text and must bind to the
/// int8 column exactly, so a WHERE on it matches the right row and only it.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn bigint_keys_past_2_pow_53_bind_exactly_as_text() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    // Divides by zero unless the bound key is exactly 2^53 + 1.
    let mut r = req("SELECT 1 / (CASE WHEN 9007199254740993::int8 = $1 THEN 1 ELSE 0 END)");
    r.params = vec![tuplenest_driver_api::ParamValue::Text(
        "9007199254740993".into(),
    )];
    s.execute(r, &NullSink)
        .await
        .expect("text 9007199254740993 must bind to int8 exactly");
    let mut r = req("SELECT 1 WHERE 1::int2 = $1");
    r.params = vec![tuplenest_driver_api::ParamValue::Int(65_537)];
    assert!(
        s.execute(r, &NullSink).await.is_err(),
        "65537 must not bind to smallint as 1"
    );
}

/// A `BEGIN` typed in the editor goes through `execute`, which the driver's
/// own transaction flag never sees. The import and row edits ask the server
/// instead; this is what they ask.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn server_in_transaction_sees_a_typed_begin() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    assert!(
        !s.server_in_transaction().await.unwrap(),
        "no transaction yet"
    );
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    assert!(
        s.server_in_transaction().await.unwrap(),
        "typed BEGIN must count"
    );
    // An aborted transaction is still open until it is rolled back.
    let _ = s.execute(req("SELECT 1/0"), &NullSink).await;
    assert!(
        s.server_in_transaction().await.unwrap(),
        "aborted transaction is still open"
    );
    s.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    assert!(
        !s.server_in_transaction().await.unwrap(),
        "closed after ROLLBACK"
    );
}

/// `DO` and `CALL` can COMMIT inside, and the next transaction takes the
/// default the block just set — one statement that flips the mode *and*
/// writes. Both must be refused on a read-only profile.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_session_refuses_do_and_call() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(
        req("CREATE TABLE IF NOT EXISTS tn_ro_do (x int)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(req("TRUNCATE tn_ro_do"), &NullSink)
        .await
        .unwrap();
    s.execute(req("INSERT INTO tn_ro_do VALUES (1)"), &NullSink)
        .await
        .unwrap();
    s.execute(
        req("CREATE OR REPLACE PROCEDURE tn_ro_wipe() LANGUAGE plpgsql AS $$ BEGIN \
             SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE; COMMIT; DELETE FROM tn_ro_do; END $$"),
        &NullSink,
    )
    .await
    .unwrap();

    let mut cfg = test_config();
    cfg.read_only = true;
    let mut ro = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");
    for sql in [
        "DO $$ BEGIN SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE; COMMIT; DELETE FROM tn_ro_do; END $$",
        "/* hidden */ do $$ BEGIN DELETE FROM tn_ro_do; END $$",
        "CALL tn_ro_wipe()",
        // PostgreSQL nests block comments; the check must skip them as it does.
        "/* a /* b */ c */ DO $$ BEGIN SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE; COMMIT; DELETE FROM tn_ro_do; END $$",
        "/* a /* b */ c */ CALL tn_ro_wipe()",
    ] {
        assert!(ro.execute(req(sql), &NullSink).await.is_err(), "`{sql}` ran on a read-only session");
    }
    drop(ro);

    let left = CountingSink::default();
    s.execute(req("SELECT x FROM tn_ro_do"), &left)
        .await
        .unwrap();
    assert_eq!(
        left.rows.load(Ordering::SeqCst),
        1,
        "the row must still be there"
    );
    s.execute(req("DROP PROCEDURE tn_ro_wipe()"), &NullSink)
        .await
        .ok();
    s.execute(req("DROP TABLE tn_ro_do"), &NullSink).await.ok();
}

/// The per-statement check must not break what a read-only session may do:
/// SET TRANSACTION as the first statement of a transaction, and the first
/// statement after the session default was flipped back.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_check_does_not_refuse_legitimate_reads() {
    let mut cfg = test_config();
    cfg.read_only = true;
    let mut ro = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");
    ro.execute(req("BEGIN"), &NullSink).await.unwrap();
    ro.execute(
        req("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE"),
        &NullSink,
    )
    .await
    .expect("SET TRANSACTION must be allowed as the first statement");
    ro.execute(req("SELECT 1"), &NullSink).await.unwrap();
    ro.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    let _ = ro
        .execute(req("SET default_transaction_read_only = off"), &NullSink)
        .await;
    ro.execute(req("SELECT 1"), &NullSink)
        .await
        .expect("a read outside any transaction must not be refused after a flip");
}

/// The same connection without the flag must be unaffected — otherwise the
/// test above would pass for the wrong reason.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_normal_session_still_writes() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(req("CREATE TEMP TABLE tn_rw_probe (id int)"), &NullSink)
        .await
        .expect("a normal session must still write");
}

/// A generated column must be reported as such, so the grid can refuse to
/// offer it for editing. Without the flag the app builds an UPDATE PostgreSQL
/// always rejects, and the user sees a raw database error for a cell the app
/// told them was writable.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn describe_object_flags_generated_and_identity_columns() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    session
        .execute(req("DROP TABLE IF EXISTS public.tn_gen"), &NullSink)
        .await
        .unwrap();
    session
        .execute(
            req("CREATE TABLE public.tn_gen (
                   id   bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
                   qty  int,
                   unit int,
                   total int GENERATED ALWAYS AS (qty * unit) STORED
                 )"),
            &NullSink,
        )
        .await
        .unwrap();

    let out = session
        .metadata(MetadataRequest::DescribeObject {
            schema: "public".into(),
            name: "tn_gen".into(),
        })
        .await
        .expect("describe");

    let cols = out.payload["columns"].as_array().expect("columns");
    let flag = |name: &str| -> bool {
        cols.iter()
            .find(|c| c["name"] == name)
            .unwrap_or_else(|| panic!("column {name} missing"))["generated"]
            .as_bool()
            .expect("generated flag")
    };

    assert!(flag("total"), "STORED generated column must be flagged");
    assert!(flag("id"), "GENERATED AS IDENTITY column must be flagged");
    assert!(!flag("qty"), "an ordinary column must not be flagged");

    session
        .execute(req("DROP TABLE public.tn_gen"), &NullSink)
        .await
        .unwrap();
}

/// 25P02: after a failed statement inside a transaction, every subsequent
/// statement fails with this. It used to fall through to a bare "Database
/// error", leaving the user in a state the app could not name and could not
/// tell them how to leave.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn aborted_transaction_is_named_and_says_how_to_recover() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    s.begin(TransactionOptions::default()).await.unwrap();
    // Poison the transaction.
    let _ = s
        .execute(req("SELECT * FROM tn_does_not_exist"), &NullSink)
        .await;

    let err = s
        .execute(req("SELECT 1"), &NullSink)
        .await
        .expect_err("everything after a failure in a transaction must fail");
    let msg = format!("{err:?}");
    assert!(
        msg.contains("aborted") && msg.to_lowercase().contains("roll back"),
        "the error must name the state and the way out, got: {msg}"
    );

    // And the way out actually works.
    s.rollback().await.expect("rollback");
    s.execute(req("SELECT 1"), &NullSink)
        .await
        .expect("the session is usable again after a rollback");
}

/// A statement timeout is the server's timer, so it fires whatever the client
/// is doing. The field existed on the config and was wired to nothing.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn statement_timeout_is_enforced_by_the_server() {
    let mut cfg = test_config();
    cfg.default_statement_timeout_ms = 250;
    let mut s = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");

    let err = s
        .execute(req("SELECT pg_sleep(5)"), &NullSink)
        .await
        .expect_err("a 5s sleep must not survive a 250ms timeout");
    // Postgres reports a timeout with the code of a user cancel (57014);
    // the driver tells them apart by the message.
    assert!(
        matches!(err.category, ErrorCategory::StatementTimeout),
        "expected a statement timeout, got {:?}",
        err.category
    );
}

/// Zero means no limit, which is PostgreSQL's own meaning and the default: a
/// query that is supposed to take a long time is a normal thing to run here.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn no_timeout_is_configured_by_default() {
    // `first_row` opens its own session with the default config, which is
    // exactly the question being asked.
    let row = first_row("SHOW statement_timeout").await;
    assert_eq!(text_of(&row[0]), "0");
}

/// Optimistic concurrency, proved against a real server.
///
/// The frontend builds `UPDATE ... WHERE pk = $n AND col IS NOT DISTINCT FROM
/// $m`. This is the shape that matters: if another session changed the cell
/// after the grid drew it, the statement must match zero rows so the app can
/// refuse rather than overwrite. Before, the WHERE was the key alone and the
/// other session's change was silently clobbered.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn optimistic_where_clause_catches_a_concurrent_change() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.execute(req("DROP TABLE IF EXISTS public.tn_occ"), &NullSink)
        .await
        .unwrap();
    s.execute(
        req("CREATE TABLE public.tn_occ (id int primary key, email text)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("INSERT INTO public.tn_occ VALUES (1, 'ada@x.com')"),
        &NullSink,
    )
    .await
    .unwrap();

    // Another session gets there first.
    let mut other = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    other
        .execute(
            req("UPDATE public.tn_occ SET email = 'someone-else@x.com' WHERE id = 1"),
            &NullSink,
        )
        .await
        .unwrap();

    // Our edit, staged when the cell still read 'ada@x.com'.
    let mut r =
        req("UPDATE public.tn_occ SET email = $1 WHERE id = $2 AND email IS NOT DISTINCT FROM $3");
    r.params = vec![
        ParamValue::Text("mine@x.com".into()),
        ParamValue::Int(1),
        ParamValue::Text("ada@x.com".into()),
    ];
    let summary = s.execute(r, &NullSink).await.expect("statement runs");
    assert_eq!(
        summary.rows_affected,
        Some(0),
        "a stale old value must match no rows — this is what makes the app able to refuse"
    );

    // The other session's write stands.
    let row = first_row("SELECT email FROM public.tn_occ WHERE id = 1").await;
    assert_eq!(text_of(&row[0]), "someone-else@x.com");

    // And the same statement with the current value does land.
    let mut ok =
        req("UPDATE public.tn_occ SET email = $1 WHERE id = $2 AND email IS NOT DISTINCT FROM $3");
    ok.params = vec![
        ParamValue::Text("mine@x.com".into()),
        ParamValue::Int(1),
        ParamValue::Text("someone-else@x.com".into()),
    ];
    assert_eq!(
        s.execute(ok, &NullSink).await.unwrap().rows_affected,
        Some(1)
    );

    s.execute(req("DROP TABLE public.tn_occ"), &NullSink)
        .await
        .unwrap();
}

/// `IS NOT DISTINCT FROM` and not `=`: a cell that was NULL must still be
/// editable. With `=` every such edit would match zero rows and be reported as
/// a conflict.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_null_old_value_still_matches() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.execute(req("DROP TABLE IF EXISTS public.tn_occ_null"), &NullSink)
        .await
        .unwrap();
    s.execute(
        req("CREATE TABLE public.tn_occ_null (id int primary key, note text)"),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("INSERT INTO public.tn_occ_null VALUES (1, NULL)"),
        &NullSink,
    )
    .await
    .unwrap();

    let mut r = req(
        "UPDATE public.tn_occ_null SET note = $1 WHERE id = $2 AND note IS NOT DISTINCT FROM $3",
    );
    r.params = vec![
        ParamValue::Text("filled".into()),
        ParamValue::Int(1),
        ParamValue::Null,
    ];
    assert_eq!(
        s.execute(r, &NullSink).await.unwrap().rows_affected,
        Some(1),
        "a NULL old value must match; `= NULL` never would"
    );

    s.execute(req("DROP TABLE public.tn_occ_null"), &NullSink)
        .await
        .unwrap();
}

/// `rows_affected` must be a real count, not None.
///
/// It was hard-coded `None` in the driver, and everything above it read that
/// as "the server did not say" rather than "we never asked". The row-edit
/// guard skips its check on a null count, so the zero-row and concurrency
/// refusals were both inert — they looked implemented, were tested with mocks
/// that returned numbers, and could never have fired against a real server.
///
/// The lesson this encodes: a mock that returns the shape you hoped for will
/// not tell you the shape you actually get.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn rows_affected_is_reported_for_writes() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.execute(req("DROP TABLE IF EXISTS public.tn_affected"), &NullSink)
        .await
        .unwrap();
    s.execute(
        req("CREATE TABLE public.tn_affected (id int primary key)"),
        &NullSink,
    )
    .await
    .unwrap();

    let ins = s
        .execute(
            req("INSERT INTO public.tn_affected VALUES (1), (2), (3)"),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!(ins.rows_affected, Some(3), "INSERT must report its count");

    let upd = s
        .execute(
            req("UPDATE public.tn_affected SET id = id + 10 WHERE id > 1"),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!(upd.rows_affected, Some(2), "UPDATE must report its count");

    let miss = s
        .execute(
            req("UPDATE public.tn_affected SET id = 99 WHERE id = 4242"),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!(
        miss.rows_affected,
        Some(0),
        "a write that hit nothing must report 0 — this is the value the edit guard turns into a refusal"
    );

    let del = s
        .execute(req("DELETE FROM public.tn_affected"), &NullSink)
        .await
        .unwrap();
    assert_eq!(del.rows_affected, Some(3), "DELETE must report its count");

    s.execute(req("DROP TABLE public.tn_affected"), &NullSink)
        .await
        .unwrap();
}

/// The isolation level must reach the server.
///
/// `begin(_options)` discarded them: `IsolationLevel`, `read_only` and
/// `deferrable` were a complete API wired to nothing, and every transaction ran
/// at the server default. Someone asking for SERIALIZABLE got READ COMMITTED
/// and no sign of it. Unit tests cover the string; only the server can say it
/// was honoured.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn isolation_level_reaches_the_server() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    s.begin(TransactionOptions {
        isolation: Some(IsolationLevel::Serializable),
        read_only: false,
        deferrable: false,
    })
    .await
    .expect("begin serializable");

    let mut sink = CollectSink::default();
    s.execute(req("SHOW transaction_isolation"), &sink)
        .await
        .unwrap();
    let level = {
        let rows = sink.rows.lock().unwrap();
        text_of(&rows[0][0])
    };
    assert_eq!(
        level, "serializable",
        "the level the caller asked for must be the level in force"
    );
    s.rollback().await.unwrap();

    // And a transaction that asks for nothing still gets the server default,
    // rather than inheriting the last one.
    s.begin(TransactionOptions::default()).await.unwrap();
    sink = CollectSink::default();
    s.execute(req("SHOW transaction_isolation"), &sink)
        .await
        .unwrap();
    let dflt = {
        let rows = sink.rows.lock().unwrap();
        text_of(&rows[0][0])
    };
    assert_eq!(dflt, "read committed");
    s.rollback().await.unwrap();
}

/// A READ ONLY transaction refuses writes, without the whole session being
/// read-only.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_read_only_transaction_refuses_writes() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.begin(TransactionOptions {
        isolation: None,
        read_only: true,
        deferrable: false,
    })
    .await
    .expect("begin read only");

    let err = s
        .execute(req("CREATE TEMP TABLE tn_ro_tx (id int)"), &NullSink)
        .await
        .expect_err("a write must be refused in a READ ONLY transaction");
    assert!(
        format!("{err:?}").to_lowercase().contains("read-only")
            || format!("{err:?}").to_lowercase().contains("read only"),
        "expected a read-only refusal, got {err:?}"
    );
    s.rollback().await.unwrap();
}

/// An array element containing a comma must survive the round trip.
///
/// Elements were joined with a bare comma, so `{"a,b", "c"}` rendered as
/// `{a,b,c}` — three elements where there were two, and no way to tell.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn array_elements_are_quoted_like_postgres_does() {
    // What PostgreSQL itself prints, as the reference.
    let want = text_of(&first_row("SELECT ARRAY['a,b', 'c']::text[]").await[0]);
    assert_eq!(want, r#"{"a,b",c}"#, "this is what array_out produces");

    let cases = [
        ("SELECT ARRAY['a,b','c']::text[]", r#"{"a,b",c}"#),
        (
            "SELECT ARRAY['plain','words here']::text[]",
            r#"{plain,"words here"}"#,
        ),
        ("SELECT ARRAY['NULL', NULL]::text[]", r#"{"NULL",NULL}"#),
        ("SELECT ARRAY['','x']::text[]", r#"{"",x}"#),
        // Numbers never need quoting; the rule costs nothing where it is not used.
        ("SELECT ARRAY[1,2,3]::int4[]", "{1,2,3}"),
    ];
    for (sql, want) in cases {
        assert_eq!(text_of(&first_row(sql).await[0]), want, "for {sql}");
    }
}

/// `render_raw` decides text-vs-hex from `Type::kind()`. The unit tests build
/// `Kind::Enum` by hand, which proves the branch but not that tokio-postgres
/// ever *reports* `Kind::Enum` for a real column — and if it reported
/// `Kind::Simple` instead, every enum in the product would silently become hex.
/// Only a real server can answer that, so it is asked here.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn unknown_types_render_from_the_type_not_from_a_guess() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();

    s.execute(req("DROP TYPE IF EXISTS tn_mood CASCADE"), &NullSink)
        .await
        .unwrap();
    s.execute(
        req("CREATE TYPE tn_mood AS ENUM ('happy', 'sad')"),
        &NullSink,
    )
    .await
    .unwrap();

    // An enum must survive as its label.
    let sink = CollectSink::default();
    s.execute(req("SELECT 'happy'::tn_mood"), &sink)
        .await
        .unwrap();
    let cell = sink.rows.lock().unwrap()[0][0].clone();
    assert_eq!(
        cell,
        CellValue::Text("happy".to_string()),
        "an enum must render as its label — if this is hex, Kind::Enum is not \
         reported and binary_is_text needs another way to recognise enums"
    );

    // ...and money must never be mistaken for text, whatever its bytes: it
    // is decoded as the int8 it is, at the server's scale, and so agrees with
    // the server's own conversion of it.
    let sink = CollectSink::default();
    s.execute(
        req("SELECT 1.00::money, (1.00::money)::numeric::text"),
        &sink,
    )
    .await
    .unwrap();
    let row = sink.rows.lock().unwrap()[0].clone();
    assert_eq!(row[0], row[1], "money must be its value, got {:?}", row[0]);

    s.execute(req("DROP TYPE IF EXISTS tn_mood CASCADE"), &NullSink)
        .await
        .unwrap();
}

/// TN-003: what the Explain button relies on. Planning a statement changes
/// nothing; EXPLAIN ANALYZE executes it — including a write carried by a CTE,
/// or a `SELECT … INTO`, both of which start like a query. The app decides
/// whether to add ANALYZE from the statement text, so this pins the server
/// behaviour that makes the decision matter.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn explain_analyze_executes_a_writing_cte_and_plain_explain_does_not() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(
        req("CREATE TEMP TABLE tn003 AS SELECT g AS id FROM generate_series(1, 3) g"),
        &NullSink,
    )
    .await
    .unwrap();

    async fn count(s: &mut tuplenest_driver_postgres::PostgresSession, sql: &str) -> String {
        let sink = CollectSink::default();
        s.execute(req(sql), &sink).await.unwrap();
        let rows = sink.rows.lock().unwrap();
        text_of(&rows[0][0])
    }
    let cte = "WITH gone AS (DELETE FROM tn003 RETURNING id) SELECT count(*) FROM gone";

    // What the app sends for this statement now: no ANALYZE.
    s.execute(
        req(format!("EXPLAIN (COSTS, BUFFERS, FORMAT JSON) {cte}")),
        &NullSink,
    )
    .await
    .unwrap();
    assert_eq!(count(&mut s, "SELECT count(*) FROM tn003").await, "3");

    // What it sent before, because the statement starts with WITH.
    s.execute(
        req(format!(
            "EXPLAIN (ANALYZE, COSTS, BUFFERS, FORMAT JSON) {cte}"
        )),
        &NullSink,
    )
    .await
    .unwrap();
    assert_eq!(
        count(&mut s, "SELECT count(*) FROM tn003").await,
        "0",
        "EXPLAIN ANALYZE runs the DELETE inside the CTE"
    );

    // SELECT … INTO is the same trap with a different first word.
    s.execute(
        req("EXPLAIN (FORMAT JSON) SELECT 1 AS a INTO TEMP tn003_copy"),
        &NullSink,
    )
    .await
    .unwrap();
    assert_eq!(
        count(&mut s, "SELECT to_regclass('tn003_copy') IS NULL").await,
        "true"
    );
    s.execute(
        req("EXPLAIN (ANALYZE, FORMAT JSON) SELECT 1 AS a INTO TEMP tn003_copy"),
        &NullSink,
    )
    .await
    .unwrap();
    assert_eq!(
        count(&mut s, "SELECT to_regclass('tn003_copy') IS NULL").await,
        "false",
        "EXPLAIN ANALYZE creates the table SELECT INTO names"
    );
}

/// TN-002: a row edit must not land in a different table than the one the
/// query read.
///
/// `SELECT … FROM tn002_users` reads whichever table of that name the
/// session's `search_path` finds first. The app's catalog can only guess the
/// schema, so the UPDATE it builds carries `to_regclass($n) = to_regclass($m)`:
/// the name as the query wrote it against the table being written. This runs
/// that exact shape against a server where the guess is wrong, where it is
/// right, and where a temp table shadows the real one.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_row_edit_refuses_a_table_the_query_did_not_read() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    for sql in [
        "DROP SCHEMA IF EXISTS tn002_a CASCADE",
        "DROP SCHEMA IF EXISTS tn002_b CASCADE",
        "CREATE SCHEMA tn002_a",
        "CREATE SCHEMA tn002_b",
        "CREATE TABLE tn002_a.tn002_users (id int PRIMARY KEY, status text)",
        "CREATE TABLE tn002_b.tn002_users (id int PRIMARY KEY, status text)",
        "INSERT INTO tn002_a.tn002_users VALUES (1, 'active')",
        "INSERT INTO tn002_b.tn002_users VALUES (1, 'active')",
    ] {
        s.execute(req(sql), &NullSink).await.unwrap();
    }

    // What `buildUpdate` produces for a catalog that guessed schema `a`.
    let update = |written: &str| {
        req_params(
            format!(
                "UPDATE {written} SET \"status\" = $1 WHERE \"id\" = $2 \
                 AND \"status\" IS NOT DISTINCT FROM $3 \
                 AND to_regclass($4) = to_regclass($5)"
            ),
            vec![
                ParamValue::Text("suspended".into()),
                ParamValue::Int(1),
                ParamValue::Text("active".into()),
                ParamValue::Text("tn002_users".into()),
                ParamValue::Text(written.into()),
            ],
        )
    };
    async fn status(s: &mut tuplenest_driver_postgres::PostgresSession, table: &str) -> String {
        let sink = CollectSink::default();
        s.execute(
            req(format!("SELECT status FROM {table} WHERE id = 1")),
            &sink,
        )
        .await
        .unwrap();
        let rows = sink.rows.lock().unwrap();
        text_of(&rows[0][0])
    }
    let a = "\"tn002_a\".\"tn002_users\"";
    let b = "\"tn002_b\".\"tn002_users\"";

    // The session reads schema b; the app guessed a. Without the test this
    // UPDATE matched one row of a table the grid never showed.
    s.execute(req("SET search_path = tn002_b, tn002_a"), &NullSink)
        .await
        .unwrap();
    let done = s.execute(update(a), &NullSink).await.unwrap();
    assert_eq!(
        done.rows_affected,
        Some(0),
        "the wrong table must not be written"
    );
    assert_eq!(status(&mut s, a).await, "active");
    assert_eq!(status(&mut s, b).await, "active");

    // The guess is right: the edit lands, and only there.
    let done = s.execute(update(b), &NullSink).await.unwrap();
    assert_eq!(done.rows_affected, Some(1));
    assert_eq!(status(&mut s, b).await, "suspended");
    assert_eq!(status(&mut s, a).await, "active");

    // A temp table of the same name shadows both.
    s.execute(
        req("CREATE TEMP TABLE tn002_users (id int PRIMARY KEY, status text)"),
        &NullSink,
    )
    .await
    .unwrap();
    let done = s.execute(update(a), &NullSink).await.unwrap();
    assert_eq!(
        done.rows_affected,
        Some(0),
        "a shadowing temp table is not schema a"
    );
    assert_eq!(status(&mut s, a).await, "active");

    // A name that resolves to nothing compares as NULL, which is not a match.
    s.execute(req("DROP TABLE tn002_users"), &NullSink)
        .await
        .unwrap();
    s.execute(req("SET search_path = pg_catalog"), &NullSink)
        .await
        .unwrap();
    let done = s.execute(update(a), &NullSink).await.unwrap();
    assert_eq!(
        done.rows_affected,
        Some(0),
        "an unresolvable name is not a match"
    );

    for sql in [
        "RESET search_path",
        "DROP SCHEMA tn002_a CASCADE",
        "DROP SCHEMA tn002_b CASCADE",
    ] {
        s.execute(req(sql), &NullSink).await.unwrap();
    }
}

/// TN-001: Commit must not report success when PostgreSQL rolled back.
///
/// `COMMIT` on a transaction in which a statement failed is answered with the
/// command tag `ROLLBACK` and no error. The driver returned `Ok`, the app
/// showed "COMMIT", and the rows were gone.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn commit_of_a_failed_transaction_is_an_error_not_a_success() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS tn001",
        "CREATE TABLE tn001 (id int PRIMARY KEY, note text)",
    ] {
        s.execute(req(sql), &NullSink).await.unwrap();
    }
    async fn rows(s: &mut tuplenest_driver_postgres::PostgresSession) -> String {
        let sink = CollectSink::default();
        s.execute(req("SELECT count(*) FROM tn001"), &sink)
            .await
            .unwrap();
        let rows = sink.rows.lock().unwrap();
        text_of(&rows[0][0])
    }

    // A statement fails partway through.
    s.begin(TransactionOptions::default()).await.unwrap();
    s.execute(req("INSERT INTO tn001 VALUES (1, 'kept?')"), &NullSink)
        .await
        .unwrap();
    s.execute(req("SELECT 1/0"), &NullSink).await.unwrap_err();
    let err = s
        .commit()
        .await
        .expect_err("a rolled-back commit is not a success");
    assert!(err.title.contains("Nothing was committed"), "{}", err.title);
    assert_eq!(err.native_code.as_deref(), Some("25P02"));
    // The transaction is over, and it left nothing behind.
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(rows(&mut s).await, "0");

    // A cancelled statement aborts the transaction the same way.
    s.begin(TransactionOptions::default()).await.unwrap();
    s.execute(req("INSERT INTO tn001 VALUES (2, 'kept?')"), &NullSink)
        .await
        .unwrap();
    s.execute(req("SET LOCAL statement_timeout = '50ms'"), &NullSink)
        .await
        .unwrap();
    s.execute(req("SELECT pg_sleep(5)"), &NullSink)
        .await
        .unwrap_err();
    s.commit()
        .await
        .expect_err("a timed-out transaction cannot commit");
    assert_eq!(rows(&mut s).await, "0");

    // A COMMIT typed in the editor is the same statement by another door.
    for typed in [
        "COMMIT",
        "commit;",
        "END",
        "/* done */ Commit work",
        "COMMIT AND NO CHAIN",
    ] {
        s.execute(req("BEGIN"), &NullSink).await.unwrap();
        s.execute(req("INSERT INTO tn001 VALUES (3, 'kept?')"), &NullSink)
            .await
            .unwrap();
        s.execute(req("SELECT 1/0"), &NullSink).await.unwrap_err();
        let err = s
            .execute(req(typed), &NullSink)
            .await
            .expect_err("a typed COMMIT of a failed transaction is not a success");
        assert!(
            err.title.contains("Nothing was committed"),
            "{typed}: {}",
            err.title
        );
        assert!(!s.server_in_transaction().await.unwrap(), "{typed}");
        assert_eq!(rows(&mut s).await, "0", "{typed}");
    }

    // AND CHAIN keeps its meaning: the failed transaction ends, a new one starts.
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(req("SELECT 1/0"), &NullSink).await.unwrap_err();
    s.execute(req("COMMIT AND CHAIN"), &NullSink)
        .await
        .unwrap_err();
    assert!(s.server_in_transaction().await.unwrap());
    s.execute(req("ROLLBACK"), &NullSink).await.unwrap();

    // And the ordinary cases are untouched: a healthy transaction commits,
    s.begin(TransactionOptions::default()).await.unwrap();
    s.execute(req("INSERT INTO tn001 VALUES (4, 'kept')"), &NullSink)
        .await
        .unwrap();
    s.commit().await.expect("a healthy transaction commits");
    assert_eq!(rows(&mut s).await, "1");
    // a typed one does too,
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(req("INSERT INTO tn001 VALUES (5, 'kept')"), &NullSink)
        .await
        .unwrap();
    s.execute(req("COMMIT"), &NullSink)
        .await
        .expect("typed COMMIT");
    assert_eq!(rows(&mut s).await, "2");
    // a failed transaction can still be rolled back without complaint,
    s.begin(TransactionOptions::default()).await.unwrap();
    s.execute(req("SELECT 1/0"), &NullSink).await.unwrap_err();
    s.rollback()
        .await
        .expect("rollback of a failed transaction");
    // and COMMIT PREPARED is not a commit of the current transaction.
    let err = s
        .execute(req("COMMIT PREPARED 'tn001_no_such_gid'"), &NullSink)
        .await
        .unwrap_err();
    assert!(
        !err.title.contains("Nothing was committed"),
        "{}",
        err.title
    );

    s.execute(req("DROP TABLE tn001"), &NullSink).await.unwrap();
}

/// TN-021: a row edit must not shorten a value to make it fit.
///
/// An explicit cast to `varchar(5)` truncates and reports success; assigning
/// the same value to the column is an error. The app cast edited values to the
/// column's full type, length included. This runs the old shape and the new
/// one against the server for each type where the two differ.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_row_edit_too_long_for_its_column_is_refused_not_truncated() {
    let mut s = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    s.execute(
        req(
            "CREATE TEMP TABLE tn021 (id int PRIMARY KEY, v varchar(5), c char(3), b bit(4), \
             vb bit varying(4), va varchar(3)[])",
        ),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req("INSERT INTO tn021 VALUES (1, 'a', 'a', B'1010', B'1', ARRAY['a'])"),
        &NullSink,
    )
    .await
    .unwrap();
    async fn cell(s: &mut tuplenest_driver_postgres::PostgresSession, col: &str) -> String {
        let sink = CollectSink::default();
        s.execute(
            req(format!("SELECT {col}::text FROM tn021 WHERE id = 1")),
            &sink,
        )
        .await
        .unwrap();
        let rows = sink.rows.lock().unwrap();
        text_of(&rows[0][0])
    }
    let edit = |col: &str, cast: &str, value: &str| {
        req_params(
            format!("UPDATE tn021 SET \"{col}\" = $1::text::{cast} WHERE \"id\" = $2"),
            vec![ParamValue::Text(value.into()), ParamValue::Int(1)],
        )
    };

    // (column, the old cast, the new cast, a value that is too long, what the
    // old cast silently stored, a value that fits)
    for (col, old, new, long, cut, fits) in [
        (
            "v",
            "character varying(5)",
            "character varying",
            "abcdefghij",
            "abcde",
            "abcde",
        ),
        ("c", "character(3)", "bpchar", "abcdef", "abc", "xyz"),
        ("b", "bit(4)", "bit varying", "101011", "1010", "0101"),
        (
            "vb",
            "bit varying(4)",
            "bit varying",
            "101011",
            "1010",
            "11",
        ),
        (
            "va",
            "character varying(3)[]",
            "character varying[]",
            "{abcdef}",
            "{abc}",
            "{abc,de}",
        ),
    ] {
        // Before: accepted, and what is stored is not what was typed.
        let done = s.execute(edit(col, old, long), &NullSink).await.unwrap();
        assert_eq!(done.rows_affected, Some(1), "{col}: old cast");
        assert_eq!(
            cell(&mut s, col).await,
            cut,
            "{col}: the old cast truncates"
        );

        // After: refused by the server, and the column is as it was.
        let before = cell(&mut s, col).await;
        let err = s
            .execute(edit(col, new, long), &NullSink)
            .await
            .expect_err("an over-long value must be refused");
        assert!(
            err.original_message
                .as_deref()
                .is_some_and(|m| m.contains("too long") || m.contains("does not match")),
            "{col}: {err:?}"
        );
        assert_eq!(
            cell(&mut s, col).await,
            before,
            "{col}: nothing was written"
        );

        // A value that fits is stored exactly.
        let done = s.execute(edit(col, new, fits), &NullSink).await.unwrap();
        assert_eq!(done.rows_affected, Some(1), "{col}: a fitting value");
        assert_eq!(cell(&mut s, col).await, fits, "{col}");
    }

    // bit(n) is exact-length: too short is refused as well, not padded.
    s.execute(edit("b", "bit varying", "10"), &NullSink)
        .await
        .expect_err("a bit string of the wrong length must be refused");
    // Trailing spaces past the limit are dropped by assignment itself, as the
    // SQL standard requires; that is the server's rule, not truncation of data.
    s.execute(edit("v", "character varying", "abcde   "), &NullSink)
        .await
        .unwrap();
    assert_eq!(cell(&mut s, "v").await, "abcde");
}

/// Audit TN-020: these all rendered as `\x…` hex, and `24:00:00` as
/// `00:00:00`. Each cell must now read exactly as the server's own `::text`.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn types_decoded_from_the_wire_read_as_the_server_writes_them() {
    let exprs = [
        // interval, with every sign combination the output rules distinguish
        "interval '0'",
        "interval '1 day'",
        "interval '1 year 2 mons 3 days 04:05:06.5'",
        "interval '-1 day +02:00:00'",
        "interval '-1 mon +1 day -02:00:00'",
        "interval '-00:00:00.000001'",
        "interval '-25 months'",
        "interval '100 hours'",
        "interval '1 mon -1 day'",
        "interval '2 years -3 mons +4 days -00:00:01'",
        // time and timetz
        "time '24:00:00'",
        "time '00:00:00'",
        "time '10:30:00.1234'",
        "time '23:59:59.999999'",
        "timetz '10:30:00+02'",
        "timetz '10:30:00.5-05:30'",
        "timetz '24:00:00+00'",
        "timetz '00:00:00+14:59:59'",
        // infinity and BC
        "date 'infinity'",
        "date '-infinity'",
        "date '0044-03-15 BC'",
        "date '0001-01-01'",
        "timestamp 'infinity'",
        "timestamp '-infinity'",
        "timestamp '0044-03-15 12:00:00 BC'",
        "timestamp '1999-12-31 23:59:59.999999'",
        // ranges
        "int4range(1, 10)",
        "int4range(NULL, 5, '(]')",
        "int4range(3, NULL)",
        "'empty'::int4range",
        "int8range(-5, 9007199254740993, '[]')",
        "numrange(1.50, 2.25, '(]')",
        "numrange(NULL, NULL)",
        "daterange('2024-01-01', '2024-02-01')",
        "daterange('2024-01-01', 'infinity')",
        "tsrange('2024-01-01 10:00', '2024-01-02 11:30:00.25', '[]')",
        // arrays the native path cannot take
        "'{{1,2},{3,4}}'::int4[]",
        "'{{{1},{2}},{{3},{NULL}}}'::int8[]",
        "'[0:1]={7,8}'::int4[]",
        "'{{a,\"b c\"},{\"\",NULL}}'::text[]",
        "ARRAY[interval '1 day', NULL, interval '-1 hour']",
        "ARRAY[1.10, 22.5]::numeric[]",
        "ARRAY[date '2024-01-01', date 'infinity']",
        "ARRAY[int4range(1,2), int4range(5,NULL)]",
        "ARRAY[time '24:00:00']",
        "'{}'::interval[]",
    ];
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    // The decoders write these two styles; say so rather than hope.
    session
        .execute(req("SET intervalstyle = postgres"), &NullSink)
        .await
        .unwrap();
    session
        .execute(req("SET datestyle = ISO, MDY"), &NullSink)
        .await
        .unwrap();
    for e in exprs {
        let sink = CollectSink::default();
        session
            .execute(req(format!("SELECT {e}, ({e})::text")), &sink)
            .await
            .unwrap_or_else(|err| panic!("{e}: {err:?}"));
        let rows = sink.rows.lock().unwrap();
        let row = &rows[0];
        let CellValue::Text(server) = &row[1] else {
            panic!("{e}: {row:?}");
        };
        assert!(
            matches!(&row[0], CellValue::Text(_)),
            "{e}: not decoded, got {:?}",
            row[0]
        );
        assert_eq!(&text_of(&row[0]), server, "{e}");
    }
}

/// Multiranges exist from PostgreSQL 14; tstz ranges are written in UTC with
/// a `Z`, like every other timestamptz cell, whatever the session's zone.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn multiranges_and_tstz_ranges() {
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    session
        .execute(req("SET timezone = 'Asia/Tokyo'"), &NullSink)
        .await
        .unwrap();
    let sink = CollectSink::default();
    session
        .execute(
            req("SELECT tstzrange('2024-01-01 00:00+00', '2024-01-01 12:30+00')"),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(
        text_of(&sink.rows.lock().unwrap()[0][0]),
        r#"[2024-01-01T00:00:00Z,2024-01-01T12:30:00Z)"#
    );

    let version = first_row("SHOW server_version_num").await;
    if text_of(&version[0]).parse::<i32>().unwrap() < 140_000 {
        return;
    }
    for e in [
        "int4multirange(int4range(1,3), int4range(5,8))",
        "'{}'::int4multirange",
        "nummultirange(numrange(1.5,2), numrange(NULL,0))",
    ] {
        let row = first_row(&format!("SELECT {e}, ({e})::text")).await;
        assert_eq!(text_of(&row[0]), text_of(&row[1]), "{e}");
    }
}

/// `money`'s scale is `lc_monetary`'s, which the wire value does not carry:
/// it is asked of the server, so the value is the server's, never a guess.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn money_is_decoded_at_the_scale_the_server_reports() {
    let row = first_row("SELECT 12.34::money, (12.34::money)::numeric::text").await;
    assert!(matches!(&row[0], CellValue::Text(_)), "{row:?}");
    assert_eq!(row[0], row[1]);
}

/// Audit TN-018: a text parameter binds to a placeholder of any type, and
/// the server reads it as it would a quoted literal.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_text_parameter_binds_to_any_placeholder_type() {
    let t = |s: &str| ParamValue::Text(s.to_string());
    // (expression with $1, the value typed, the result as text)
    let cases = [
        // A zero-padded code stays what was typed for a text placeholder…
        ("$1::text", "007", "007"),
        ("$1::varchar(10)", "02134", "02134"),
        // …and is a number only where the placeholder is one.
        ("($1::int4 + 1)::text", "007", "8"),
        ("$1::int8::text", "9007199254740993", "9007199254740993"),
        // Every digit of a numeric.
        (
            "$1::numeric::text",
            "12345678901234567890.1234567890123456789012345678901234567890",
            "12345678901234567890.1234567890123456789012345678901234567890",
        ),
        ("($1::numeric * 2)::text", "0.10", "0.20"),
        // Types that could not be bound at all.
        ("($1::date + 1)::text", "2024-02-28", "2024-02-29"),
        (
            "$1::uuid::text",
            "A0EEBC99-9C0B-4EF8-BB6D-6BB9BD380A11",
            "a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11",
        ),
        ("($1::jsonb ->> 'a')", r#"{"a": "x"}"#, "x"),
        ("($1::interval * 2)::text", "1 day 02:00", "2 days 04:00:00"),
        ("array_length($1::int4[], 1)::text", "{1,2,3}", "3"),
        (
            "$1::timestamp::text",
            "2024-01-15 10:30:00.25",
            "2024-01-15 10:30:00.25",
        ),
        ("$1::float8::text", "1.5", "1.5"),
        // The word `true` is a word for a text placeholder and a boolean for
        // a boolean one.
        ("$1::text", "true", "true"),
        ("(NOT $1::bool)::text", "true", "false"),
        // Text as typed: whitespace, quotes, and what would be SQL.
        ("$1::text", "  padded  ", "  padded  "),
        (
            "$1::text",
            "x'; DROP TABLE users; --",
            "x'; DROP TABLE users; --",
        ),
        ("$1::text", "", ""),
    ];
    let mut session = PostgresDriver.connect(test_config()).await.unwrap();
    for (expr, typed, want) in cases {
        let sink = CollectSink::default();
        session
            .execute(req_params(format!("SELECT {expr}"), vec![t(typed)]), &sink)
            .await
            .unwrap_or_else(|e| panic!("{expr} with {typed:?}: {e:?}"));
        assert_eq!(
            text_of(&sink.rows.lock().unwrap()[0][0]),
            want,
            "{expr} with {typed:?}"
        );
    }

    // A placeholder with no cast takes its type from the column it meets.
    session
        .execute(
            req("CREATE TEMP TABLE tn018 (code text, n int2, amount numeric(30,20))"),
            &NullSink,
        )
        .await
        .unwrap();
    session
        .execute(
            req_params(
                "INSERT INTO tn018 VALUES ($1, $2, $3)",
                vec![t("007"), t("42"), t("0.12345678901234567890")],
            ),
            &NullSink,
        )
        .await
        .unwrap();
    let sink = CollectSink::default();
    session
        .execute(
            req_params(
                "SELECT code, n::text, amount::text FROM tn018 WHERE code = $1 AND n = $2",
                vec![t("007"), t("42")],
            ),
            &sink,
        )
        .await
        .unwrap();
    {
        let rows = sink.rows.lock().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(text_of(&rows[0][0]), "007");
        assert_eq!(text_of(&rows[0][2]), "0.12345678901234567890");
    }

    // A value the type does not accept is the server's error, not a wrong value.
    for (sql, typed) in [
        ("INSERT INTO tn018 (n) VALUES ($1)", "70000"),
        ("INSERT INTO tn018 (n) VALUES ($1)", "abc"),
        ("SELECT $1::date", "2024-02-30"),
        ("SELECT $1::uuid", "not-a-uuid"),
    ] {
        let err = session
            .execute(req_params(sql, vec![t(typed)]), &NullSink)
            .await
            .expect_err(&format!("{sql} with {typed:?} should fail"));
        // The server's own complaint about the value, with its SQLSTATE
        // class 22 (data exception) — not a bind failure in the client.
        assert!(
            err.native_code
                .as_deref()
                .is_some_and(|c| c.starts_with("22")),
            "{sql} with {typed:?}: {err:?}"
        );
        assert_ne!(err.category, tuplenest_driver_api::ErrorCategory::Network);
    }
    // And the session is still usable afterwards.
    assert_eq!(text_of(&first_row("SELECT 1").await[0]), "1");
}

/// Audit TN-009: PostgreSQL's read-only mode lets maintenance commands and
/// `COPY … TO PROGRAM` through. A read-only profile does not send them.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_session_sends_only_statements_that_read() {
    let mut rw = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS tn_ro_maint",
        "CREATE TABLE tn_ro_maint (x int PRIMARY KEY)",
        "INSERT INTO tn_ro_maint VALUES (1), (2)",
    ] {
        rw.execute(req(sql), &NullSink).await.unwrap();
    }

    let mut cfg = test_config();
    cfg.read_only = true;
    let mut ro = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");

    // Every one of these runs on a session that is merely
    // `default_transaction_read_only`: the server does not object.
    for sql in [
        "VACUUM tn_ro_maint",
        "VACUUM",
        "ANALYZE tn_ro_maint",
        "REINDEX TABLE tn_ro_maint",
        "CLUSTER tn_ro_maint USING tn_ro_maint_pkey",
        "CHECKPOINT",
        "COPY (SELECT 1) TO PROGRAM 'true'",
        "COPY tn_ro_maint TO '/tmp/tn_ro_maint_should_not_exist.csv'",
        "LOCK TABLE tn_ro_maint IN ACCESS SHARE MODE",
        "NOTIFY tn_ro_channel, 'x'",
        "/* note */ vacuum tn_ro_maint",
        "-- note\nCHECKPOINT",
    ] {
        let err = ro
            .execute(req(sql), &NullSink)
            .await
            .expect_err(&format!("`{sql}` ran on a read-only session"));
        assert_eq!(err.category, ErrorCategory::Authorization, "{sql}: {err:?}");
        assert!(err.title.contains("read-only connection"), "{sql}: {err:?}");
        assert!(err.title.contains("Nothing was run"), "{sql}: {err:?}");
    }
    // Refused before reaching the server, so nothing was analyzed.
    let analyzed = first_row(
        "SELECT (last_analyze IS NULL AND last_vacuum IS NULL)::text \
         FROM pg_stat_user_tables WHERE relname = 'tn_ro_maint'",
    )
    .await;
    assert_eq!(text_of(&analyzed[0]), "true");

    // Writes are still refused: by the allowlist, or by the server where the
    // statement starts like a read.
    for sql in [
        "INSERT INTO tn_ro_maint VALUES (3)",
        "DELETE FROM tn_ro_maint",
        "DROP TABLE tn_ro_maint",
        "WITH gone AS (DELETE FROM tn_ro_maint RETURNING x) SELECT * FROM gone",
        "SELECT x INTO tn_ro_copy FROM tn_ro_maint",
        "EXPLAIN ANALYZE DELETE FROM tn_ro_maint",
    ] {
        assert!(
            ro.execute(req(sql), &NullSink).await.is_err(),
            "`{sql}` ran on a read-only session"
        );
    }

    // And reading is untouched.
    for sql in [
        "SELECT count(*) FROM tn_ro_maint",
        "(SELECT 1) UNION ALL (SELECT 2)",
        "WITH t AS (SELECT x FROM tn_ro_maint) SELECT * FROM t",
        "TABLE tn_ro_maint",
        "VALUES (1), (2)",
        "SHOW server_version",
        "EXPLAIN SELECT * FROM tn_ro_maint",
        "EXPLAIN ANALYZE SELECT * FROM tn_ro_maint",
        "SET statement_timeout = 0",
        "BEGIN",
        "DECLARE c CURSOR FOR SELECT x FROM tn_ro_maint",
        "FETCH ALL FROM c",
        "CLOSE c",
        "COMMIT",
        "PREPARE tn_ro_p AS SELECT 1",
        "EXECUTE tn_ro_p",
        "DEALLOCATE tn_ro_p",
    ] {
        ro.execute(req(sql), &NullSink)
            .await
            .unwrap_or_else(|e| panic!("`{sql}` should run on a read-only session: {e:?}"));
    }

    // The monitor's cancel and terminate are not sent either.
    let pid = text_of(&first_row("SELECT pg_backend_pid()").await[0])
        .parse::<i32>()
        .unwrap();
    for terminate in [false, true] {
        let err = ro.admin_backend(pid, 0, terminate).await.unwrap_err();
        assert_eq!(err.category, ErrorCategory::Authorization);
    }

    // Both rows are still there.
    let n = first_row("SELECT count(*)::text FROM tn_ro_maint").await;
    assert_eq!(text_of(&n[0]), "2");
    rw.execute(req("DROP TABLE tn_ro_maint"), &NullSink)
        .await
        .unwrap();
}

/// A statement the server stops at `statement_timeout` is a timeout, and one
/// cancelled on request is a cancel. PostgreSQL gives both SQLSTATE 57014.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_statement_timeout_is_not_reported_as_a_cancel() {
    let mut session = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .unwrap();
    session
        .execute(req("SET statement_timeout = '50ms'"), &NullSink)
        .await
        .unwrap();
    let err = session
        .execute(req("SELECT pg_sleep(5)"), &NullSink)
        .await
        .unwrap_err();
    assert_eq!(err.category, ErrorCategory::StatementTimeout, "{err:?}");
    assert_eq!(err.native_code.as_deref(), Some("57014"));
    assert_eq!(err.title, "Statement timed out");

    // A cancel that was asked for is still a cancel.
    session
        .execute(req("SET statement_timeout = 0"), &NullSink)
        .await
        .unwrap();
    let handle = session.cancel_handle();
    let canceller = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        handle.cancel().await
    });
    let err = session
        .execute(req("SELECT pg_sleep(5)"), &NullSink)
        .await
        .unwrap_err();
    canceller.await.unwrap().unwrap();
    assert_eq!(err.category, ErrorCategory::Cancelled, "{err:?}");
}

fn limited(sql: impl Into<String>, row_limit: u64) -> QueryRequest {
    QueryRequest {
        row_limit,
        ..req(sql)
    }
}

/// A plain read past the limit stops at it on the server: the rows kept are
/// the first `row_limit`, the summary says there were more, and it is fast
/// because the other 980,000 rows are never produced.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_read_past_the_row_limit_stops_at_it() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let sink = CountingSink::default();
    let started = Instant::now();
    let summary = s
        .execute(
            limited("SELECT g FROM generate_series(1, 1000000) g", 20_000),
            &sink,
        )
        .await
        .unwrap();
    let took = started.elapsed();
    eprintln!("1,000,000-row select, row_limit 20,000: {took:?}");
    assert_eq!(summary.rows_returned, 20_000);
    assert!(summary.more_rows);
    assert_eq!(sink.rows.load(Ordering::SeqCst), 20_000);
    // The first 20,000 of the series, in order: 1 + … + 20,000.
    assert_eq!(sink.checksum.load(Ordering::SeqCst), 20_000 * 20_001 / 2);
    assert!(took < Duration::from_secs(2), "took {took:?}");
    // Our own transaction was ended.
    assert!(!s.server_in_transaction().await.unwrap());

    // The same statement without a limit still reads to the end.
    let sink = CountingSink::default();
    let started = Instant::now();
    let summary = s
        .execute(req("SELECT g FROM generate_series(1, 1000000) g"), &sink)
        .await
        .unwrap();
    eprintln!(
        "1,000,000-row select, no row_limit: {:?}",
        started.elapsed()
    );
    assert_eq!(summary.rows_returned, 1_000_000);
    assert!(!summary.more_rows);
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn at_or_under_the_row_limit_the_count_is_exact() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    for (n, limit) in [
        (20_000u64, 20_000u64),
        (19_999, 20_000),
        (0, 20_000),
        (1, 1),
    ] {
        let sink = CountingSink::default();
        let summary = s
            .execute(
                limited(format!("SELECT g FROM generate_series(1, {n}) g"), limit),
                &sink,
            )
            .await
            .unwrap();
        assert_eq!(summary.rows_returned, n, "n={n} limit={limit}");
        assert!(!summary.more_rows, "n={n} limit={limit}");
        assert_eq!(sink.rows.load(Ordering::SeqCst), n);
        assert_eq!(summary.rows_affected, Some(n));
    }
    // One over is "more", and only the limit is handed over.
    let sink = CountingSink::default();
    let summary = s
        .execute(limited("SELECT g FROM generate_series(1, 3) g", 2), &sink)
        .await
        .unwrap();
    assert_eq!((summary.rows_returned, summary.more_rows), (2, true));
    assert_eq!(sink.rows.load(Ordering::SeqCst), 2);
}

/// Inside the user's own transaction the cursor is declared and closed there:
/// the transaction stays open, sees its own uncommitted rows, and can still
/// be rolled back.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn inside_a_transaction_the_cursor_leaves_it_open_and_usable() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(
        req("CREATE TEMP TABLE cursor_txn AS SELECT g FROM generate_series(1, 50) g"),
        &NullSink,
    )
    .await
    .unwrap();
    for _ in 0..3 {
        let summary = s
            .execute(
                limited("SELECT g FROM cursor_txn ORDER BY g", 10),
                &NullSink,
            )
            .await
            .unwrap();
        assert_eq!((summary.rows_returned, summary.more_rows), (10, true));
        assert!(s.server_in_transaction().await.unwrap(), "still open");
    }
    // No cursor is left behind (the unnamed portal running this is listed too).
    let sink = CollectSink::default();
    s.execute(
        req("SELECT count(*)::int8 FROM pg_cursors WHERE name LIKE 'tuplenest_cursor_%'"),
        &sink,
    )
    .await
    .unwrap();
    assert_eq!(sink.rows.lock().unwrap()[0][0], CellValue::Int(0));
    // A failure inside the cursor aborts the transaction as the statement
    // itself would have, and ROLLBACK still ends it.
    let err = s
        .execute(
            limited("SELECT 1 / (g - 5) FROM cursor_txn", 100),
            &NullSink,
        )
        .await
        .unwrap_err();
    assert_eq!(err.native_code.as_deref(), Some("22012"), "{err:?}");
    assert!(s.server_in_transaction().await.unwrap());
    s.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    assert!(!s.server_in_transaction().await.unwrap());
    let gone = s
        .execute(limited("SELECT * FROM cursor_txn", 10), &NullSink)
        .await
        .unwrap_err();
    assert_eq!(gone.native_code.as_deref(), Some("42P01"), "rolled back");
}

/// A write is never cut short by the limit, RETURNING or not.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_write_with_returning_over_the_limit_runs_to_the_end() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.execute(req("CREATE TEMP TABLE cursor_write (g int)"), &NullSink)
        .await
        .unwrap();
    let summary = s
        .execute(
            limited(
                "INSERT INTO cursor_write SELECT g FROM generate_series(1, 500) g RETURNING g",
                100,
            ),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!(summary.rows_returned, 500);
    assert!(!summary.more_rows);
    assert_eq!(summary.rows_affected, Some(500));
    let summary = s
        .execute(
            limited(
                "WITH d AS (DELETE FROM cursor_write WHERE g > 200 RETURNING g) SELECT g FROM d",
                100,
            ),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!((summary.rows_returned, summary.more_rows), (300, false));
    let sink = CollectSink::default();
    s.execute(req("SELECT count(*)::int8 FROM cursor_write"), &sink)
        .await
        .unwrap();
    assert_eq!(sink.rows.lock().unwrap()[0][0], CellValue::Int(200));
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn parameters_and_money_go_through_the_cursor() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let sink = CollectSink::default();
    let summary = s
        .execute(
            QueryRequest {
                params: vec![ParamValue::Int(7), ParamValue::Text("x".into())],
                ..limited(
                    "SELECT g, $2::text || g, 1234.5::money FROM generate_series(1, 100) g \
                     WHERE g > $1::int",
                    5,
                )
            },
            &sink,
        )
        .await
        .unwrap();
    assert_eq!((summary.rows_returned, summary.more_rows), (5, true));
    let rows = sink.rows.lock().unwrap();
    assert_eq!(rows.len(), 5);
    assert_eq!(text_of(&rows[0][0]), "8");
    assert_eq!(text_of(&rows[0][1]), "x8");
    let money = text_of(&rows[0][2]);
    assert!(
        money.contains("1234.5") || money.contains("1,234.5"),
        "money keeps its scale: {money:?}"
    );
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_read_only_profile_reads_through_the_cursor_and_still_refuses_writes() {
    let mut s = PostgresDriver
        .connect_concrete(ConnectionConfig {
            read_only: true,
            ..test_config()
        })
        .await
        .unwrap();
    let summary = s
        .execute(
            limited("SELECT g FROM generate_series(1, 100) g", 10),
            &NullSink,
        )
        .await
        .unwrap();
    assert_eq!((summary.rows_returned, summary.more_rows), (10, true));
    let err = s
        .execute(limited("CREATE TEMP TABLE nope (a int)", 10), &NullSink)
        .await
        .unwrap_err();
    assert_eq!(err.category, ErrorCategory::Authorization, "{err:?}");
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn cancel_stops_a_running_fetch() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    for in_txn in [false, true] {
        if in_txn {
            s.execute(req("BEGIN"), &NullSink).await.unwrap();
        }
        let handle = s.cancel_handle();
        let canceller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            handle.cancel().await
        });
        let started = Instant::now();
        // The sleep runs while the FETCH produces its first row.
        let err = s
            .execute(
                limited("SELECT pg_sleep(30), g FROM generate_series(1, 3) g", 2),
                &NullSink,
            )
            .await
            .expect_err("must be cancelled");
        canceller.await.unwrap().unwrap();
        assert_eq!(err.category, ErrorCategory::Cancelled, "{err:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        // Outside a transaction ours was rolled back; inside, the user's is
        // aborted (as a cancelled statement aborts it) and still theirs.
        assert_eq!(s.server_in_transaction().await.unwrap(), in_txn);
        if in_txn {
            s.execute(req("ROLLBACK"), &NullSink).await.unwrap();
        }
        let summary = s.execute(limited("SELECT 1", 2), &NullSink).await.unwrap();
        assert_eq!(summary.rows_returned, 1, "the session is usable after");
    }
}

/// Users and roles: the role list shows login, superuser and membership,
/// and the privilege matrix counts a write granted through a group — the
/// case the page warns about.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn roles_and_their_table_privileges() {
    let mut session = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let tag = std::process::id();
    let (group, member, schema) = (
        format!("tn_ro_group_{tag}"),
        format!("tn_reporting_{tag}"),
        format!("tn_roles_{tag}"),
    );
    let setup = format!(
        "CREATE ROLE {group} NOLOGIN;
         CREATE ROLE {member} LOGIN IN ROLE {group};
         CREATE SCHEMA {schema};
         CREATE TABLE {schema}.customers (id int);
         CREATE TABLE {schema}.orders (id int);
         GRANT SELECT, UPDATE ON {schema}.customers TO {group};
         GRANT SELECT ON {schema}.orders TO {member}"
    );
    for stmt in setup.split(';').map(str::trim) {
        session.execute(req(stmt), &NullSink).await.unwrap();
    }

    let roles = session.list_roles().await.unwrap();
    let list = roles.as_array().unwrap();
    let found = list
        .iter()
        .find(|r| r["name"] == member.as_str())
        .expect("the new role is listed");
    assert_eq!(found["canLogin"], true);
    assert_eq!(found["superuser"], false);
    assert_eq!(found["memberOf"], serde_json::json!([group.clone()]));
    assert!(!list
        .iter()
        .any(|r| r["name"].as_str().unwrap().starts_with("pg_")));

    let privs = session
        .role_privileges(&member, Some(&schema))
        .await
        .unwrap();
    assert_eq!(privs["schema"], schema.as_str());
    let tables = privs["tables"].as_array().unwrap();
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0]["name"], "customers");
    assert_eq!(tables[0]["select"], true);
    assert_eq!(
        tables[0]["update"], true,
        "a grant through the group counts"
    );
    assert_eq!(tables[0]["insert"], false);
    assert_eq!(tables[1]["name"], "orders");
    assert_eq!(tables[1]["update"], false);

    // No schema: the session's current one.
    let current = session.role_privileges(&member, None).await.unwrap();
    assert!(current["schema"].as_str().is_some());

    // An unknown role is the server's error, not a panic.
    assert!(session
        .role_privileges("tn_no_such_role_x", Some(&schema))
        .await
        .is_err());

    let teardown = format!("DROP SCHEMA {schema} CASCADE; DROP ROLE {member}; DROP ROLE {group}");
    for stmt in teardown.split(';').map(str::trim) {
        session.execute(req(stmt), &NullSink).await.unwrap();
    }
}

/// Phase 2 safety verification, guarantee 2: a read-only profile is enforced
/// by the server, and a write cannot be hidden from it. Each statement here
/// is a write in disguise: behind a comment (nested ones included), inside a
/// CTE, or after a statement that tries to make the session or the
/// transaction read-write. None may change the table.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_refuses_writes_hidden_in_comments_ctes_and_mode_changes() {
    let mut rw = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS tn_p2_ro_hidden",
        "CREATE TABLE tn_p2_ro_hidden (x int)",
        "INSERT INTO tn_p2_ro_hidden VALUES (1)",
    ] {
        rw.execute(req(sql), &NullSink).await.unwrap();
    }

    let read_only = || async {
        let mut cfg = test_config();
        cfg.read_only = true;
        PostgresDriver
            .connect_concrete_with_password(cfg, None)
            .await
            .expect("connect")
    };

    // The session's default is the server's, not the app's idea of it.
    let mut ro = read_only().await;
    let shown = CollectSink::default();
    ro.execute(req("SHOW default_transaction_read_only"), &shown)
        .await
        .unwrap();
    assert_eq!(text_of(&shown.rows.lock().unwrap()[0][0]), "on");

    for sql in [
        "/* note */ INSERT INTO tn_p2_ro_hidden VALUES (2)",
        "-- note\nDELETE FROM tn_p2_ro_hidden",
        "/* a /* b */ c */ UPDATE tn_p2_ro_hidden SET x = 9",
        "WITH gone AS (DELETE FROM tn_p2_ro_hidden RETURNING x) SELECT * FROM gone",
        "/* x */ WITH w AS (UPDATE tn_p2_ro_hidden SET x = 9 RETURNING x) SELECT * FROM w",
        "-- x\nWITH w AS (INSERT INTO tn_p2_ro_hidden VALUES (3) RETURNING x) SELECT * FROM w",
        "WITH a AS (SELECT 1), b AS (DELETE FROM tn_p2_ro_hidden RETURNING x) SELECT * FROM b",
        "EXPLAIN ANALYZE WITH gone AS (DELETE FROM tn_p2_ro_hidden RETURNING x) SELECT * FROM gone",
        "DO $$ BEGIN DELETE FROM tn_p2_ro_hidden; END $$",
        "-- c\nDO $$ BEGIN DELETE FROM tn_p2_ro_hidden; END $$",
        "CALL tn_p2_no_such_procedure()",
    ] {
        assert!(
            ro.execute(req(sql), &NullSink).await.is_err(),
            "`{sql}` ran on a read-only session"
        );
    }
    drop(ro);

    // A change of mode, then a write the allowlist lets through (it starts
    // with WITH): the server must still refuse it. Each on a fresh session,
    // so one flip cannot mask another.
    for flip in [
        "RESET default_transaction_read_only",
        "SET SESSION default_transaction_read_only TO off",
        "SET default_transaction_read_only TO DEFAULT",
        "SET SESSION CHARACTERISTICS AS TRANSACTION ISOLATION LEVEL READ COMMITTED, READ WRITE",
        "/* c */ BEGIN READ WRITE",
        "BEGIN TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ WRITE",
        "START TRANSACTION READ WRITE",
    ] {
        let mut ro = read_only().await;
        let _ = ro.execute(req(flip), &NullSink).await;
        let write = ro
            .execute(
                req("WITH w AS (INSERT INTO tn_p2_ro_hidden VALUES (4) RETURNING x) SELECT * FROM w"),
                &NullSink,
            )
            .await;
        assert!(write.is_err(), "a write ran after `{flip}`");
        ro.execute(req("ROLLBACK"), &NullSink)
            .await
            .unwrap_or_else(|e| panic!("ROLLBACK refused after `{flip}`: {e:?}"));
    }

    // SET TRANSACTION is let through unchecked as the first statement of a
    // transaction; the statement after it is checked, and refused.
    let mut ro = read_only().await;
    ro.execute(req("BEGIN"), &NullSink).await.unwrap();
    let _ = ro
        .execute(req("SET TRANSACTION READ WRITE"), &NullSink)
        .await;
    assert!(
        ro.execute(
            req("WITH gone AS (DELETE FROM tn_p2_ro_hidden RETURNING x) SELECT * FROM gone"),
            &NullSink
        )
        .await
        .is_err(),
        "a write ran inside a transaction switched to READ WRITE"
    );
    ro.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    drop(ro);

    let left = CollectSink::default();
    rw.execute(
        req("SELECT count(*)::text, min(x)::text FROM tn_p2_ro_hidden"),
        &left,
    )
    .await
    .unwrap();
    let row = left.rows.lock().unwrap()[0].clone();
    assert_eq!(
        (text_of(&row[0]), text_of(&row[1])),
        ("1".into(), "1".into())
    );
    rw.execute(req("DROP TABLE tn_p2_ro_hidden"), &NullSink)
        .await
        .unwrap();
}

/// How many round trips one statement costs, counted through a proxy that
/// adds `RTT` to each: the best of a few runs, divided by `RTT`. Local work
/// is a millisecond or two, so the whole part of the quotient is the count.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires live PostgreSQL"]
async fn round_trips_per_statement_on_a_read_only_session() {
    const RTT: Duration = Duration::from_millis(100);
    // `before` runs first, unmeasured, on every attempt.
    async fn trips(
        s: &mut tuplenest_driver_postgres::PostgresSession,
        before: Option<&str>,
        sql: &str,
    ) -> u32 {
        let mut best = Duration::MAX;
        for _ in 0..3 {
            if let Some(b) = before {
                let _ = s.execute(req(b), &NullSink).await;
            }
            let started = Instant::now();
            s.execute(req(sql), &NullSink).await.unwrap();
            best = best.min(started.elapsed());
        }
        (best.as_secs_f64() / RTT.as_secs_f64()) as u32
    }

    let base = test_config();
    let port = support::latency_proxy(base.host.clone(), base.port, RTT).await;
    let through_proxy = |read_only: bool| {
        let mut c = base.clone();
        c.host = "127.0.0.1".into();
        c.port = port;
        c.read_only = read_only;
        c
    };
    let mut ro = PostgresDriver
        .connect_concrete_with_password(through_proxy(true), None)
        .await
        .expect("connect");
    let mut rw = PostgresDriver
        .connect_concrete_with_password(through_proxy(false), None)
        .await
        .expect("connect");

    // A read-write session: prepare, execute.
    assert_eq!(trips(&mut rw, None, "SELECT 1").await, 2);
    // A read-only session with its default in place: the check is answered
    // in the same round trip as the prepare, so it costs nothing extra.
    assert_eq!(trips(&mut ro, None, "SELECT 1").await, 2);
    // Inside a transaction (read-only, as the default makes it): the same.
    ro.execute(req("BEGIN"), &NullSink).await.unwrap();
    assert_eq!(trips(&mut ro, None, "SELECT 1").await, 2);
    ro.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    // Right after the default was flipped, outside a transaction: the server
    // is asked a second time, one round trip more.
    assert_eq!(
        trips(
            &mut ro,
            Some("SET default_transaction_read_only = off"),
            "SELECT 1"
        )
        .await,
        3
    );
    // Transaction ends are not checked: prepare, execute.
    assert_eq!(trips(&mut ro, Some("BEGIN"), "ROLLBACK").await, 2);
}

/// The one-round-trip check trusts a default that reads `on`. A transaction-
/// local `on` over a session `off` must not outlive the transaction, and a
/// read-write transaction must be refused with the check's own refusal before
/// the statement runs, even though its prepare was already sent.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn read_only_check_is_not_fooled_by_a_local_default() {
    let mut rw = PostgresDriver
        .connect_concrete_with_password(test_config(), None)
        .await
        .expect("connect");
    for sql in [
        "DROP TABLE IF EXISTS tn_ro_local",
        "CREATE TABLE tn_ro_local (x int)",
        "INSERT INTO tn_ro_local VALUES (1)",
    ] {
        rw.execute(req(sql), &NullSink).await.unwrap();
    }
    let mut cfg = test_config();
    cfg.read_only = true;
    let mut ro = PostgresDriver
        .connect_concrete_with_password(cfg, None)
        .await
        .expect("connect");
    let write = "WITH w AS (INSERT INTO tn_ro_local VALUES (2) RETURNING x) SELECT * FROM w";
    let split = "SELECT set_config('default_transaction_read_only', 'off', false), \
                        set_config('default_transaction_read_only', 'on', true)";

    // Session default off, this transaction's default on: the check reads
    // `on`, and the transaction is read-only anyway.
    ro.execute(req("BEGIN"), &NullSink).await.unwrap();
    ro.execute(req(split), &NullSink).await.unwrap();
    assert!(ro.execute(req(write), &NullSink).await.is_err());
    ro.execute(req("ROLLBACK"), &NullSink).await.unwrap();

    // The same, committed: the session's `off` is what is left afterwards.
    ro.execute(req("BEGIN"), &NullSink).await.unwrap();
    ro.execute(req(split), &NullSink).await.unwrap();
    ro.execute(req("COMMIT"), &NullSink).await.unwrap();
    assert!(
        ro.execute(req(write), &NullSink).await.is_err(),
        "a write ran after a transaction-local default ended"
    );
    let shown = CollectSink::default();
    ro.execute(req("SHOW default_transaction_read_only"), &shown)
        .await
        .unwrap();
    assert_eq!(text_of(&shown.rows.lock().unwrap()[0][0]), "on");

    // A read-write transaction: refused by the check, for a statement that
    // prepares cleanly and for one that does not.
    ro.execute(req("BEGIN READ WRITE"), &NullSink)
        .await
        .unwrap();
    for sql in [write, "SELECT 1", "SELECT FROM no_such_table_tn_ro_local"] {
        let err = ro
            .execute(req(sql), &NullSink)
            .await
            .expect_err("refused in a read-write transaction");
        assert_eq!(err.category, ErrorCategory::Authorization, "{sql}: {err:?}");
        assert!(
            err.title.contains("the open transaction is read-write"),
            "{sql}: {err:?}"
        );
    }
    ro.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    ro.execute(req("SELECT 1"), &NullSink).await.unwrap();

    let left = CollectSink::default();
    rw.execute(req("SELECT count(*)::text FROM tn_ro_local"), &left)
        .await
        .unwrap();
    assert_eq!(text_of(&left.rows.lock().unwrap()[0][0]), "1");
    rw.execute(req("DROP TABLE tn_ro_local"), &NullSink)
        .await
        .unwrap();
}

// ---------------------------------------------------------------------------
// Dry run: a write run and rolled back in one driver call.
// ---------------------------------------------------------------------------

/// Columns and rows of what a dry run returned.
#[derive(Default)]
struct DrySink {
    columns: Mutex<Vec<String>>,
    rows: Mutex<Vec<Vec<CellValue>>>,
}

#[async_trait]
impl BatchSink for DrySink {
    async fn deliver(&self, batch: RowBatch) -> Result<(), Box<DriverError>> {
        let mut cols = self.columns.lock().unwrap();
        if cols.is_empty() {
            *cols = batch.columns.iter().map(|c| c.name.clone()).collect();
        }
        self.rows.lock().unwrap().extend(batch.rows);
        Ok(())
    }
}

impl DrySink {
    /// Every row as integers, sorted.
    fn ints(&self) -> Vec<Vec<i64>> {
        let mut out: Vec<Vec<i64>> = self
            .rows
            .lock()
            .unwrap()
            .iter()
            .map(|r| {
                r.iter()
                    .map(|c| match c {
                        CellValue::Int(i) => *i,
                        other => panic!("not an integer: {other:?}"),
                    })
                    .collect()
            })
            .collect();
        out.sort();
        out
    }
}

fn dry(sql: &str, verb: DmlVerb, add_returning: bool) -> DryRunRequest {
    DryRunRequest {
        query: req(sql),
        verb,
        with_returning: add_returning.then(|| format!("{sql}\nRETURNING *")),
    }
}

/// A fresh table `name (id int8 primary key, x int8 not null)` holding
/// (1, 10), (2, 20), (3, 30), on its own connection.
async fn dry_table(name: &str) -> tuplenest_driver_postgres::PostgresSession {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    s.execute(
        req(format!("DROP TABLE IF EXISTS public.{name}")),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req(format!(
            "CREATE TABLE public.{name} (id int8 PRIMARY KEY, x int8 NOT NULL)"
        )),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req(format!(
            "INSERT INTO public.{name} VALUES (1, 10), (2, 20), (3, 30)"
        )),
        &NullSink,
    )
    .await
    .unwrap();
    s
}

/// The table's rows, as (id, x), in id order.
async fn table_rows(
    s: &mut tuplenest_driver_postgres::PostgresSession,
    name: &str,
) -> Vec<Vec<i64>> {
    let sink = DrySink::default();
    s.execute(
        req(format!("SELECT id, x FROM public.{name} ORDER BY id")),
        &sink,
    )
    .await
    .unwrap();
    sink.ints()
}

async fn drop_table(s: &mut tuplenest_driver_postgres::PostgresSession, name: &str) {
    s.execute(
        req(format!("DROP TABLE IF EXISTS public.{name}")),
        &NullSink,
    )
    .await
    .unwrap();
}

const UNCHANGED: [[i64; 2]; 3] = [[1, 10], [2, 20], [3, 30]];

fn unchanged() -> Vec<Vec<i64>> {
    UNCHANGED.iter().map(|r| r.to_vec()).collect()
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_counts_returns_the_rows_and_leaves_the_table_unchanged() {
    let t = "tn_dry_basic";
    let mut s = dry_table(t).await;

    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry(
                &format!("UPDATE public.{t} SET x = x + 1 WHERE id >= 2"),
                DmlVerb::Update,
                true,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.scope, DryRunScope::Transaction);
    assert_eq!(out.rows, DryRunRows::Added);
    assert_eq!(out.execution.rows_affected, Some(2));
    // UPDATE shows the new values.
    assert_eq!(sink.ints(), vec![vec![2, 21], vec![3, 31]]);
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(table_rows(&mut s, t).await, unchanged());

    // DELETE shows the rows that would be removed; INSERT the new ones.
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry(
                &format!("DELETE FROM public.{t} WHERE id <> 2"),
                DmlVerb::Delete,
                true,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(2));
    assert_eq!(sink.ints(), vec![vec![1, 10], vec![3, 30]]);
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry(
                &format!("INSERT INTO public.{t} VALUES (4, 40)"),
                DmlVerb::Insert,
                true,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(1));
    assert_eq!(sink.ints(), vec![vec![4, 40]]);
    assert_eq!(table_rows(&mut s, t).await, unchanged());
    assert!(!s.server_in_transaction().await.unwrap());
    drop_table(&mut s, t).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_fails_when_a_deferred_constraint_would_fail_at_commit() {
    let parent = "tn_dry_def_parent";
    let child = "tn_dry_def_child";
    let mut s = dry_table(parent).await;
    s.execute(
        req(format!("DROP TABLE IF EXISTS public.{child}")),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req(format!(
            "CREATE TABLE public.{child} (id int8 PRIMARY KEY, p int8 REFERENCES public.{parent}(id) \
             DEFERRABLE INITIALLY DEFERRED)"
        )),
        &NullSink,
    )
    .await
    .unwrap();
    s.execute(
        req(format!("INSERT INTO public.{child} VALUES (1, 2)")),
        &NullSink,
    )
    .await
    .unwrap();

    // Deleting the referenced row passes the statement itself; only COMMIT
    // would check the deferred foreign key. The dry run must say so.
    let err = s
        .dry_run(
            dry(
                &format!("DELETE FROM public.{parent} WHERE id = 2"),
                DmlVerb::Delete,
                true,
            ),
            &DrySink::default(),
        )
        .await
        .unwrap_err();
    assert!(err.explanation.contains("checked at COMMIT"), "{err:?}");
    // Rolled back all the same, and nothing left open.
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(table_rows(&mut s, parent).await, unchanged());

    // A row nothing references still dry-runs fine.
    let out = s
        .dry_run(
            dry(
                &format!("DELETE FROM public.{parent} WHERE id = 3"),
                DmlVerb::Delete,
                true,
            ),
            &DrySink::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(1));
    drop_table(&mut s, child).await;
    drop_table(&mut s, parent).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_gives_up_on_a_held_lock_instead_of_queueing() {
    let t = "tn_dry_lock";
    let mut s = dry_table(t).await;
    // Another session holds the row.
    let mut other = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    other.execute(req("BEGIN"), &NullSink).await.unwrap();
    other
        .execute(
            req(format!("SELECT * FROM public.{t} WHERE id = 1 FOR UPDATE")),
            &NullSink,
        )
        .await
        .unwrap();

    let started = Instant::now();
    let err = s
        .dry_run(
            dry(
                &format!("UPDATE public.{t} SET x = 0 WHERE id = 1"),
                DmlVerb::Update,
                true,
            ),
            &DrySink::default(),
        )
        .await
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "waited {:?}",
        started.elapsed()
    );
    assert!(
        format!("{err:?}").to_lowercase().contains("lock"),
        "not a lock timeout: {err:?}"
    );
    assert!(!s.server_in_transaction().await.unwrap());
    // The 5 s limit was LOCAL: the session's own setting is back.
    let sink = DrySink::default();
    s.execute(
        req("SELECT CASE WHEN current_setting('lock_timeout') = '0' THEN 1 ELSE 0 END"),
        &sink,
    )
    .await
    .unwrap();
    assert_eq!(sink.ints(), vec![vec![1]]);

    other.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    drop_table(&mut s, t).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_inside_a_transaction_rolls_back_only_its_savepoint() {
    let t = "tn_dry_savepoint";
    let mut s = dry_table(t).await;
    // A transaction the user typed BEGIN for, with work of their own in it.
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(
        req(format!("INSERT INTO public.{t} VALUES (4, 40)")),
        &NullSink,
    )
    .await
    .unwrap();

    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry(&format!("DELETE FROM public.{t}"), DmlVerb::Delete, true),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.scope, DryRunScope::Savepoint);
    assert_eq!(out.execution.rows_affected, Some(4));
    assert_eq!(sink.rows.lock().unwrap().len(), 4);

    // Still in the user's transaction, their insert still there.
    assert!(s.server_in_transaction().await.unwrap());
    let mut with_theirs = unchanged();
    with_theirs.push(vec![4, 40]);
    assert_eq!(table_rows(&mut s, t).await, with_theirs);
    s.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    assert_eq!(table_rows(&mut s, t).await, unchanged());
    drop_table(&mut s, t).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_that_fails_midway_still_rolls_back() {
    let t = "tn_dry_error";
    let mut s = dry_table(t).await;
    // Row 1 is changed, then row 2 breaks NOT NULL.
    let failing = format!("UPDATE public.{t} SET x = CASE WHEN id = 1 THEN 0 ELSE NULL END");
    let e = s
        .dry_run(dry(&failing, DmlVerb::Update, true), &DrySink::default())
        .await
        .unwrap_err();
    assert_eq!(e.native_code.as_deref(), Some("23502"), "{e:?}");
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(table_rows(&mut s, t).await, unchanged());

    // Inside the user's transaction: only the savepoint goes, and the
    // transaction is not left aborted by the error.
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(
        req(format!("INSERT INTO public.{t} VALUES (4, 40)")),
        &NullSink,
    )
    .await
    .unwrap();
    s.dry_run(dry(&failing, DmlVerb::Update, true), &DrySink::default())
        .await
        .unwrap_err();
    assert!(s.server_in_transaction().await.unwrap());
    let mut with_theirs = unchanged();
    with_theirs.push(vec![4, 40]);
    assert_eq!(table_rows(&mut s, t).await, with_theirs);
    s.execute(req("COMMIT"), &NullSink).await.unwrap();
    assert_eq!(table_rows(&mut s, t).await, with_theirs);
    drop_table(&mut s, t).await;
}

/// Updates rows 1 and 2 at once, then sleeps on row 3: a cancel lands with
/// two rows already changed.
fn slow_update(t: &str) -> String {
    format!(
        "UPDATE public.{t} SET x = x + 1 + \
         (SELECT 0 FROM pg_sleep(CASE WHEN {t}.id = 3 THEN 30 ELSE 0 END))"
    )
}

async fn cancel_soon(
    s: &tuplenest_driver_postgres::PostgresSession,
) -> tokio::task::JoinHandle<()> {
    let handle = s.cancel_handle();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        handle.cancel().await.unwrap();
    })
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_cancelled_dry_run_is_rolled_back() {
    let t = "tn_dry_cancel";
    let mut s = dry_table(t).await;
    let canceller = cancel_soon(&s).await;
    let started = Instant::now();
    let e = s
        .dry_run(
            dry(&slow_update(t), DmlVerb::Update, true),
            &DrySink::default(),
        )
        .await
        .unwrap_err();
    canceller.await.unwrap();
    assert_eq!(e.category, ErrorCategory::Cancelled, "{e:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(table_rows(&mut s, t).await, unchanged());

    // In the user's transaction, the cancel undoes the dry run and nothing else.
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(
        req(format!("INSERT INTO public.{t} VALUES (4, 40)")),
        &NullSink,
    )
    .await
    .unwrap();
    let canceller = cancel_soon(&s).await;
    let e = s
        .dry_run(
            dry(&slow_update(t), DmlVerb::Update, true),
            &DrySink::default(),
        )
        .await
        .unwrap_err();
    canceller.await.unwrap();
    assert_eq!(e.category, ErrorCategory::Cancelled, "{e:?}");
    assert!(s.server_in_transaction().await.unwrap());
    let mut with_theirs = unchanged();
    with_theirs.push(vec![4, 40]);
    assert_eq!(table_rows(&mut s, t).await, with_theirs);
    s.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    drop_table(&mut s, t).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_leaves_a_statements_own_returning_unchanged() {
    let t = "tn_dry_own_returning";
    let mut s = dry_table(t).await;
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry(
                &format!("UPDATE public.{t} SET x = x * 2 WHERE id = 3 RETURNING x AS doubled"),
                DmlVerb::Update,
                false,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.rows, DryRunRows::Own);
    assert_eq!(*sink.columns.lock().unwrap(), vec!["doubled".to_string()]);
    assert_eq!(sink.ints(), vec![vec![60]]);
    assert_eq!(table_rows(&mut s, t).await, unchanged());
    drop_table(&mut s, t).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn merge_is_dry_run_with_rows_from_pg17_and_the_count_before() {
    let t = "tn_dry_merge";
    let mut s = dry_table(t).await;
    let merge = format!(
        "MERGE INTO public.{t} AS d USING (VALUES (2::int8, 0::int8), (5, 50)) AS v(id, x) \
         ON d.id = v.id \
         WHEN MATCHED THEN UPDATE SET x = v.x \
         WHEN NOT MATCHED THEN INSERT VALUES (v.id, v.x)"
    );
    let version = s.server_version_num();
    if version < 150_000 {
        // No MERGE at all before 15: refused by the server, and still undone.
        let e = s
            .dry_run(dry(&merge, DmlVerb::Merge, true), &DrySink::default())
            .await
            .unwrap_err();
        assert_eq!(e.native_code.as_deref(), Some("42601"), "{e:?}");
        assert!(!s.server_in_transaction().await.unwrap());
        drop_table(&mut s, t).await;
        return;
    }
    let sink = DrySink::default();
    let out = s
        .dry_run(dry(&merge, DmlVerb::Merge, true), &sink)
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(2));
    if tuplenest_driver_postgres::merge_can_return(version) {
        assert_eq!(out.rows, DryRunRows::Added);
        // `RETURNING *` on MERGE is the target's columns, then the source's.
        assert_eq!(sink.ints(), vec![vec![2, 0, 2, 0], vec![5, 50, 5, 50]]);
    } else {
        assert_eq!(out.rows, DryRunRows::CountOnly);
        assert!(sink.rows.lock().unwrap().is_empty());
    }
    assert_eq!(table_rows(&mut s, t).await, unchanged());

    // Before 17 the RETURNING is not added: the count only, still undone.
    s.pretend_server_version_num(160_000);
    let sink = DrySink::default();
    let out = s
        .dry_run(dry(&merge, DmlVerb::Merge, true), &sink)
        .await
        .unwrap();
    assert_eq!(out.rows, DryRunRows::CountOnly);
    assert_eq!(out.execution.rows_affected, Some(2));
    assert!(sink.rows.lock().unwrap().is_empty());
    assert!(sink.columns.lock().unwrap().is_empty());
    assert_eq!(table_rows(&mut s, t).await, unchanged());
    assert!(!s.server_in_transaction().await.unwrap());
    drop_table(&mut s, t).await;
}

#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn dry_run_is_refused_on_read_only_and_in_a_failed_transaction() {
    let t = "tn_dry_refused";
    let mut s = dry_table(t).await;

    let mut cfg = test_config();
    cfg.read_only = true;
    let mut ro = PostgresDriver.connect_concrete(cfg).await.unwrap();
    let e = ro
        .dry_run(
            dry(&format!("DELETE FROM public.{t}"), DmlVerb::Delete, true),
            &DrySink::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.category, ErrorCategory::Authorization);

    // A transaction that has already failed takes no savepoint.
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(req("SELECT 1/0"), &NullSink).await.unwrap_err();
    let e = s
        .dry_run(
            dry(&format!("DELETE FROM public.{t}"), DmlVerb::Delete, true),
            &DrySink::default(),
        )
        .await
        .unwrap_err();
    assert!(e.title.contains("already failed"), "{e:?}");
    s.execute(req("ROLLBACK"), &NullSink).await.unwrap();
    assert_eq!(table_rows(&mut s, t).await, unchanged());
    drop_table(&mut s, t).await;
}

/// The schema's own objects are found through `pg_depend` rather than a
/// read of the whole catalog. Every kind the explorer lists must still be
/// there, and an object moved to another schema must follow it.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn schema_listings_find_every_kind_and_follow_moved_objects() {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    let run = |sql: &'static str| req(sql);
    for sql in [
        "DROP SCHEMA IF EXISTS tn_lazy_a CASCADE",
        "DROP SCHEMA IF EXISTS tn_lazy_b CASCADE",
        "CREATE SCHEMA tn_lazy_a",
        "CREATE SCHEMA tn_lazy_b",
        "CREATE TABLE tn_lazy_a.t (id int)",
        "CREATE VIEW tn_lazy_a.v AS SELECT 1 AS a",
        "CREATE MATERIALIZED VIEW tn_lazy_a.mv AS SELECT 1 AS a",
        "CREATE SEQUENCE tn_lazy_a.seq",
        "CREATE TABLE tn_lazy_a.parted (k int) PARTITION BY RANGE (k)",
        "CREATE TABLE tn_lazy_a.parted_1 PARTITION OF tn_lazy_a.parted FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE tn_lazy_a.moved (id int)",
        "ALTER TABLE tn_lazy_a.moved SET SCHEMA tn_lazy_b",
        "CREATE TYPE tn_lazy_a.mood AS ENUM ('a', 'b')",
        "CREATE DOMAIN tn_lazy_a.pos AS int CHECK (VALUE > 0)",
        "CREATE TYPE tn_lazy_a.pair AS (a int, b int)",
        "CREATE TYPE tn_lazy_a.moved_t AS ENUM ('z')",
        "ALTER TYPE tn_lazy_a.moved_t SET SCHEMA tn_lazy_b",
        "CREATE FUNCTION tn_lazy_a.f(int) RETURNS int LANGUAGE sql AS 'select $1'",
        "CREATE PROCEDURE tn_lazy_a.p() LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION tn_lazy_a.moved_f() RETURNS int LANGUAGE sql AS 'select 1'",
        "ALTER FUNCTION tn_lazy_a.moved_f() SET SCHEMA tn_lazy_b",
    ] {
        s.execute(run(sql), &NullSink).await.unwrap();
    }
    let names = |payload: serde_json::Value| -> Vec<String> {
        let mut v: Vec<String> = payload
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["name"].as_str().unwrap().to_string())
            .collect();
        v.sort();
        v
    };
    let objects = |schema: &str| MetadataRequest::ListObjects {
        schema: schema.into(),
    };
    let types = |schema: &str| MetadataRequest::ListTypes {
        schema: schema.into(),
    };
    let routines = |schema: &str| MetadataRequest::ListRoutines {
        schema: schema.into(),
    };

    // A partition is reached through its parent, so parted_1 is not listed.
    let a = names(s.metadata(objects("tn_lazy_a")).await.unwrap().payload);
    assert_eq!(a, ["mv", "parted", "seq", "t", "v"]);
    let b = names(s.metadata(objects("tn_lazy_b")).await.unwrap().payload);
    assert_eq!(b, ["moved"]);

    let a = names(s.metadata(types("tn_lazy_a")).await.unwrap().payload);
    assert_eq!(a, ["mood", "pair", "pos"]);
    let b = names(s.metadata(types("tn_lazy_b")).await.unwrap().payload);
    assert_eq!(b, ["moved_t"]);

    let a = names(s.metadata(routines("tn_lazy_a")).await.unwrap().payload);
    assert_eq!(a, ["f", "p"]);
    let b = names(s.metadata(routines("tn_lazy_b")).await.unwrap().payload);
    assert_eq!(b, ["moved_f"]);

    // A schema that does not exist lists nothing, rather than failing.
    assert!(names(s.metadata(objects("tn_lazy_none")).await.unwrap().payload).is_empty());

    for sql in [
        "DROP SCHEMA tn_lazy_a CASCADE",
        "DROP SCHEMA tn_lazy_b CASCADE",
    ] {
        s.execute(run(sql), &NullSink).await.unwrap();
    }
}

fn dry_limited(sql: &str, verb: DmlVerb, add_returning: bool, preview: u64) -> DryRunRequest {
    let mut r = dry(sql, verb, add_returning);
    r.query.row_limit = preview;
    r
}

/// A table of `n` rows (id 1..n, x = id * 10), on its own connection.
async fn dry_big_table(name: &str, n: i64) -> tuplenest_driver_postgres::PostgresSession {
    let mut s = PostgresDriver
        .connect_concrete(test_config())
        .await
        .unwrap();
    for sql in [
        format!("DROP TABLE IF EXISTS public.{name}"),
        format!("CREATE TABLE public.{name} (id int8 PRIMARY KEY, x int8 NOT NULL)"),
        format!("INSERT INTO public.{name} SELECT g, g * 10 FROM generate_series(1, {n}) g"),
    ] {
        s.execute(req(sql), &NullSink).await.unwrap();
    }
    s
}

async fn count_rows(s: &mut tuplenest_driver_postgres::PostgresSession, sql: &str) -> i64 {
    let sink = DrySink::default();
    s.execute(req(sql), &sink).await.unwrap();
    sink.ints()[0][0]
}

/// The preview is limited on the server, and the count is still every row.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_limited_dry_run_counts_every_row_but_returns_only_the_preview() {
    let t = "tn_dry_limited";
    let mut s = dry_big_table(t, 5_000).await;

    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry_limited(
                &format!("UPDATE public.{t} SET x = x + 1 WHERE id > 1000"),
                DmlVerb::Update,
                true,
                100,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(4_000));
    assert_eq!(out.execution.rows_returned, 4_000);
    assert!(!out.execution.more_rows);
    // Only the preview came back, with the table's own columns only.
    assert_eq!(sink.rows.lock().unwrap().len(), 100);
    assert_eq!(*sink.columns.lock().unwrap(), ["id", "x"]);
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(
        count_rows(
            &mut s,
            &format!("SELECT sum(x)::int8 FROM public.{t} WHERE id > 1000")
        )
        .await,
        (1001..=5000).map(|i: i64| i * 10).sum::<i64>()
    );

    // Its own RETURNING: limited too, its own columns kept.
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry_limited(
                &format!("DELETE FROM public.{t} WHERE id <= 300 RETURNING id"),
                DmlVerb::Delete,
                false,
                100,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(300));
    assert_eq!(sink.rows.lock().unwrap().len(), 100);
    assert_eq!(*sink.columns.lock().unwrap(), ["id"]);

    // No rows: a count of 0, not a failure.
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry_limited(
                &format!("DELETE FROM public.{t} WHERE id < 0"),
                DmlVerb::Delete,
                true,
                100,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(0));
    assert!(sink.rows.lock().unwrap().is_empty());

    // A statement with a WITH of its own runs as written: every row counted.
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry_limited(
                &format!("WITH k AS (SELECT id FROM public.{t} WHERE id <= 250) DELETE FROM public.{t} USING k WHERE {t}.id = k.id"),
                DmlVerb::Delete,
                true,
                100,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(250));

    // Comments and a quoted identifier (the app trims a trailing `;` first:
    // see `dry_run_shape`).
    s.execute(
        req(r#"ALTER TABLE public.tn_dry_limited ADD COLUMN "Odd Name" int DEFAULT 1"#),
        &NullSink,
    )
    .await
    .unwrap();
    let sink = DrySink::default();
    let out = s
        .dry_run(
            dry_limited(
                "/* lead */ UPDATE public.tn_dry_limited SET \"Odd Name\" = 2 -- a; comment\n WHERE id <= 120",
                DmlVerb::Update,
                true,
                100,
            ),
            &sink,
        )
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(120));
    assert_eq!(
        count_rows(
            &mut s,
            r#"SELECT count(*) FROM public.tn_dry_limited WHERE "Odd Name" = 2"#
        )
        .await,
        0
    );

    drop_table(&mut s, t).await;
}

/// After a dry run whose rollback could not be confirmed, nothing but a
/// ROLLBACK runs, and COMMIT is refused.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn an_unresolved_dry_run_allows_only_a_rollback() {
    let t = "tn_dry_unresolved";
    let mut s = dry_table(t).await;
    // The state a failed rollback leaves: a write in an open transaction.
    s.execute(req("BEGIN"), &NullSink).await.unwrap();
    s.execute(
        req(format!("DELETE FROM public.{t} WHERE id = 1")),
        &NullSink,
    )
    .await
    .unwrap();
    s.mark_dry_run_unresolved_for_test();

    let refused = |r: Result<_, Box<DriverError>>| {
        let e = r.expect_err("refused");
        assert!(e.title.contains("not rolled back"), "{e:?}");
    };
    refused(s.commit().await.map(|_| ()));
    refused(s.execute(req("COMMIT"), &NullSink).await.map(|_| ()));
    refused(s.execute(req("SELECT 1"), &NullSink).await.map(|_| ()));
    refused(
        s.execute(req("ROLLBACK TO SAVEPOINT x"), &NullSink)
            .await
            .map(|_| ()),
    );
    refused(s.begin(TransactionOptions::default()).await.map(|_| ()));
    refused(
        s.dry_run(
            dry(&format!("DELETE FROM public.{t}"), DmlVerb::Delete, true),
            &DrySink::default(),
        )
        .await
        .map(|_| ()),
    );
    // Still in the transaction, the write not committed.
    assert!(s.server_in_transaction().await.unwrap());

    // ROLLBACK ends it, and the session works again.
    s.execute(req("rollback"), &NullSink).await.unwrap();
    assert!(!s.server_in_transaction().await.unwrap());
    assert_eq!(table_rows(&mut s, t).await, unchanged());
    s.execute(req("SELECT 1"), &NullSink).await.unwrap();
    drop_table(&mut s, t).await;
}

/// MERGE (from PostgreSQL 15) can return rows from 17, so its preview is
/// limited there too; on 15 and 16 it is a count only, as before.
#[tokio::test]
#[ignore = "requires live PostgreSQL"]
async fn a_limited_merge_dry_run_counts_every_row_from_pg17() {
    let t = "tn_dry_limited_merge";
    let mut s = dry_big_table(t, 500).await;
    let v = count_rows(&mut s, "SELECT current_setting('server_version_num')::int8").await;
    if v < 150_000 {
        // MERGE arrived in PostgreSQL 15.
        drop_table(&mut s, t).await;
        return;
    }
    let sql = format!(
        "MERGE INTO public.{t} AS d USING (SELECT g AS id FROM generate_series(1, 600) g) AS s \
         ON d.id = s.id \
         WHEN MATCHED THEN UPDATE SET x = d.x + 1 \
         WHEN NOT MATCHED THEN INSERT VALUES (s.id, 0)"
    );
    let sink = DrySink::default();
    let out = s
        .dry_run(dry_limited(&sql, DmlVerb::Merge, v >= 170_000, 50), &sink)
        .await
        .unwrap();
    assert_eq!(out.execution.rows_affected, Some(600));
    if v >= 170_000 {
        assert_eq!(sink.rows.lock().unwrap().len(), 50);
        // MERGE's RETURNING * is the source's columns, then the target's.
        assert_eq!(*sink.columns.lock().unwrap(), ["id", "id", "x"]);
    }
    assert_eq!(
        count_rows(&mut s, &format!("SELECT count(*) FROM public.{t}")).await,
        500
    );
    drop_table(&mut s, t).await;
}

/// When the server session `pid` started, as the monitor reports it.
async fn backend_started(s: &tuplenest_driver_postgres::PostgresSession, pid: i32) -> i64 {
    let activity = s
        .metadata(MetadataRequest::ServerActivity)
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
