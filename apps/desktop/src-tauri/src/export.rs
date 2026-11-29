//! Result export formats: CSV, JSON and Markdown.
//!
//! The one copy of these rules. They used to live in the WebView, which
//! meant every exported row crossed the bridge as JSON, became JS objects and
//! was formatted there; now the backend formats straight from the stored
//! rows and writes into the file the user chose. The rules include the
//! spreadsheet formula neutralization from the security review (FILE-01),
//! which is exactly the kind of thing that must not exist in two copies.
//!
//! Output is byte-for-byte what the WebView produced: numbers are written the
//! way JavaScript writes them (`1`, not `1.0`), and JSON is laid out as
//! `JSON.stringify(row, null, 2)` was.
//!
//! Every row carries its *leading* separator, so pages concatenate without
//! remembering how the previous one ended; only `first` changes it.

use serde_json::Value;

#[derive(serde::Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Csv,
    Json,
    Md,
}

/// CSV safety: neutralize spreadsheet formulas, or keep the exact bytes.
#[derive(serde::Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    SpreadsheetSafe,
    Raw,
}

/// Everything before the first row: a header line, or an opening bracket.
pub fn prefix(kind: Kind, names: &[String], mode: Mode) -> String {
    match kind {
        Kind::Csv => names
            .iter()
            .map(|n| csv_field(n, mode))
            .collect::<Vec<_>>()
            .join(","),
        Kind::Json => "[".into(),
        // md_cell on the header too: PostgreSQL allows `SELECT 1 AS "a|b"`.
        Kind::Md => format!(
            "| {} |\n| {} |",
            names
                .iter()
                .map(|n| md_cell(n))
                .collect::<Vec<_>>()
                .join(" | "),
            names.iter().map(|_| "---").collect::<Vec<_>>().join(" | ")
        ),
    }
}

/// Append rows to `out`. `first` says whether these open the document.
pub fn rows<'a>(
    out: &mut String,
    kind: Kind,
    names: &[String],
    // Per column: is a string cell a JSON document (a json or jsonb column)?
    documents: &[bool],
    rows: impl IntoIterator<Item = &'a [Value]>,
    first: bool,
    mode: Mode,
) {
    // A join can return two columns named `id`; as object keys the second
    // silently replaced the first. Repeats get `_2`, `_3`, like CSV import.
    let keys = if kind == Kind::Json {
        unique_keys(names)
    } else {
        Vec::new()
    };
    for (i, row) in rows.into_iter().enumerate() {
        match kind {
            Kind::Csv => {
                out.push('\n');
                for (j, v) in row.iter().enumerate() {
                    if j > 0 {
                        out.push(',');
                    }
                    push_csv_field(out, &cell_text(v), mode);
                }
            }
            Kind::Md => {
                out.push_str("\n| ");
                let cells: Vec<String> = row.iter().map(|v| md_cell(&cell_text(v))).collect();
                out.push_str(&cells.join(" | "));
                out.push_str(" |");
            }
            Kind::Json => {
                out.push_str(if first && i == 0 { "\n  " } else { ",\n  " });
                // `JSON.stringify(obj, null, 2)`, re-indented one level.
                out.push('{');
                for (j, k) in keys.iter().enumerate() {
                    out.push_str(if j == 0 { "\n    " } else { ",\n    " });
                    out.push_str(&serde_json::to_string(k).expect("a string serializes"));
                    out.push_str(": ");
                    match row.get(j) {
                        // A json or jsonb cell is the server's own text, and
                        // already JSON: written as it is, so the file holds
                        // the document and not a string, and nothing in it is
                        // re-ordered or rounded on the way.
                        Some(Value::String(doc)) if documents.get(j) == Some(&true) => {
                            out.push_str(doc)
                        }
                        v => js_json(out, v.unwrap_or(&Value::Null), Some(4)),
                    }
                }
                out.push_str(if keys.is_empty() { "}" } else { "\n  }" });
            }
        }
    }
}

