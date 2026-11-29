//! The explorer's metadata requests, answered from `sqlite_schema` and the
//! table-valued pragmas. Payload shapes are the PostgreSQL driver's, so the
//! UI renders them without knowing which engine it is talking to.
//!
//! Every name is bound as a parameter. The one place an identifier has to be
//! spliced (`"<schema>".sqlite_schema`) is checked against the open schemas
//! first and quoted.

use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use tuplenest_driver_api::{
    DictCheck, DictColumn, DictForeignKey, DictIndex, DictKey, DictTable, DriverError,
    ErrorCategory, MetadataRequest,
};

use crate::error::normalize;

type Res<T> = Result<T, Box<DriverError>>;

/// `main` and every attached database, in attach order. `temp` is left out:
/// it is per-connection scratch, not part of the file.
pub fn schemas(conn: &Connection) -> Res<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_database_list WHERE name <> 'temp' ORDER BY seq")
        .map_err(normalize)?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    Ok(rows)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `"<schema>"`, once it is known to be an open schema.
fn schema_ident(conn: &Connection, schema: &str) -> Res<String> {
    let open: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_database_list WHERE name = ?1)",
            [schema],
            |r| r.get(0),
        )
        .map_err(normalize)?;
    if !open {
        return Err(DriverError::new(
            ErrorCategory::SchemaMissing,
            format!("No database named {schema} is open on this connection"),
        )
        .into());
    }
    Ok(quote_ident(schema))
}

/// One table's `pragma_table_list` row: (type, without_rowid, strict).
/// The argument makes the pragma report only tables of that name (matched
/// without regard to case, hence `name = ?2` as well); without it, the
/// pragma builds a row for every table in every schema before the WHERE
/// clause sees one.
fn table_kind(conn: &Connection, schema: &str, name: &str) -> Res<Option<(String, bool, bool)>> {
    conn.query_row(
        "SELECT type, wr, strict FROM pragma_table_list(?2) WHERE schema = ?1 AND name = ?2",
        params![schema, name],
        |r| {
            Ok((
                r.get(0)?,
                r.get::<_, i64>(1)? != 0,
                r.get::<_, i64>(2)? != 0,
            ))
        },
    )
    .optional()
    .map_err(normalize)
}

fn object_sql(conn: &Connection, schema: &str, name: &str) -> Res<Option<String>> {
    let ident = schema_ident(conn, schema)?;
    conn.query_row(
        &format!("SELECT sql FROM {ident}.sqlite_schema WHERE name = ?1"),
        [name],
        |r| r.get::<_, Option<String>>(0),
    )
    .optional()
    .map(Option::flatten)
    .map_err(normalize)
}