/// Everything after the last row. `wrote_any` tells `[]` from `[…]`.
pub fn suffix(kind: Kind, wrote_any: bool) -> &'static str {
    match (kind, wrote_any) {
        (Kind::Json, true) => "\n]",
        (Kind::Json, false) => "]",
        _ => "",
    }
}

/// What a "Copy as…" on selected grid rows produces.
#[derive(serde::Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum CopyKind {
    Csv,
    Md,
    Insert,
}

/// Whose literal syntax an INSERT is written in.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Dialect {
    Postgres,
    Sqlite,
}

/// The table an INSERT names when the result is not one table's rows: a
/// name for the user to replace, quoted so the statement still parses.
pub const INSERT_PLACEHOLDER: &str = "\"table_name\"";

/// A double-quoted identifier, `"` doubled. Both PostgreSQL and SQLite read
/// it as a name, case kept.
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// A string literal, `'` doubled. With `standard_conforming_strings` on (the
/// default since PostgreSQL 9.1) and always in SQLite, a backslash in it is
/// an ordinary character, so nothing else needs escaping.
fn quote_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// A column type's base name, lower-cased: `numeric(10,2)` is `numeric`.
fn base_type(db_type: &str) -> String {
    let t = db_type.trim().to_ascii_lowercase();
    t.split('(').next().unwrap_or("").trim_end().to_string()
}

fn is_binary_type(db_type: &str) -> bool {
    let t = base_type(db_type);
    t == "bytea" || t.contains("blob")
}

/// Plain decimal text, safe to write unquoted: `-12`, `3.50`, `1e+21`.
fn is_decimal_literal(s: &str) -> bool {
    let b = s.strip_prefix('-').unwrap_or(s);
    let (mant, exp) = match b.find(['e', 'E']) {
        Some(i) => (&b[..i], Some(&b[i + 1..])),
        None => (b, None),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let digits = |x: &str| x.bytes().all(|c| c.is_ascii_digit());
    let mant_ok = !int.is_empty() && digits(int) && digits(frac);
    let exp_ok = match exp {
        None => true,
        Some(e) => {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && digits(e)
        }
    };
    mant_ok && exp_ok
}

/// One cell as an SQL literal for a column of `db_type`.
///
/// NULL is `NULL`; booleans are `TRUE`/`FALSE` (`1`/`0` in SQLite, which has
/// no boolean type); numbers, and numeric columns' exact text, are written
/// unquoted; bytea and BLOB cells — held as `\x…` hex — become hex literals
/// (`'\x…'::bytea`, `X'…'`); everything else is a quoted string, which the
/// INSERT casts to the column's type.
pub fn sql_literal(v: &Value, db_type: &str, dialect: Dialect) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Bool(b) => match (dialect, b) {
            (Dialect::Postgres, true) => "TRUE".into(),
            (Dialect::Postgres, false) => "FALSE".into(),
            (Dialect::Sqlite, true) => "1".into(),
            (Dialect::Sqlite, false) => "0".into(),
        },
        Value::Number(n) => js_number(n),
        Value::String(s) => {
            if is_binary_type(db_type) {
                if let Some(hex) = s.strip_prefix("\\x") {
                    if hex.len() % 2 == 0 && hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                        return match dialect {
                            Dialect::Postgres => format!("'\\x{hex}'::bytea"),
                            Dialect::Sqlite => format!("X'{hex}'"),
                        };
                    }
                }
            }
            // `numeric` and an int8 past 2^53 arrive as exact text; NaN and
            // Infinity are not literals and stay quoted.
            if crate::sort::is_numeric_type(db_type) && is_decimal_literal(s) {
                return s.clone();
            }
            quote_literal(s)
        }
        other => {
            let mut text = String::new();
            js_json(&mut text, other, None);
            quote_literal(&text)
        }
    }
}

/// One `INSERT INTO table (cols) VALUES (…);` line per row. `table` is
/// written as given: the caller quotes it.
pub fn insert_rows<'a>(
    out: &mut String,
    table: &str,
    names: &[String],
    types: &[String],
    rows: impl IntoIterator<Item = &'a [Value]>,
    dialect: Dialect,
) {
    let cols = names
        .iter()
        .map(|n| quote_ident(n))
        .collect::<Vec<_>>()
        .join(", ");
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let vals = (0..names.len())
            .map(|j| {
                let ty = types.get(j).map(String::as_str).unwrap_or("");
                sql_literal(row.get(j).unwrap_or(&Value::Null), ty, dialect)
            })
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("INSERT INTO {table} ({cols}) VALUES ({vals});"));
    }
}

/// Column names made unique as object keys: `id`, `id_2`, …
pub fn unique_keys(names: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    names
        .iter()
        .map(|n| {
            let mut k = n.clone();
            let mut i = 2;
            while seen.contains(&k) {
                k = format!("{n}_{i}");
                i += 1;
            }
            seen.insert(k.clone());
            k
        })
        .collect()
}

/// A cell as it is written to a file (NULL is an empty field): a text cell is borrowed from the stored
/// row. Most cells of most results are text, and an export visits every one.
fn cell_text(v: &Value) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    match v {
        Value::Null => Cow::Borrowed(""),
        Value::String(s) => Cow::Borrowed(s),
        other => {
            let mut out = String::new();
            js_json(&mut out, other, None);
            Cow::Owned(out)
        }
    }
}

/// RFC-4180 field, formula-neutralized first when asked.
///
/// Order matters: neutralize FIRST, then quote. Quoting first leaves the
/// leading `'` inside the quotes where a spreadsheet still sees `="..."`.
/// The quote trigger includes `\r`, so a CR-bearing value is always wrapped.
pub fn csv_field(raw: &str, mode: Mode) -> String {
    let mut out = String::with_capacity(raw.len() + 3);
    push_csv_field(&mut out, raw, mode);
    out
}

/// `csv_field`, appended to `out` with no intermediate strings. The export
/// loop calls this once per cell, where the three allocations the obvious
/// version makes (neutralize, escape, wrap) were most of its work.
fn push_csv_field(out: &mut String, raw: &str, mode: Mode) {
    let prefix = mode == Mode::SpreadsheetSafe && needs_formula_prefix(raw);
    // The `'` prefix is none of the quote triggers, so testing `raw` is
    // testing the neutralized value.
    if !raw.contains(['"', ',', '\r', '\n']) {
        if prefix {
            out.push('\'');
        }
        out.push_str(raw);
        return;
    }
    out.push('"');
    if prefix {
        out.push('\'');
    }
    for (i, part) in raw.split('"').enumerate() {
        if i > 0 {
            out.push_str("\"\"");
        }
        out.push_str(part);
    }
    out.push('"');
}

/// A value made safe against spreadsheet formula injection (CSV injection).
///
/// Excel, Sheets and LibreOffice treat a cell starting with `= + - @` (or a
/// TAB / CR) as a formula, and RFC-4180 quoting does not stop that. Row data
/// in a database client is often attacker-influenced, so the value gets
/// OWASP's single-quote prefix — except a plain number: `-5` is a number, and
/// prefixing it made every negative value text in Excel.
#[cfg(test)]
pub fn neutralize_formula(value: &str) -> String {
    if needs_formula_prefix(value) {
        format!("'{value}")
    } else {
        value.to_owned()
    }
}