fn list_objects(conn: &Connection, schema: &str) -> Res<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type FROM pragma_table_list
             WHERE schema = ?1 AND type IN ('table', 'view', 'virtual')
               AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
             ORDER BY name",
        )
        .map_err(normalize)?;
    let rows = stmt
        .query_map([schema], |r| {
            let kind: String = r.get(1)?;
            Ok(json!({
                "name": r.get::<_, String>(0)?,
                "kind": if kind == "view" { "view" } else { "table" },
                "comment": Value::Null,
                "isPartitioned": false,
                "partitionCount": 0,
            }))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    Ok(Value::Array(rows))
}

/// The name a rowid table's implicit key answers to in a query: `rowid`,
/// unless a real column took that name (then `_rowid_`, then `oid`).
fn rowid_alias(columns: &[Value]) -> Option<&'static str> {
    ["rowid", "_rowid_", "oid"].into_iter().find(|alias| {
        !columns.iter().any(|c| {
            c["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(alias))
        })
    })
}

fn describe(conn: &Connection, schema: &str, name: &str) -> Res<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type, \"notnull\", pk, hidden
             FROM pragma_table_xinfo(?1, ?2) WHERE hidden <> 1 ORDER BY cid",
        )
        .map_err(normalize)?;
    let mut columns: Vec<Value> = stmt
        .query_map(params![name, schema], |r| {
            Ok(json!({
                "name": r.get::<_, String>(0)?,
                "dbType": r.get::<_, String>(1)?,
                "nullable": r.get::<_, i64>(2)? == 0,
                "primaryKey": r.get::<_, i64>(3)? > 0,
                "comment": Value::Null,
                // 2 and 3: VIRTUAL and STORED generated columns. SQLite
                // refuses an UPDATE of either, so neither is offered.
                "generated": r.get::<_, i64>(4)? >= 2,
            }))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    if columns.is_empty() {
        return Err(DriverError::new(
            ErrorCategory::Configuration,
            format!("Relation {schema}.{name} not found"),
        )
        .into());
    }
    /*
     * A rowid table with no declared key still has one: its rowid. Reported
     * as a key column the server computes, so the grid can edit rows of
     * `SELECT rowid, * FROM t` by it (and says to add it otherwise), and
     * never offers the rowid itself for editing. A WITHOUT ROWID table
     * always has a declared PRIMARY KEY, and a view has neither.
     */
    let has_key = columns.iter().any(|c| c["primaryKey"] == true);
    if let Some(("table", false, _)) = table_kind(conn, schema, name)?
        .as_ref()
        .map(|(t, wr, s)| (t.as_str(), *wr, *s))
    {
        if !has_key {
            if let Some(alias) = rowid_alias(&columns) {
                columns.insert(
                    0,
                    json!({
                        "name": alias,
                        "dbType": "INTEGER",
                        "nullable": false,
                        "primaryKey": true,
                        "comment": "implicit rowid",
                        "generated": true,
                    }),
                );
            }
        }
    }
    let indexes = index_rows(conn, schema, name)?
        .into_iter()
        .map(|i| json!({"name": i["name"], "def": i["definition"]}))
        .collect::<Vec<_>>();
    Ok(json!({
        "columns": columns,
        "indexes": indexes,
        "rowsEstimate": Value::Null,
        "totalSize": Value::Null,
        "comment": Value::Null,
    }))
}

fn index_rows(conn: &Connection, schema: &str, table: &str) -> Res<Vec<Value>> {
    let mut stmt = conn
        .prepare(
            "SELECT name, \"unique\", origin FROM pragma_index_list(?1, ?2) ORDER BY origin = 'pk' DESC, name",
        )
        .map_err(normalize)?;
    let found: Vec<(String, bool, String)> = stmt
        .query_map(params![table, schema], |r| {
            Ok((r.get(0)?, r.get::<_, i64>(1)? != 0, r.get(2)?))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    // `sqlite_schema` has no index on name, so every lookup in it is a scan
    // of the whole schema: read the SQL of all of this table's indexes in
    // one. (Identifiers compare case-insensitively, ASCII only, as NOCASE.)
    let mut sql: Vec<(String, Option<String>)> = Vec::new();
    if !found.is_empty() {
        let ident = schema_ident(conn, schema)?;
        let mut stmt = conn
            .prepare(&format!(
                "SELECT name, sql FROM {ident}.sqlite_schema
                 WHERE type = 'index' AND tbl_name = ?1 COLLATE NOCASE"
            ))
            .map_err(normalize)?;
        sql = stmt
            .query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(normalize)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(normalize)?;
    }
    let mut out = Vec::with_capacity(found.len());
    for (name, unique, origin) in found {
        // An automatic index (for a PRIMARY KEY or UNIQUE clause) has no SQL
        // of its own: say what made it.
        let definition = sql
            .iter()
            .find(|(n, _)| *n == name)
            .and_then(|(_, s)| s.clone())
            .unwrap_or_else(|| match origin.as_str() {
                "pk" => format!("PRIMARY KEY of {table} (automatic)"),
                "u" => format!("UNIQUE constraint of {table} (automatic)"),
                _ => format!("index on {table}"),
            });
        out.push(json!({
            "name": name,
            "definition": definition,
            "isUnique": unique,
            "isPrimary": origin == "pk",
            // Size and usage counters are PostgreSQL statistics SQLite does
            // not keep; null rather than a zero that reads as "never used".
            "bytes": Value::Null,
            "scans": Value::Null,
            "isValid": true,
        }));
    }
    Ok(out)
}

fn foreign_keys(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Res<Vec<(i64, String, String, String)>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, \"table\", \"from\", \"to\" FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
        )
        .map_err(normalize)?;
    let rows = stmt
        .query_map(params![table, schema], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get::<_, Option<String>>(3)?.unwrap_or_default(),
            ))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    Ok(rows)
}

fn constraints(conn: &Connection, schema: &str, table: &str) -> Res<Value> {
    let mut out = Vec::new();
    let pk: Vec<String> = {
        let mut stmt = conn
            .prepare("SELECT name FROM pragma_table_info(?1, ?2) WHERE pk > 0 ORDER BY pk")
            .map_err(normalize)?;
        let rows = stmt
            .query_map(params![table, schema], |r| r.get(0))
            .map_err(normalize)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(normalize)?;
        rows
    };
    if !pk.is_empty() {
        out.push(json!({
            "name": format!("{table}_pkey"),
            "kind": "primary key",
            "definition": format!("PRIMARY KEY ({})", pk.join(", ")),
            "isValid": true,
        }));
    }
    let fks = foreign_keys(conn, schema, table)?;
    let mut ids: Vec<i64> = fks.iter().map(|f| f.0).collect();
    ids.dedup();
    for id in ids {
        let parts: Vec<_> = fks.iter().filter(|f| f.0 == id).collect();
        let from: Vec<&str> = parts.iter().map(|f| f.2.as_str()).collect();
        let to: Vec<&str> = parts.iter().map(|f| f.3.as_str()).collect();
        out.push(json!({
            "name": format!("{table}_fk_{id}"),
            "kind": "foreign key",
            "definition": format!(
                "FOREIGN KEY ({}) REFERENCES {}({})",
                from.join(", "),
                parts[0].1,
                to.join(", ")
            ),
            "isValid": true,
        }));
    }
    for idx in index_rows(conn, schema, table)? {
        if idx["isUnique"] == true && idx["isPrimary"] != true {
            out.push(json!({
                "name": idx["name"],
                "kind": "unique",
                "definition": idx["definition"],
                "isValid": true,
            }));
        }
    }
    Ok(Value::Array(out))
}

/// Every table's foreign keys, one row per key (its first column, `seq` 0).
/// Necessarily a visit of every table, but in one statement: preparing and
/// running a separate `pragma_foreign_key_list` query per table cost several
/// times as much.
fn relationships(conn: &Connection, schema: &str) -> Res<Value> {
    let mut stmt = conn
        .prepare(
            "SELECT t.name, f.id, f.\"table\"
             FROM pragma_table_list t, pragma_foreign_key_list(t.name, t.schema) f
             WHERE t.schema = ?1 AND t.type = 'table'
               AND t.name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND f.seq = 0
             ORDER BY t.name, f.id",
        )
        .map_err(normalize)?;
    let out = stmt
        .query_map([schema], |r| {
            let table: String = r.get(0)?;
            let id: i64 = r.get(1)?;
            let target: String = r.get(2)?;
            Ok(json!({"name": format!("{table}_fk_{id}"), "from": table, "to": target}))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    Ok(Value::Array(out))
}

fn search(conn: &Connection, term: &str, limit: i64) -> Res<Value> {
    let pat = format!(
        "%{}%",
        term.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let mut items = Vec::new();
    for schema in schemas(conn)? {
        let mut stmt = conn
            .prepare(
                "SELECT t.name, CASE t.type WHEN 'view' THEN 'view' ELSE 'table' END, NULL
                 FROM pragma_table_list t
                 WHERE t.schema = ?1 AND t.type IN ('table','view','virtual')
                   AND t.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                   AND t.name LIKE ?2 ESCAPE '\\'
                 UNION ALL
                 SELECT t.name, 'column', c.name
                 FROM pragma_table_list t, pragma_table_info(t.name, t.schema) c
                 WHERE t.schema = ?1 AND t.type IN ('table','view')
                   AND t.name NOT LIKE 'sqlite\\_%' ESCAPE '\\'
                   AND c.name LIKE ?2 ESCAPE '\\'
                 ORDER BY 2, 1 LIMIT ?3",
            )
            .map_err(normalize)?;
        let rows = stmt
            .query_map(params![schema, pat, limit], |r| {
                Ok(json!({
                    "schema": schema,
                    "name": r.get::<_, String>(0)?,
                    "kind": r.get::<_, String>(1)?,
                    "column": r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                }))
            })
            .map_err(normalize)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(normalize)?;
        items.extend(rows);
    }
    let truncated = items.len() as i64 >= limit;
    items.truncate(limit.max(0) as usize);
    Ok(json!({ "items": items, "truncated": truncated }))
}

fn details(conn: &Connection, schema: &str, name: &str, kind: &str) -> Res<Value> {
    let sql = object_sql(conn, schema, name)?;
    let mut about = vec![("Database", schema.to_string())];
    if let Some((t, wr, strict)) = table_kind(conn, schema, name)? {
        about.push(("Type", t));
        if wr {
            about.push(("Storage", "WITHOUT ROWID".into()));
        }
        if strict {
            about.push(("Typing", "STRICT".into()));
        }
    }
    let rows = |pairs: Vec<(&str, String)>| {
        pairs
            .into_iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| json!({"k": k, "v": v}))
            .collect::<Vec<_>>()
    };
    let mut sections = vec![json!({"label": "About", "rows": rows(about)})];
    if let Some(sql) = sql {
        sections.push(json!({"label": "Definition", "rows": rows(vec![("SQL", sql)])}));
    }
    Ok(json!({ "title": name, "kind": kind, "sections": sections }))
}

/*
 * The data dictionary export: the structure of some tables and views, read
 * from the pragmas and `sqlite_schema` only. No table is scanned. The row
 * estimate is what `ANALYZE` left in `sqlite_stat1`, if it was ever run;
 * SQLite keeps no size per table, so there is none.
 *
 * SQLite exposes no CHECK constraints through its pragmas, so they are read
 * from the table's own CREATE statement (`check_constraints`). It has no
 * comments, and does not name primary keys or unique constraints.
 */
pub fn dictionary_tables(conn: &Connection, schema: &str, names: &[String]) -> Res<Vec<DictTable>> {
    let ident = schema_ident(conn, schema)?;
    let has_stats: bool = conn
        .query_row(
            &format!(
                "SELECT EXISTS (SELECT 1 FROM {ident}.sqlite_schema
                 WHERE type = 'table' AND name = 'sqlite_stat1')"
            ),
            [],
            |r| r.get(0),
        )
        .map_err(normalize)?;
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let Some((kind, _, _)) = table_kind(conn, schema, name)? else {
            continue;
        };
        let mut t = DictTable {
            name: name.clone(),
            ..Default::default()
        };
        let mut stmt = conn
            .prepare(
                "SELECT name, type, \"notnull\", dflt_value, hidden
                 FROM pragma_table_xinfo(?1, ?2) WHERE hidden <> 1 ORDER BY cid",
            )
            .map_err(normalize)?;
        t.columns = stmt
            .query_map(params![name, schema], |r| {
                let hidden: i64 = r.get(4)?;
                Ok(DictColumn {
                    name: r.get(0)?,
                    db_type: r.get(1)?,
                    nullable: r.get::<_, i64>(2)? == 0,
                    default: match hidden {
                        2 => Some("GENERATED ALWAYS (VIRTUAL)".into()),
                        3 => Some("GENERATED ALWAYS (STORED)".into()),
                        _ => r.get(3)?,
                    },
                    comment: None,
                })
            })
            .map_err(normalize)?
            .collect::<Result<Vec<_>, _>>()
            .map_err(normalize)?;
        if kind != "view" {
            let pk = primary_key_columns(conn, schema, name)?;
            if !pk.is_empty() {
                t.primary_key = Some(DictKey {
                    name: None,
                    columns: pk,
                });
            }
            for idx in index_rows(conn, schema, name)? {
                let idx_name = idx["name"].as_str().unwrap_or_default().to_string();
                if idx["isUnique"] == true
                    && idx["isPrimary"] != true
                    && is_constraint_index(conn, schema, name, &idx_name)?
                {
                    t.uniques.push(DictKey {
                        name: None,
                        columns: index_columns(conn, schema, &idx_name)?,
                    });
                }
                t.indexes.push(DictIndex {
                    name: idx_name,
                    definition: idx["definition"].as_str().unwrap_or_default().to_string(),
                });
            }
            t.foreign_keys = dictionary_foreign_keys(conn, schema, name)?;
            if let Some(sql) = object_sql(conn, schema, name)? {
                t.checks = check_constraints(&sql);
            }
            if has_stats {
                t.rows_estimate = stat_rows(conn, &ident, name)?;
            }
        }
        out.push(t);
    }
    Ok(out)
}

fn primary_key_columns(conn: &Connection, schema: &str, table: &str) -> Res<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_info(?1, ?2) WHERE pk > 0 ORDER BY pk")
        .map_err(normalize)?;
    let rows = stmt
        .query_map(params![table, schema], |r| r.get(0))
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    Ok(rows)
}