fn needs_formula_prefix(value: &str) -> bool {
    matches!(
        value.as_bytes().first(),
        Some(b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r')
    ) && !is_plain_number(value)
}

/// `^[-+]?(\d+\.?\d*|\.\d+)([eE][-+]?\d+)?$`
fn is_plain_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    let int = digits(&mut i);
    let frac = if i < b.len() && b[i] == b'.' {
        i += 1;
        digits(&mut i)
    } else {
        0
    };
    if int == 0 && frac == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// A value made safe to sit inside one Markdown table cell: backslash first
/// (escaping `|` with an unescaped `\` is not escaping), then `|`, then
/// newlines, which no escape can save — `<br>` keeps them readable.
pub fn md_cell(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', "<br>")
}

/// A number as JavaScript's `String(n)` writes it: `1` not `1.0`, and an
/// exponent past 1e21 or below 1e-6.
pub fn js_number(n: &serde_json::Number) -> String {
    if n.is_i64() || n.is_u64() {
        return n.to_string();
    }
    let f = n.as_f64().unwrap_or(0.0);
    if f == 0.0 {
        return "0".into();
    }
    let a = f.abs();
    if (1e-6..1e21).contains(&a) {
        return format!("{f}");
    }
    let e = format!("{f:e}");
    match e.split_once('e') {
        Some((m, x)) if !x.starts_with('-') => format!("{m}e+{x}"),
        _ => e,
    }
}

/// `JSON.stringify(v)` (compact) or `JSON.stringify(v, null, 2)` at an
/// indent of `pretty` spaces. Object keys are in the order they arrive.
pub fn js_json(out: &mut String, v: &Value, pretty: Option<usize>) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&js_number(n)),
        Value::String(s) => out.push_str(&serde_json::to_string(s).expect("a string serializes")),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(d) = pretty {
                    out.push('\n');
                    out.push_str(&" ".repeat(d + 2));
                }
                js_json(out, item, pretty.map(|d| d + 2));
            }
            if let Some(d) = pretty {
                out.push('\n');
                out.push_str(&" ".repeat(d));
            }
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, item)) in map.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if let Some(d) = pretty {
                    out.push('\n');
                    out.push_str(&" ".repeat(d + 2));
                }
                out.push_str(&serde_json::to_string(k).expect("a string serializes"));
                out.push_str(if pretty.is_some() { ": " } else { ":" });
                js_json(out, item, pretty.map(|d| d + 2));
            }
            if let Some(d) = pretty {
                out.push('\n');
                out.push_str(&" ".repeat(d));
            }
            out.push('}');
        }
    }
}

/// The whole document at once: what the pages must add up to.
#[cfg(test)]
pub fn document(kind: Kind, names: &[String], all: &[Vec<Value>], mode: Mode) -> String {
    let mut out = prefix(kind, names, mode);
    rows(
        &mut out,
        kind,
        names,
        &[],
        all.iter().map(Vec::as_slice),
        true,
        mode,
    );
    out.push_str(suffix(kind, !all.is_empty()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use Kind::*;
    use Mode::*;

    fn names(ns: &[&str]) -> Vec<String> {
        ns.iter().map(|s| s.to_string()).collect()
    }
    fn rs(v: Value) -> Vec<Vec<Value>> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| r.as_array().unwrap().clone())
            .collect()
    }
    fn csv(ns: &[&str], r: Value) -> String {
        document(Csv, &names(ns), &rs(r), SpreadsheetSafe)
    }
    fn line2(s: &str) -> &str {
        s.split('\n').nth(1).unwrap()
    }

    #[test]
    fn csv_header_rows_and_quoting() {
        assert_eq!(csv(&["id", "name"], json!([[1, "a"]])), "id,name\n1,a");
        assert!(csv(&["a"], json!([["x,y"]])).contains("\"x,y\""));
        assert!(csv(&["a"], json!([["say \"hi\""]])).contains("\"say \"\"hi\"\"\""));
        assert!(csv(&["a"], json!([["l1\nl2"]])).contains("\"l1\nl2\""));
        assert_eq!(csv(&["a,b"], json!([])), "\"a,b\"");
        assert_eq!(csv(&["id", "name"], json!([[null, null]])), "id,name\n,");
        assert_eq!(csv(&["j"], json!([[{"a": 1}]])), "j\n\"{\"\"a\"\":1}\"");
    }

    #[test]
    fn csv_neutralizes_every_formula_lead() {
        for p in [
            "=HYPERLINK(\"http://evil\",\"x\")",
            "=cmd|'/c calc'!A1",
            "+SUM(1)",
            "-2+3",
            "@SUM(A1)",
            "\ttabbed",
            "\rcarriage",
        ] {
            let out = csv(&["c"], json!([[p]]));
            let cell = &out["c\n".len()..];
            assert!(
                cell.starts_with('\'') || cell.starts_with("\"'"),
                "{p:?} → {cell:?}"
            );
        }
        assert_eq!(csv(&["=danger"], json!([])), "'=danger");
        assert_eq!(line2(&csv(&["c"], json!([["hello"]]))), "hello");
        assert_eq!(line2(&csv(&["c"], json!([[-5]]))), "-5");
        assert_eq!(line2(&csv(&["c"], json!([["-2+3"]]))), "'-2+3");
        assert_eq!(line2(&csv(&["c"], json!([["=A1,B1"]]))), "\"'=A1,B1\"");
        let raw = document(Csv, &names(&["c"]), &rs(json!([["=BAD()"]])), Raw);
        assert_eq!(line2(&raw), "=BAD()");
    }

    #[test]
    fn plain_numbers_are_not_formulas() {
        for n in ["-5", "-2.5e3", "+1", ".5", "5.", "1E-7"] {
            assert_eq!(neutralize_formula(n), n);
        }
        for f in ["-", "-e5", "-.", "-1e", "-1x", "=1"] {
            assert!(neutralize_formula(f).starts_with('\''), "{f}");
        }
    }

    #[test]
    fn json_maps_columns_onto_unique_keys() {
        let out = document(
            Json,
            &names(&["id", "name"]),
            &rs(json!([[1, "a"]])),
            SpreadsheetSafe,
        );
        let parsed: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed, json!([{"id": 1, "name": "a"}]));
        let short = document(
            Json,
            &names(&["id", "name"]),
            &rs(json!([[1]])),
            SpreadsheetSafe,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&short).unwrap(),
            json!([{"id": 1, "name": null}])
        );
        assert_eq!(document(Json, &names(&["id"]), &[], SpreadsheetSafe), "[]");
        let dup = document(
            Json,
            &names(&["id", "id"]),
            &rs(json!([[1, 2]])),
            SpreadsheetSafe,
        );
        assert_eq!(
            serde_json::from_str::<Value>(&dup).unwrap(),
            json!([{"id": 1, "id_2": 2}])
        );
        assert_eq!(
            unique_keys(&names(&["a", "a", "a_2", "a"])),
            names(&["a", "a_2", "a_2_2", "a_3"])
        );
    }

    #[test]
    fn json_is_laid_out_as_json_stringify_with_two_spaces() {
        // What `JSON.stringify(row, null, 2).replace(/\n/g, "\n  ")` gave.
        let out = document(
            Json,
            &names(&["id", "doc"]),
            &rs(json!([[1.0, {"b": [1, {}], "a": []}]])),
            SpreadsheetSafe,
        );
        assert_eq!(
            out,
            "[\n  {\n    \"id\": 1,\n    \"doc\": {\n      \"a\": [],\n      \"b\": [\n        1,\n        {}\n      ]\n    }\n  }\n]"
        );
    }

    #[test]
    fn markdown_header_escaping() {
        assert_eq!(
            document(
                Md,
                &names(&["id", "name"]),
                &rs(json!([[1, "a"]])),
                SpreadsheetSafe
            ),
            "| id | name |\n| --- | --- |\n| 1 | a |"
        );
        assert!(
            document(Md, &names(&["a"]), &rs(json!([["x|y"]])), SpreadsheetSafe).contains("x\\|y")
        );
        assert_eq!(md_cell("a\\|b\r\nc"), "a\\\\\\|b<br>c");
    }

    #[test]
    fn numbers_are_written_as_javascript_writes_them() {
        let n = |v: Value| js_number(v.as_number().unwrap());
        assert_eq!(n(json!(1.0)), "1");
        assert_eq!(n(json!(2.5)), "2.5");
        assert_eq!(n(json!(-0.0)), "0");
        assert_eq!(n(json!(0.1)), "0.1");
        assert_eq!(n(json!(1e21)), "1e+21");
        assert_eq!(n(json!(1e20)), "100000000000000000000");
        assert_eq!(n(json!(1.5e-7)), "1.5e-7");
        assert_eq!(n(json!(0.000001)), "0.000001");
        assert_eq!(n(json!(9007199254740991_i64)), "9007199254740991");
    }

    #[test]
    fn pages_concatenate_to_the_same_document() {
        let ns = names(&["id", "name"]);
        let all = rs(json!([[1, "ada"], [2, "a \"quoted\", comma"], [3, null]]));
        for kind in [Csv, Json, Md] {
            let whole = document(kind, &ns, &all, SpreadsheetSafe);
            for size in [1, 2, 99] {
                let mut out = prefix(kind, &ns, SpreadsheetSafe);
                for (k, chunk) in all.chunks(size).enumerate() {
                    rows(
                        &mut out,
                        kind,
                        &ns,
                        &[],
                        chunk.iter().map(Vec::as_slice),
                        k == 0,
                        SpreadsheetSafe,
                    );
                }
                out.push_str(suffix(kind, true));
                assert_eq!(out, whole, "{kind:?} in pages of {size}");
            }
        }
        assert_eq!(document(Csv, &ns, &[], SpreadsheetSafe), "id,name");
    }
}