/// Was this unique index made by a UNIQUE clause (rather than CREATE INDEX)?
fn is_constraint_index(conn: &Connection, schema: &str, table: &str, index: &str) -> Res<bool> {
    conn.query_row(
        "SELECT origin = 'u' FROM pragma_index_list(?1, ?2) WHERE name = ?3",
        params![table, schema, index],
        |r| r.get(0),
    )
    .optional()
    .map(|v| v.unwrap_or(false))
    .map_err(normalize)
}

fn index_columns(conn: &Connection, schema: &str, index: &str) -> Res<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_index_info(?1, ?2) ORDER BY seqno")
        .map_err(normalize)?;
    let rows = stmt
        .query_map(params![index, schema], |r| {
            // An expression column has no name.
            Ok(r.get::<_, Option<String>>(0)?
                .unwrap_or_else(|| "(expression)".into()))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    Ok(rows)
}

fn dictionary_foreign_keys(
    conn: &Connection,
    schema: &str,
    table: &str,
) -> Res<Vec<DictForeignKey>> {
    let mut stmt = conn
        .prepare(
            "SELECT id, \"table\", \"from\", \"to\", on_update, on_delete
             FROM pragma_foreign_key_list(?1, ?2) ORDER BY id, seq",
        )
        .map_err(normalize)?;
    type FkRow = (i64, String, String, Option<String>, String, String);
    let rows: Vec<FkRow> = stmt
        .query_map(params![table, schema], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .map_err(normalize)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(normalize)?;
    let mut out: Vec<DictForeignKey> = Vec::new();
    let mut last_id = None;
    let mut actions: Vec<(String, String)> = Vec::new();
    for (id, target, from, to, on_update, on_delete) in rows {
        if last_id != Some(id) {
            last_id = Some(id);
            out.push(DictForeignKey {
                name: None,
                ref_schema: schema.to_string(),
                ref_table: target,
                ..Default::default()
            });
            actions.push((on_update, on_delete));
        }
        let fk = out.last_mut().expect("pushed above");
        fk.columns.push(from);
        fk.ref_columns.extend(to);
    }
    for (fk, (on_update, on_delete)) in out.iter_mut().zip(actions) {
        // `REFERENCES parent` with no column list means the parent's key.
        if fk.ref_columns.is_empty() {
            fk.ref_columns = primary_key_columns(conn, schema, &fk.ref_table)?;
        }
        let mut def = format!(
            "FOREIGN KEY ({}) REFERENCES {}({})",
            fk.columns.join(", "),
            fk.ref_table,
            fk.ref_columns.join(", ")
        );
        for (verb, action) in [("UPDATE", on_update), ("DELETE", on_delete)] {
            if action != "NO ACTION" {
                def.push_str(&format!(" ON {verb} {action}"));
            }
        }
        fk.definition = def;
    }
    Ok(out)
}

/// The table's row count as `ANALYZE` recorded it: the first number of its
/// `sqlite_stat1` entry. Statistics, not a count: no row is read.
fn stat_rows(conn: &Connection, ident: &str, table: &str) -> Res<Option<i64>> {
    let stat: Option<String> = conn
        .query_row(
            &format!(
                "SELECT stat FROM {ident}.sqlite_stat1 WHERE tbl = ?1
                 ORDER BY idx IS NOT NULL LIMIT 1"
            ),
            [table],
            |r| r.get(0),
        )
        .optional()
        .map_err(normalize)?;
    Ok(stat.and_then(|s| s.split_whitespace().next()?.parse().ok()))
}

/// A token of a CREATE statement, as far as finding CHECK clauses needs.
#[derive(Debug, PartialEq)]
enum Tok<'a> {
    Word(&'a str),
    /// A quoted identifier or string, unquoted.
    Quoted(String),
    Open(usize),
    Close(usize),
    Other,
}

fn tokens(sql: &str) -> Vec<Tok<'_>> {
    let b = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match c {
            b'-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                    i += 1;
                }
                i += 2;
            }
            b'\'' | b'"' | b'`' | b'[' => {
                let close = if c == b'[' { b']' } else { c };
                let start = i + 1;
                let mut text = String::new();
                i += 1;
                let mut from = start;
                while i < b.len() {
                    if b[i] == close {
                        // A doubled quote is the quote itself; `]` does not double.
                        if close != b']' && b.get(i + 1) == Some(&close) {
                            text.push_str(&sql[from..=i]);
                            i += 2;
                            from = i;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                text.push_str(&sql[from..i.min(b.len())]);
                out.push(Tok::Quoted(text));
                i += 1;
            }
            b'(' => {
                out.push(Tok::Open(i));
                i += 1;
            }
            b')' => {
                out.push(Tok::Close(i));
                i += 1;
            }
            _ if c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80 => {
                let start = i;
                while i < b.len()
                    && (b[i].is_ascii_alphanumeric()
                        || b[i] == b'_'
                        || b[i] == b'$'
                        || b[i] >= 0x80)
                {
                    i += 1;
                }
                out.push(Tok::Word(&sql[start..i]));
            }
            _ if c.is_ascii_whitespace() => i += 1,
            _ => {
                out.push(Tok::Other);
                i += 1;
            }
        }
    }
    out
}

/// Every `CHECK (…)` in a CREATE TABLE statement, table and column
/// constraints alike, with its name when `CONSTRAINT <name>` gave one. Text in
/// strings, quoted identifiers and comments is never mistaken for a clause.
pub fn check_constraints(sql: &str) -> Vec<DictCheck> {
    let toks = tokens(sql);
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let Tok::Word(w) = t else { continue };
        if !w.eq_ignore_ascii_case("check") {
            continue;
        }
        let Some(Tok::Open(open)) = toks.get(i + 1) else {
            continue;
        };
        let mut depth = 0usize;
        let mut close = None;
        for t in &toks[i + 1..] {
            match t {
                Tok::Open(_) => depth += 1,
                Tok::Close(at) => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(*at);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else { continue };
        let name = match (
            i.checked_sub(2).map(|k| &toks[k]),
            i.checked_sub(1).map(|k| &toks[k]),
        ) {
            (Some(Tok::Word(c)), Some(Tok::Word(n))) if c.eq_ignore_ascii_case("constraint") => {
                Some(n.to_string())
            }
            (Some(Tok::Word(c)), Some(Tok::Quoted(n))) if c.eq_ignore_ascii_case("constraint") => {
                Some(n.clone())
            }
            _ => None,
        };
        out.push(DictCheck {
            name,
            definition: format!("CHECK {}", &sql[*open..=close]),
        });
    }
    out
}

/// Not something SQLite has: say so, rather than answer with an empty panel
/// that reads as "nothing to report". The app hides these for SQLite.
fn unsupported(what: &str) -> Box<DriverError> {
    DriverError::new(
        ErrorCategory::Unsupported,
        format!("{what} is a PostgreSQL feature; SQLite has no equivalent"),
    )
    .into()
}

pub fn answer(conn: &Connection, path: &str, request: MetadataRequest) -> Res<Value> {
    Ok(match request {
        MetadataRequest::ServerInfo => {
            let version: String = conn
                .query_row("SELECT sqlite_version()", [], |r| r.get(0))
                .map_err(normalize)?;
            json!({ "version": format!("SQLite {version}"), "database": path })
        }
        MetadataRequest::ListSchemas => json!(schemas(conn)?),
        MetadataRequest::ListObjects { schema } => list_objects(conn, &schema)?,
        MetadataRequest::DescribeObject { schema, name } => describe(conn, &schema, &name)?,
        MetadataRequest::ListIndexes { schema, table } => {
            Value::Array(index_rows(conn, &schema, &table)?)
        }
        MetadataRequest::ListConstraints { schema, table } => constraints(conn, &schema, &table)?,
        MetadataRequest::Relationships { schema } => relationships(conn, &schema)?,
        MetadataRequest::ObjectDetails {
            schema,
            name,
            object_kind,
        } => details(conn, &schema, &name, &object_kind)?,
        MetadataRequest::SearchObjects { term, limit } => search(conn, &term, limit)?,
        // SQLite has no partitions, user-defined types or stored routines:
        // the honest answer is an empty list.
        MetadataRequest::ListPartitions { .. }
        | MetadataRequest::ListTypes { .. }
        | MetadataRequest::ListRoutines { .. } => json!([]),
        MetadataRequest::ServerActivity => return Err(unsupported("The server monitor")),
        MetadataRequest::IndexHealth { .. } | MetadataRequest::TableHealth { .. } => {
            return Err(unsupported("Health statistics (pg_stat)"))
        }
        MetadataRequest::TopQueries { .. } => return Err(unsupported("pg_stat_statements")),
        MetadataRequest::PartitionOverview { .. } => return Err(unsupported("Partitioning")),
    })
}