#[cfg(test)]
mod insert_tests {
    use super::*;
    use serde_json::json;
    use Dialect::*;

    #[test]
    fn literals_per_type_and_engine() {
        let pg = |v: Value, t: &str| sql_literal(&v, t, Postgres);
        let lite = |v: Value, t: &str| sql_literal(&v, t, Sqlite);
        assert_eq!(pg(json!(null), "text"), "NULL");
        assert_eq!(lite(json!(null), "TEXT"), "NULL");
        assert_eq!(pg(json!(true), "bool"), "TRUE");
        assert_eq!(pg(json!(false), "bool"), "FALSE");
        assert_eq!(lite(json!(true), "BOOLEAN"), "1");
        assert_eq!(lite(json!(false), ""), "0");
        assert_eq!(pg(json!(42), "int4"), "42");
        assert_eq!(pg(json!(1.5), "float8"), "1.5");
        assert_eq!(pg(json!("9007199254740993"), "int8"), "9007199254740993");
        assert_eq!(pg(json!("-12.50"), "numeric(10,2)"), "-12.50");
        assert_eq!(pg(json!("NaN"), "numeric"), "'NaN'", "not a literal");
        assert_eq!(
            pg(json!("42"), "text"),
            "'42'",
            "a text column keeps its quotes"
        );
        assert_eq!(pg(json!("O'Brien"), "text"), "'O''Brien'");
        assert_eq!(
            pg(json!(r"C:\temp"), "text"),
            r"'C:\temp'",
            "no E'' escapes"
        );
        assert_eq!(lite(json!("it's"), "TEXT"), "'it''s'");
        assert_eq!(pg(json!("\\x00abff"), "bytea"), r"'\x00abff'::bytea");
        assert_eq!(lite(json!("\\x00abff"), "BLOB"), "X'00abff'");
        assert_eq!(lite(json!("\\x"), "blob"), "X''");
        assert_eq!(pg(json!("\\xzz"), "bytea"), r"'\xzz'", "not hex: as text");
        assert_eq!(pg(json!("\\x00"), "text"), r"'\x00'", "only binary columns");
        assert_eq!(pg(json!("{\"a\": 1}"), "jsonb"), r#"'{"a": 1}'"#);
        assert_eq!(pg(json!([1, "a"]), "text"), r#"'[1,"a"]'"#);
    }

    #[test]
    fn identifiers_are_quoted_and_one_insert_per_row() {
        assert_eq!(quote_ident(r#"we"ird"#), r#""we""ird""#);
        let mut out = String::new();
        let rows = [vec![json!(1), json!("a")], vec![json!(2), json!(null)]];
        insert_rows(
            &mut out,
            r#""s"."t""#,
            &["id".into(), "Name".into()],
            &["int4".into(), "text".into()],
            rows.iter().map(Vec::as_slice),
            Postgres,
        );
        assert_eq!(
            out,
            "INSERT INTO \"s\".\"t\" (\"id\", \"Name\") VALUES (1, 'a');\nINSERT INTO \"s\".\"t\" (\"id\", \"Name\") VALUES (2, NULL);"
        );
    }

    #[test]
    fn decimal_literals_are_plain_numbers_only() {
        for ok in ["0", "-1", "3.50", "1e+21", "2E-7", "10."] {
            assert!(is_decimal_literal(ok), "{ok}");
        }
        for bad in [
            "", "-", ".5", "1e", "1e+", "Infinity", "1 OR 1=1", "0x1f", "1,000",
        ] {
            assert!(!is_decimal_literal(bad), "{bad}");
        }
    }
}

// Audit TN-019: a json or jsonb cell is the server's text, and an export
// must not turn it into a different document.
#[cfg(test)]
mod json_document_tests {
    use super::*;
    use serde_json::json;

    const DOC: &str = r#"{"b": 1, "a": 12345678901234567890123, "a": 2, "10": null}"#;

    fn export(kind: Kind, documents: &[bool]) -> String {
        let names = vec!["id".to_string(), "doc".to_string()];
        let all = [vec![json!(1), json!(DOC)], vec![json!(2), json!("null")]];
        let mut out = prefix(kind, &names, Mode::Raw);
        rows(
            &mut out,
            kind,
            &names,
            documents,
            all.iter().map(Vec::as_slice),
            true,
            Mode::Raw,
        );
        out.push_str(suffix(kind, true));
        out
    }

    #[test]
    fn a_json_export_nests_the_document_exactly_as_the_server_sent_it() {
        let out = export(Kind::Json, &[false, true]);
        // Verbatim: key order, the duplicated key, and every digit.
        assert!(out.contains(&format!("\"doc\": {DOC}")), "{out}");
        // A JSON null document is `null`, which is what it is.
        assert!(out.contains("\"doc\": null"), "{out}");
        // And the file as a whole is still JSON.
        let parsed: Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed[0]["id"], json!(1));
        assert_eq!(parsed[0]["doc"]["b"], json!(1));
    }

    #[test]
    fn a_text_column_holding_json_text_stays_a_string() {
        // The same cells in a text column: the user stored a string.
        let out = export(Kind::Json, &[false, false]);
        let parsed: Value = serde_json::from_str(&out).expect("valid JSON");
        assert_eq!(parsed[0]["doc"], json!(DOC));
        assert_eq!(parsed[1]["doc"], json!("null"));
        // A flag list shorter than the row means "not a document".
        assert_eq!(export(Kind::Json, &[]), out);
    }

    #[test]
    fn only_a_string_cell_is_spliced() {
        // A NULL in a json column is not a document.
        let names = vec!["doc".to_string()];
        let all = [vec![Value::Null]];
        let mut out = prefix(Kind::Json, &names, Mode::Raw);
        rows(
            &mut out,
            Kind::Json,
            &names,
            &[true],
            all.iter().map(Vec::as_slice),
            true,
            Mode::Raw,
        );
        assert!(out.contains("\"doc\": null"), "{out}");
    }

    #[test]
    fn csv_and_markdown_carry_the_text_unchanged() {
        let csv = export(Kind::Csv, &[false, true]);
        assert!(csv.contains("12345678901234567890123"), "{csv}");
        assert!(csv.contains("\"\"a\"\": 2"), "{csv}");
        let md = export(Kind::Md, &[false, true]);
        assert!(md.contains("12345678901234567890123"), "{md}");
    }
}
