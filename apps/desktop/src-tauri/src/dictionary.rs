//! "Export data dictionary…": the connected database's structure as a
//! readable document, in Markdown or as one self-contained HTML file.
//!
//! Structure only. Nothing here reads a row of user data: the listing is the
//! explorer's own `ListSchemas` / `ListObjects`, and each page of detail is
//! the drivers' `dictionary_tables`, which reads the catalogs (and, for
//! PostgreSQL, the size functions). Defaults and check constraints can hold
//! constants; those are the schema itself.
//!
//! Streamed, like a result export. `dictionary_begin` lists what will be
//! written, opens the native save panel (the WebView never names a path:
//! security review TAURI-01), and writes the title and contents. Each
//! `dictionary_step` describes one page of objects and appends it, so the
//! WebView can show progress and stop between pages; `dictionary_abort`
//! removes the partial file. A database of 10,000 tables is a hundred steps,
//! not one call that holds everything.
//!
//! Capped twice, and the document says what was cut: at [`OBJECT_CAP`]
//! objects (counted before anything is written, so the contents list exactly
//! what follows) and at [`BYTE_CAP`] bytes (a backstop for very wide tables).
//!
//! Escaping is the whole of the safety story for the file itself. Every name,
//! comment and definition goes through `html` or `md_text` / `md_code`; the
//! HTML also carries a CSP that forbids scripts and every external load, so a
//! slip in escaping still cannot run anything.

use std::collections::HashSet;
use std::fmt::Write as _;

use tuplenest_driver_api::{DictTable, DICTIONARY_PAGE_MAX};

/// Objects one document describes at most.
pub const OBJECT_CAP: usize = 5_000;
/// Once the file has passed this many bytes no further object is written.
pub const BYTE_CAP: usize = 64 * 1024 * 1024;
/// Characters kept of any one comment, default or definition.
pub const TEXT_CAP: usize = 4_000;
/// Objects one step describes: one driver call, at most four catalog queries.
pub const PAGE: usize = 100;

const _: () = assert!(PAGE <= DICTIONARY_PAGE_MAX);

#[derive(serde::Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    Md,
    Html,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Md => "md",
            Format::Html => "html",
        }
    }
}

/// One object the document will describe, from the listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub schema: String,
    pub name: String,
    /// table | view | matview | foreign, as `ListObjects` says.
    pub kind: String,
    pub comment: Option<String>,
    pub partitioned: bool,
    pub partitions: i64,
}

impl Entry {
    fn kind_label(&self) -> &str {
        match self.kind.as_str() {
            "table" if self.partitioned => "partitioned table",
            "matview" => "materialized view",
            "foreign" => "foreign table",
            k => k,
        }
    }
}

/// What the document will hold, decided before a byte is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub database: String,
    /// PostgreSQL | SQLite.
    pub engine: &'static str,
    /// SQLite keeps no table sizes: the column is left out, not shown empty.
    pub has_sizes: bool,
    /// One schema, or `None` for the whole database.
    pub scope: Option<String>,
    pub include_views: bool,
    /// Every schema in scope, in the server's order, with or without objects.
    pub schemas: Vec<String>,
    /// What will be described, schema by schema, at most `OBJECT_CAP`.
    pub entries: Vec<Entry>,
    /// Objects in scope past the cap, left out.
    pub over_cap: usize,
}

impl Plan {
    /// Build the plan from a listing: `(schema, ListObjects payload)`.
    pub fn new(
        database: String,
        engine: &'static str,
        has_sizes: bool,
        scope: Option<String>,
        include_views: bool,
        listing: Vec<(String, Vec<serde_json::Value>)>,
        cap: usize,
    ) -> Self {
        let mut schemas = Vec::with_capacity(listing.len());
        let mut entries = Vec::new();
        let mut over_cap = 0;
        for (schema, objects) in listing {
            for o in objects {
                let kind = o["kind"].as_str().unwrap_or_default();
                let wanted = match kind {
                    "table" | "foreign" => true,
                    "view" | "matview" => include_views,
                    // Sequences, and anything a newer driver adds, are not
                    // tables or views.
                    _ => false,
                };
                let Some(name) = o["name"].as_str() else {
                    continue;
                };
                if !wanted {
                    continue;
                }
                if entries.len() >= cap {
                    over_cap += 1;
                    continue;
                }
                entries.push(Entry {
                    schema: schema.clone(),
                    name: name.to_string(),
                    kind: kind.to_string(),
                    comment: o["comment"].as_str().map(str::to_string),
                    partitioned: o["isPartitioned"].as_bool().unwrap_or(false),
                    partitions: o["partitionCount"].as_i64().unwrap_or(0),
                });
            }
            schemas.push(schema);
        }
        Self {
            database,
            engine,
            has_sizes,
            scope,
            include_views,
            schemas,
            entries,
            over_cap,
        }
    }

    /// Objects the document links to: a foreign key to anything else is
    /// named, not linked, because there is nothing in the file to land on.
    pub fn targets(&self) -> HashSet<(String, String)> {
        self.entries
            .iter()
            .map(|e| (e.schema.clone(), e.name.clone()))
            .collect()
    }
}

/* ---------------- escaping ---------------- */

/// Text cut to `TEXT_CAP` characters, saying so.
fn clip(s: &str) -> std::borrow::Cow<'_, str> {
    match s.char_indices().nth(TEXT_CAP) {
        None => s.into(),
        Some((at, _)) => format!("{}… (cut at {TEXT_CAP} characters)", &s[..at]).into(),
    }
}

/// HTML text or attribute value: the five characters that mean something.
pub fn html(s: &str) -> String {
    let s = clip(s);
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Markdown inline text, safe in a heading, a table cell or link text.
///
/// Every character that could start markup is backslash-escaped (CommonMark
/// allows that for any ASCII punctuation): backticks, pipes, emphasis, links,
/// raw HTML and entities. `_` between two letters or digits is left alone —
/// it cannot open or close emphasis there, and `order\_items` on every line
/// would be unreadable. A line break would end a table row, so it is `<br>`.
pub fn md_text(s: &str) -> String {
    let s = clip(s);
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\r' if chars.get(i + 1) == Some(&'\n') => {}
            '\r' | '\n' => out.push_str("<br>"),
            '\\' | '`' | '*' | '[' | ']' | '<' | '>' | '|' | '&' | '~' | '#' | '!' => {
                out.push('\\');
                out.push(c);
            }
            '_' => {
                let word = |j: Option<usize>| {
                    j.and_then(|j| chars.get(j))
                        .is_some_and(|c| c.is_alphanumeric())
                };
                if !(word(i.checked_sub(1)) && word(Some(i + 1))) {
                    out.push('\\');
                }
                out.push('_');
            }
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// A Markdown code span for a type, default or definition, inside a table
/// cell. Backticks cannot be escaped in a code span, so the fence is one
/// longer than the longest run inside; a pipe is `\|`, which GFM tables
/// unescape even inside code; line breaks become spaces.
pub fn md_code(s: &str) -> String {
    let s = clip(s);
    let body: String = s
        .chars()
        .map(|c| {
            if matches!(c, '\r' | '\n' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect();
    if body.trim().is_empty() {
        return String::new();
    }
    let body = body.replace('|', "\\|");
    let longest = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = body.starts_with(['`', ' ']) || body.ends_with(['`', ' ']);
    let sp = if pad { " " } else { "" };
    format!("{fence}{sp}{body}{sp}{fence}")
}

/// An id made of `[A-Za-z0-9_-]` only, one to one with its input: letters
/// and digits stay, every other byte is `_xx`. Case is kept, because
/// `"Users"` and `users` are two tables.
fn id_part(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() {
            out.push(b as char);
        } else {
            let _ = write!(out, "_{b:02x}");
        }
    }
    out
}

pub fn schema_anchor(schema: &str) -> String {
    format!("s-{}", id_part(schema))
}

pub fn object_anchor(schema: &str, name: &str) -> String {
    // `-` cannot come out of `id_part`, so the join is unambiguous.
    format!("t-{}-{}", id_part(schema), id_part(name))
}

fn thousands(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    if n < 0 {
        out.insert(0, '-');
    }
    out
}

fn bytes(n: i64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    for unit in ["KB", "MB", "GB", "TB"] {
        if v < 1024.0 || unit == "TB" {
            return if v < 10.0 {
                format!("{v:.1} {unit}")
            } else {
                format!("{v:.0} {unit}")
            };
        }
        v /= 1024.0;
    }
    unreachable!()
}

/* ---------------- the document ---------------- */

const CSS: &str = "
:root{--bg:#fff;--fg:#1d2330;--muted:#5b6474;--line:#d9dde5;--head:#f3f5f8;--accent:#2457c5}
@media (prefers-color-scheme:dark){:root{--bg:#14171d;--fg:#e4e7ec;--muted:#9aa3b2;--line:#2d333d;--head:#1c2129;--accent:#7ba4ff}}
body{background:var(--bg);color:var(--fg);font:14px/1.5 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;margin:0;padding:24px 16px}
main{max-width:1100px;margin:0 auto}
h1{font-size:24px;margin:0 0 4px}h2{font-size:19px;margin:36px 0 8px;border-bottom:1px solid var(--line);padding-bottom:4px}
h3{font-size:16px;margin:28px 0 6px}h4{font-size:13px;margin:14px 0 4px;color:var(--muted);text-transform:uppercase;letter-spacing:.04em}
a{color:var(--accent)}.muted,.kind{color:var(--muted)}.kind{font-weight:400;font-size:13px;margin-left:6px}
.note{border-left:3px solid var(--accent);background:var(--head);padding:6px 10px;margin:10px 0}
.comment{white-space:pre-wrap;margin:4px 0}
table{border-collapse:collapse;width:100%;margin:4px 0 8px;font-size:13px;display:block;overflow-x:auto}
th,td{border:1px solid var(--line);padding:4px 8px;text-align:left;vertical-align:top}
th{background:var(--head);font-weight:600}
code{font:12px/1.4 ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;white-space:pre-wrap;word-break:break-word}
nav ul{margin:2px 0;padding-left:20px}nav li{margin:1px 0}
";

/// `YYYY-MM-DD HH:MM UTC` for a Unix time.
pub fn utc_stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        rem / 3_600,
        rem % 3_600 / 60
    )
}

/// What the document says it covers, and what it left out up front.
fn scope_line(plan: &Plan) -> String {
    let what = match &plan.scope {
        Some(s) => format!("schema {s}"),
        None => "the whole database".into(),
    };
    let views = if plan.include_views {
        "tables and views"
    } else {
        "tables only (views left out)"
    };
    format!("{} {}: {what}, {views}.", plan.engine, plan.database)
}

fn cap_note(plan: &Plan) -> Option<String> {
    (plan.over_cap > 0).then(|| {
        format!(
            "This document stops at {} objects. {} more in scope are not included; export one schema at a time to see them.",
            thousands(plan.entries.len() as i64),
            thousands(plan.over_cap as i64)
        )
    })
}

/// Title, notes and the table of contents.
pub fn head(f: Format, plan: &Plan, generated: &str) -> String {
    let mut out = String::new();
    let title = format!("Data dictionary: {}", plan.database);
    let counts = |schema: &str| plan.entries.iter().filter(|e| e.schema == schema).count();
    match f {
        Format::Md => {
            let _ = writeln!(out, "# {}\n", md_text(&title));
            let _ = writeln!(
                out,
                "{} Generated {generated}. Structure only: no rows were read. Row counts and sizes are estimates.\n",
                md_text(&scope_line(plan))
            );
            if let Some(note) = cap_note(plan) {
                let _ = writeln!(out, "> **Cut:** {}\n", md_text(&note));
            }
            out.push_str("## Contents\n\n");
            for schema in &plan.schemas {
                let _ = writeln!(
                    out,
                    "- [{}](#{}) ({})",
                    md_text(schema),
                    schema_anchor(schema),
                    counts(schema)
                );
                for e in plan.entries.iter().filter(|e| &e.schema == schema) {
                    let _ = writeln!(
                        out,
                        "  - [{}](#{}) {}",
                        md_text(&e.name),
                        object_anchor(&e.schema, &e.name),
                        e.kind_label()
                    );
                }
            }
            out.push('\n');
        }
        Format::Html => {
            out.push_str("<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
            // Nothing in the file may run or load: no script, no font, no
            // image, no stylesheet but the one below.
            out.push_str("<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'\">\n");
            out.push_str(
                "<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n",
            );
            let _ = writeln!(out, "<title>{}</title>", html(&title));
            let _ = writeln!(out, "<style>{CSS}</style>\n</head>\n<body>\n<main>");
            let _ = writeln!(out, "<h1>{}</h1>", html(&title));
            let _ = writeln!(
                out,
                "<p class=\"muted\">{} Generated {}. Structure only: no rows were read. Row counts and sizes are estimates.</p>",
                html(&scope_line(plan)),
                html(generated)
            );
            if let Some(note) = cap_note(plan) {
                let _ = writeln!(
                    out,
                    "<p class=\"note\"><strong>Cut:</strong> {}</p>",
                    html(&note)
                );
            }
            out.push_str("<nav>\n<h2>Contents</h2>\n<ul>\n");
            for schema in &plan.schemas {
                let _ = write!(
                    out,
                    "<li><a href=\"#{}\">{}</a> <span class=\"muted\">({})</span>",
                    schema_anchor(schema),
                    html(schema),
                    counts(schema)
                );
                let mut any = false;
                for e in plan.entries.iter().filter(|e| &e.schema == schema) {
                    if !any {
                        out.push_str("\n<ul>\n");
                        any = true;
                    }
                    let _ = writeln!(
                        out,
                        "<li><a href=\"#{}\">{}</a> <span class=\"muted\">{}</span></li>",
                        object_anchor(&e.schema, &e.name),
                        html(&e.name),
                        html(e.kind_label())
                    );
                }
                out.push_str(if any { "</ul></li>\n" } else { "</li>\n" });
            }
            out.push_str("</ul>\n</nav>\n");
        }
    }
    out
}

/// The heading a schema's objects sit under.
pub fn schema_heading(f: Format, plan: &Plan, schema: &str) -> String {
    let n = plan.entries.iter().filter(|e| e.schema == schema).count();
    let empty = if n == 0 {
        if plan.include_views {
            " No tables or views."
        } else {
            " No tables."
        }
    } else {
        ""
    };
    match f {
        Format::Md => format!(
            "<a id=\"{}\"></a>\n\n## Schema {}\n\n{}{empty}\n\n",
            schema_anchor(schema),
            md_text(schema),
            if n == 1 {
                "1 object.".to_string()
            } else {
                format!("{} objects.", thousands(n as i64))
            }
        ),
        Format::Html => format!(
            "<section>\n<h2 id=\"{}\">Schema {}</h2>\n<p class=\"muted\">{}{empty}</p>\n",
            schema_anchor(schema),
            html(schema),
            if n == 1 {
                "1 object.".to_string()
            } else {
                format!("{} objects.", thousands(n as i64))
            }
        ),
    }
}

/// Closes a schema's section (HTML only).
pub fn schema_end(f: Format) -> &'static str {
    match f {
        Format::Md => "",
        Format::Html => "</section>\n",
    }
}

/// Builds Markdown or HTML tables without each caller knowing which.
struct Table<'a> {
    f: Format,
    out: &'a mut String,
}

/// A cell's content, escaped for the format when written.
enum Cell<'a> {
    Text(&'a str),
    Code(&'a str),
    /// Already escaped for the format.
    Raw(String),
}

impl<'a> Table<'a> {
    fn start(f: Format, out: &'a mut String, title: &str, cols: &[&str]) -> Self {
        match f {
            Format::Md => {
                let _ = writeln!(out, "**{title}**\n");
                let _ = writeln!(out, "| {} |", cols.join(" | "));
                let _ = writeln!(out, "|{}", " --- |".repeat(cols.len()));
            }
            Format::Html => {
                let _ = writeln!(out, "<h4>{title}</h4>\n<table>\n<thead><tr>");
                for c in cols {
                    let _ = write!(out, "<th scope=\"col\">{c}</th>");
                }
                out.push_str("</tr></thead>\n<tbody>\n");
            }
        }
        Self { f, out }
    }

    fn row(&mut self, cells: &[Cell<'_>]) {
        let text = |c: &Cell<'_>| match (self.f, c) {
            (Format::Md, Cell::Text(s)) => md_text(s),
            (Format::Md, Cell::Code(s)) => md_code(s),
            (Format::Html, Cell::Text(s)) => html(s),
            (Format::Html, Cell::Code("")) => String::new(),
            (Format::Html, Cell::Code(s)) => format!("<code>{}</code>", html(s)),
            (_, Cell::Raw(s)) => s.clone(),
        };
        let cells: Vec<String> = cells.iter().map(text).collect();
        match self.f {
            Format::Md => {
                let _ = writeln!(self.out, "| {} |", cells.join(" | "));
            }
            Format::Html => {
                self.out.push_str("<tr>");
                for c in cells {
                    let _ = write!(self.out, "<td>{c}</td>");
                }
                self.out.push_str("</tr>\n");
            }
        }
    }

    fn end(self) {
        match self.f {
            Format::Md => self.out.push('\n'),
            Format::Html => self.out.push_str("</tbody>\n</table>\n"),
        }
    }
}

fn list(columns: &[String]) -> String {
    columns.join(", ")
}

/// One table or view. `table` is `None` when it was dropped between the
/// listing and its page; `linked` says which objects the file has a section
/// for.
pub fn object(
    f: Format,
    plan: &Plan,
    e: &Entry,
    table: Option<&DictTable>,
    linked: &HashSet<(String, String)>,
) -> String {
    let mut out = String::new();
    let anchor = object_anchor(&e.schema, &e.name);
    let full = format!("{}.{}", e.schema, e.name);
    match f {
        Format::Md => {
            let _ = writeln!(
                out,
                "<a id=\"{anchor}\"></a>\n\n### {} ({})\n",
                md_text(&full),
                e.kind_label()
            );
        }
        Format::Html => {
            let _ = writeln!(
                out,
                "<article>\n<h3 id=\"{anchor}\">{}<span class=\"kind\">{}</span></h3>",
                html(&full),
                html(e.kind_label())
            );
        }
    }
    let Some(t) = table else {
        let gone =
            "Not found when its structure was read: it was dropped or renamed during the export.";
        match f {
            Format::Md => {
                let _ = writeln!(out, "{gone}\n");
            }
            Format::Html => {
                let _ = writeln!(out, "<p class=\"note\">{gone}</p>\n</article>");
            }
        }
        return out;
    };

    // About: comment, estimates, partitions.
    let rows = match t.rows_estimate {
        Some(n) => format!("≈ {}", thousands(n)),
        None if e.kind == "view" => "n/a".into(),
        None => "unknown (not analyzed)".into(),
    };
    let size = t.total_bytes.map(bytes).unwrap_or_else(|| "n/a".into());
    let mut about: Vec<(&str, String)> = vec![("Rows (estimate)", rows)];
    if plan.has_sizes {
        about.push(("Total size", size));
    }
    if e.partitioned {
        about.push(("Partitions", thousands(e.partitions)));
    }
    match f {
        Format::Md => {
            let mut heads = vec!["Comment"];
            heads.extend(about.iter().map(|(k, _)| *k));
            let mut tb = Table::start(f, &mut out, "About", &heads);
            let mut cells = vec![Cell::Text(e.comment.as_deref().unwrap_or(""))];
            cells.extend(about.iter().map(|(_, v)| Cell::Text(v)));
            tb.row(&cells);
            tb.end();
        }
        Format::Html => {
            if let Some(c) = &e.comment {
                let _ = writeln!(out, "<p class=\"comment\">{}</p>", html(c));
            }
            out.push_str("<p class=\"muted\">");
            let parts: Vec<String> = about
                .iter()
                .map(|(k, v)| format!("{}: {}", html(k), html(v)))
                .collect();
            out.push_str(&parts.join(" · "));
            out.push_str("</p>\n");
        }
    }

    let mut tb = Table::start(
        f,
        &mut out,
        "Columns",
        &["Column", "Type", "Nullable", "Default", "Comment"],
    );
    for c in &t.columns {
        tb.row(&[
            Cell::Text(&c.name),
            Cell::Code(&c.db_type),
            Cell::Text(if c.nullable { "yes" } else { "no" }),
            Cell::Code(c.default.as_deref().unwrap_or("")),
            Cell::Text(c.comment.as_deref().unwrap_or("")),
        ]);
    }
    if t.columns.is_empty() {
        tb.row(&[
            Cell::Text("(none)"),
            Cell::Text(""),
            Cell::Text(""),
            Cell::Text(""),
            Cell::Text(""),
        ]);
    }
    tb.end();

    let any_constraint = t.primary_key.is_some()
        || !t.uniques.is_empty()
        || !t.foreign_keys.is_empty()
        || !t.checks.is_empty();
    if any_constraint {
        let mut tb = Table::start(
            f,
            &mut out,
            "Constraints",
            &["Kind", "Name", "Columns", "Definition"],
        );
        let unnamed = "(unnamed)";
        if let Some(pk) = &t.primary_key {
            let cols = list(&pk.columns);
            tb.row(&[
                Cell::Text("primary key"),
                Cell::Text(pk.name.as_deref().unwrap_or(unnamed)),
                Cell::Text(&cols),
                Cell::Text(""),
            ]);
        }
        for u in &t.uniques {
            let cols = list(&u.columns);
            tb.row(&[
                Cell::Text("unique"),
                Cell::Text(u.name.as_deref().unwrap_or(unnamed)),
                Cell::Text(&cols),
                Cell::Text(""),
            ]);
        }
        for fk in &t.foreign_keys {
            let cols = list(&fk.columns);
            let target = format!("{}.{}", fk.ref_schema, fk.ref_table);
            let ref_cols = list(&fk.ref_columns);
            let is_linked = linked.contains(&(fk.ref_schema.clone(), fk.ref_table.clone()));
            let href = object_anchor(&fk.ref_schema, &fk.ref_table);
            let refs = match (f, is_linked) {
                (Format::Md, true) => {
                    format!("→ [{}](#{href}) ({})", md_text(&target), md_text(&ref_cols))
                }
                (Format::Md, false) => format!("→ {} ({})", md_text(&target), md_text(&ref_cols)),
                (Format::Html, true) => format!(
                    "→ <a href=\"#{href}\">{}</a> ({})",
                    html(&target),
                    html(&ref_cols)
                ),
                (Format::Html, false) => format!("→ {} ({})", html(&target), html(&ref_cols)),
            };
            let def = match f {
                Format::Md => format!("{refs}<br>{}", md_code(&fk.definition)),
                Format::Html => format!("{refs}<br><code>{}</code>", html(&fk.definition)),
            };
            tb.row(&[
                Cell::Text("foreign key"),
                Cell::Text(fk.name.as_deref().unwrap_or(unnamed)),
                Cell::Text(&cols),
                Cell::Raw(def),
            ]);
        }
        for ck in &t.checks {
            tb.row(&[
                Cell::Text("check"),
                Cell::Text(ck.name.as_deref().unwrap_or(unnamed)),
                Cell::Text(""),
                Cell::Code(&ck.definition),
            ]);
        }
        tb.end();
    }

    if !t.indexes.is_empty() {
        let mut tb = Table::start(f, &mut out, "Indexes", &["Index", "Definition"]);
        for ix in &t.indexes {
            tb.row(&[Cell::Text(&ix.name), Cell::Code(&ix.definition)]);
        }
        tb.end();
    }
    if f == Format::Html {
        out.push_str("</article>\n");
    }
    out
}

/// The end of the document, with anything that was cut on the way.
pub fn tail(f: Format, cut_by_size: usize) -> String {
    let note = (cut_by_size > 0).then(|| {
        format!(
            "The file reached its size limit of {} MB, so the last {} objects in the contents were not written. Export one schema at a time to see them.",
            BYTE_CAP / (1024 * 1024),
            thousands(cut_by_size as i64)
        )
    });
    match f {
        Format::Md => note
            .map(|n| format!("> **Cut:** {}\n", md_text(&n)))
            .unwrap_or_default(),
        Format::Html => {
            let mut out = String::new();
            if let Some(n) = note {
                let _ = writeln!(
                    out,
                    "<p class=\"note\"><strong>Cut:</strong> {}</p>",
                    html(&n)
                );
            }
            out.push_str("</main>\n</body>\n</html>\n");
            out
        }
    }
}

/// A file name for the save panel, from the database's name.
pub fn default_file_name(database: &str, scope: Option<&str>, f: Format) -> String {
    let base = match scope {
        Some(s) => format!("{database}-{s}"),
        None => database.to_string(),
    };
    let safe: String = base
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches('.');
    let safe = if safe.is_empty() { "database" } else { safe };
    format!("{safe}-dictionary.{}", f.extension())
}

/* ---------------- the streamed export ---------------- */

/// An export between `dictionary_begin` and its last step.
pub struct Job {
    f: Format,
    plan: Plan,
    linked: HashSet<(String, String)>,
    sink: crate::ExportSink,
    generation: u64,
    /// Index of the next entry to describe.
    next: usize,
    /// Index into `plan.schemas` of the next schema heading to write.
    next_schema: usize,
    written: usize,
    /// A step is waiting on the database.
    busy: bool,
}

#[derive(Default)]
pub struct DictionaryState(std::sync::Mutex<Option<Job>>);

#[derive(serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Begun {
    pub path: String,
    pub total: usize,
    pub over_cap: usize,
}

#[derive(serde::Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Stepped {
    pub done: usize,
    pub total: usize,
    pub finished: bool,
    /// Objects past the byte cap, not written (only once `finished`).
    pub cut_by_size: usize,
    /// The export was abandoned while this step waited on the database.
    pub cancelled: bool,
}

impl Job {
    fn write(&mut self, chunk: &str) -> Result<(), String> {
        self.written += chunk.len();
        self.sink.write(chunk).map_err(|e| e.to_string())
    }

    /// Schema headings up to and including `schema`, for schemas not yet
    /// started (empty ones included, so every schema has its section).
    fn open_schemas_through(&mut self, schema: Option<&str>) -> Result<(), String> {
        while self.next_schema < self.plan.schemas.len() {
            let s = self.plan.schemas[self.next_schema].clone();
            if self.next_schema > 0 {
                let end = schema_end(self.f);
                self.write(end)?;
            }
            let heading = schema_heading(self.f, &self.plan, &s);
            self.write(&heading)?;
            self.next_schema += 1;
            if Some(s.as_str()) == schema {
                break;
            }
        }
        Ok(())
    }

    /// The next page: one schema's run of entries, at most `PAGE`.
    fn page(&self) -> (String, Vec<String>) {
        let rest = &self.plan.entries[self.next..];
        let schema = rest[0].schema.clone();
        let names = rest
            .iter()
            .take(PAGE)
            .take_while(|e| e.schema == schema)
            .map(|e| e.name.clone())
            .collect();
        (schema, names)
    }

    /// Append a described page. Returns whether the byte cap stopped it.
    fn append(&mut self, tables: Vec<DictTable>, count: usize) -> Result<bool, String> {
        let schema = self.plan.entries[self.next].schema.clone();
        self.open_schemas_through(Some(&schema))?;
        for _ in 0..count {
            if self.written >= BYTE_CAP {
                return Ok(true);
            }
            let e = &self.plan.entries[self.next];
            let t = tables.iter().find(|t| t.name == e.name);
            let chunk = object(self.f, &self.plan, e, t, &self.linked);
            self.write(&chunk)?;
            self.next += 1;
        }
        Ok(self.written >= BYTE_CAP && self.next < self.plan.entries.len())
    }

    /// Everything after the last object written.
    fn close(&mut self) -> Result<usize, String> {
        let cut = self.plan.entries.len() - self.next;
        if cut == 0 {
            // Trailing empty schemas still get their heading.
            self.open_schemas_through(None)?;
        }
        if self.next_schema > 0 {
            let end = schema_end(self.f);
            self.write(end)?;
        }
        let tail = tail(self.f, cut);
        self.write(&tail)?;
        Ok(cut)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// List what will be written, ask where to save it, and write the title and
/// contents. `None` when the user cancelled the save panel (nothing written).
#[tauri::command]
pub async fn dictionary_begin(
    app: tauri::AppHandle,
    format: Format,
    schema: Option<String>,
    include_views: bool,
) -> Result<Option<Begun>, String> {
    use tauri::Manager;
    let pg = app.state::<crate::pg::PgState>();
    let state = app.state::<DictionaryState>();
    if state
        .0
        .lock()
        .map_err(|_| "dictionary lock poisoned")?
        .is_some()
    {
        return Err("A data dictionary export is already in progress.".into());
    }
    if !crate::pg::is_live(&pg) {
        return Err("Connect to a database first.".into());
    }
    let schema = schema.filter(|s| !s.is_empty());
    let listing = crate::pg::dictionary_listing(&pg, schema.as_deref()).await?;
    let plan = Plan::new(
        listing.database,
        listing.engine.display_name(),
        listing.engine == crate::engine::Engine::Postgres,
        schema.clone(),
        include_views,
        listing.schemas,
        OBJECT_CAP,
    );

    let name = default_file_name(&plan.database, schema.as_deref(), format);
    let dialog_app = app.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || {
        use tauri_plugin_dialog::DialogExt;
        let (label, ext) = match format {
            Format::Md => ("Markdown", "md"),
            Format::Html => ("HTML", "html"),
        };
        dialog_app
            .dialog()
            .file()
            .set_file_name(&name)
            .add_filter(label, &[ext])
            .blocking_save_file()
    })
    .await
    .map_err(|e| e.to_string())?;
    let Some(fp) = picked else {
        return Ok(None);
    };
    let path = fp.into_path().map_err(|e| e.to_string())?;

    let mut slot = state.0.lock().map_err(|_| "dictionary lock poisoned")?;
    if slot.is_some() {
        return Err("A data dictionary export is already in progress.".into());
    }
    let sink = crate::ExportSink::create(path.clone()).map_err(|e| e.to_string())?;
    let mut job = Job {
        f: format,
        linked: plan.targets(),
        plan,
        sink,
        generation: listing.generation,
        next: 0,
        next_schema: 0,
        written: 0,
        busy: false,
    };
    let head = head(format, &job.plan, &utc_stamp(now_secs()));
    if let Err(e) = job.write(&head) {
        job.sink.abort();
        return Err(e);
    }
    let begun = Begun {
        path: path.to_string_lossy().into_owned(),
        total: job.plan.entries.len(),
        over_cap: job.plan.over_cap,
    };
    *slot = Some(job);
    Ok(Some(begun))
}

/// Describe and append the next page. The last step writes the end of the
/// document and closes the file.
#[tauri::command]
pub async fn dictionary_step(app: tauri::AppHandle) -> Result<Stepped, String> {
    use tauri::Manager;
    let pg = app.state::<crate::pg::PgState>();
    let state = app.state::<DictionaryState>();
    let (generation, schema, names, total) = {
        let mut slot = state.0.lock().map_err(|_| "dictionary lock poisoned")?;
        let job = slot
            .as_mut()
            .ok_or("No data dictionary export is in progress.")?;
        if job.busy {
            return Err("A step of this export is already running.".into());
        }
        let total = job.plan.entries.len();
        if job.next >= total {
            (job.generation, String::new(), Vec::new(), total)
        } else {
            job.busy = true;
            let (schema, names) = job.page();
            (job.generation, schema, names, total)
        }
    };

    // The database is asked with no lock of ours held: a Cancel meanwhile
    // takes the job away, and this step then writes nothing.
    let described = if names.is_empty() {
        Ok(Vec::new())
    } else {
        crate::pg::dictionary_describe(&pg, generation, &schema, &names).await
    };

    let mut slot = state.0.lock().map_err(|_| "dictionary lock poisoned")?;
    let Some(job) = slot.as_mut() else {
        return Ok(Stepped {
            done: 0,
            total,
            finished: false,
            cut_by_size: 0,
            cancelled: true,
        });
    };
    job.busy = false;
    let outcome = described.and_then(|tables| {
        let capped = if names.is_empty() {
            false
        } else {
            job.append(tables, names.len())?
        };
        Ok(capped || job.next >= total)
    });
    match outcome {
        Ok(false) => Ok(Stepped {
            done: job.next,
            total,
            finished: false,
            cut_by_size: 0,
            cancelled: false,
        }),
        Ok(true) => {
            let mut job = slot.take().expect("checked above");
            let finished = job.close().and_then(|cut| {
                let done = job.next;
                job.sink.finish().map_err(|e| e.to_string())?;
                Ok((done, cut))
            });
            match finished {
                Ok((done, cut)) => Ok(Stepped {
                    done,
                    total,
                    finished: true,
                    cut_by_size: cut,
                    cancelled: false,
                }),
                Err(e) => Err(e),
            }
        }
        Err(e) => {
            // A half-written dictionary reads as complete: remove it.
            if let Some(job) = slot.take() {
                job.sink.abort();
            }
            Err(e)
        }
    }
}

/// Stop the export and remove the partial file.
#[tauri::command]
pub fn dictionary_abort(state: tauri::State<'_, DictionaryState>) -> Result<(), String> {
    let mut slot = state.0.lock().map_err(|_| "dictionary lock poisoned")?;
    if let Some(job) = slot.take() {
        job.sink.abort();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use tuplenest_driver_api::{DictCheck, DictColumn, DictForeignKey, DictIndex, DictKey};

    const HOSTILE: &str = "<script>alert('x')</script> \"q\" & | `tick` *b* [l](u)";

    fn listing() -> Vec<(String, Vec<serde_json::Value>)> {
        vec![
            (
                "public".into(),
                vec![
                    json!({"name": "orders", "kind": "table", "comment": "Customer orders", "isPartitioned": false, "partitionCount": 0}),
                    json!({"name": "users", "kind": "table", "comment": null}),
                    json!({"name": "active_users", "kind": "view", "comment": null}),
                    json!({"name": "orders_id_seq", "kind": "sequence"}),
                    json!({"name": HOSTILE, "kind": "table", "comment": HOSTILE}),
                ],
            ),
            ("empty".into(), vec![]),
        ]
    }

    fn plan(views: bool) -> Plan {
        Plan::new(
            "appdb".into(),
            "PostgreSQL",
            true,
            None,
            views,
            listing(),
            OBJECT_CAP,
        )
    }

    fn orders() -> DictTable {
        DictTable {
            name: "orders".into(),
            columns: vec![
                DictColumn {
                    name: "id".into(),
                    db_type: "bigint".into(),
                    nullable: false,
                    default: Some("GENERATED ALWAYS AS IDENTITY".into()),
                    comment: None,
                },
                DictColumn {
                    name: "user_id".into(),
                    db_type: "bigint".into(),
                    nullable: false,
                    default: None,
                    comment: Some("who | placed it".into()),
                },
                DictColumn {
                    name: "status".into(),
                    db_type: "text".into(),
                    nullable: true,
                    default: Some("'new'::text".into()),
                    comment: None,
                },
            ],
            primary_key: Some(DictKey {
                name: Some("orders_pkey".into()),
                columns: vec!["id".into()],
            }),
            uniques: vec![],
            foreign_keys: vec![
                DictForeignKey {
                    name: Some("orders_user_fk".into()),
                    columns: vec!["user_id".into()],
                    ref_schema: "public".into(),
                    ref_table: "users".into(),
                    ref_columns: vec!["id".into()],
                    definition: "FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE"
                        .into(),
                },
                DictForeignKey {
                    name: Some("orders_region_fk".into()),
                    columns: vec!["region".into()],
                    ref_schema: "geo".into(),
                    ref_table: "regions".into(),
                    ref_columns: vec!["code".into()],
                    definition: "FOREIGN KEY (region) REFERENCES geo.regions(code)".into(),
                },
            ],
            checks: vec![DictCheck {
                name: Some("status_ok".into()),
                definition: "CHECK ((status = ANY (ARRAY['new'::text, 'a|b'::text])))".into(),
            }],
            indexes: vec![DictIndex {
                name: "orders_pkey".into(),
                definition: "CREATE UNIQUE INDEX orders_pkey ON public.orders USING btree (id)"
                    .into(),
            }],
            rows_estimate: Some(1_234_567),
            total_bytes: Some(5 * 1024 * 1024),
        }
    }

    fn hostile() -> DictTable {
        DictTable {
            name: HOSTILE.into(),
            columns: vec![DictColumn {
                name: HOSTILE.into(),
                db_type: "text".into(),
                nullable: true,
                default: Some(format!("'{HOSTILE}'")),
                comment: Some(HOSTILE.into()),
            }],
            checks: vec![DictCheck {
                name: Some(HOSTILE.into()),
                definition: format!("CHECK (x <> '{HOSTILE}')"),
            }],
            ..Default::default()
        }
    }

    /// The whole document, as the steps would write it.
    fn document(f: Format, p: &Plan, tables: &[DictTable]) -> String {
        let linked = p.targets();
        let mut out = head(f, p, "2026-11-29 12:00 UTC");
        for (i, schema) in p.schemas.iter().enumerate() {
            if i > 0 {
                out.push_str(schema_end(f));
            }
            out.push_str(&schema_heading(f, p, schema));
            for e in p.entries.iter().filter(|e| &e.schema == schema) {
                let t = tables.iter().find(|t| t.name == e.name);
                out.push_str(&object(f, p, e, t, &linked));
            }
        }
        out.push_str(schema_end(f));
        out.push_str(&tail(f, 0));
        out
    }

    #[test]
    fn the_plan_keeps_tables_and_views_and_drops_sequences() {
        let p = plan(true);
        let names: Vec<&str> = p.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["orders", "users", "active_users", HOSTILE]);
        assert_eq!(p.schemas, ["public", "empty"]);
        let p = plan(false);
        assert!(p.entries.iter().all(|e| e.kind != "view"));
        assert_eq!(p.entries.len(), 3);
    }

    #[test]
    fn the_object_cap_counts_what_it_leaves_out() {
        let p = Plan::new("db".into(), "PostgreSQL", true, None, true, listing(), 2);
        assert_eq!(p.entries.len(), 2);
        assert_eq!(p.over_cap, 2);
        for f in [Format::Md, Format::Html] {
            let doc = document(f, &p, &[]);
            assert!(doc.contains("stops at 2 objects. 2 more"), "{doc}");
        }
        // A table past the cap is in no contents line and gets no link.
        assert!(!p
            .targets()
            .contains(&("public".into(), "active_users".into())));
    }

    #[test]
    fn views_are_left_out_when_asked_and_the_document_says_so() {
        for f in [Format::Md, Format::Html] {
            let doc = document(f, &plan(false), &[orders()]);
            assert!(!doc.contains("active_users"), "{doc}");
            assert!(doc.contains("views left out"));
            let doc = document(f, &plan(true), &[orders()]);
            assert!(doc.contains("active_users"));
        }
    }

    #[test]
    fn the_contents_link_every_schema_and_object() {
        let p = plan(true);
        let md = document(Format::Md, &p, &[orders()]);
        assert!(md.contains("## Contents"));
        assert!(md.contains("- [public](#s-public) (4)"));
        assert!(md.contains("- [empty](#s-empty) (0)"));
        assert!(md.contains("  - [orders](#t-public-orders) table"));
        assert!(
            md.contains("  - [active\\_users](#t-public-active_5fusers) view")
                || md.contains("  - [active_users](#t-public-active_5fusers) view")
        );
        // Every TOC target exists as an anchor.
        for e in &p.entries {
            let a = object_anchor(&e.schema, &e.name);
            assert!(md.contains(&format!("<a id=\"{a}\"></a>")), "{a}");
        }
        let html = document(Format::Html, &p, &[orders()]);
        assert!(html.contains("<a href=\"#t-public-orders\">orders</a>"));
        assert!(html.contains("<h3 id=\"t-public-orders\">"));
        assert!(html.contains("<h2 id=\"s-empty\">Schema empty</h2>"));
        assert!(html.contains("No tables or views."));
    }

    #[test]
    fn foreign_keys_link_to_their_target_only_when_the_document_has_it() {
        let p = plan(true);
        let md = document(Format::Md, &p, &[orders()]);
        assert!(
            md.contains("→ [public.users](#t-public-users) (id)"),
            "{md}"
        );
        // geo.regions is not in the document: named, not linked.
        assert!(md.contains("→ geo.regions (code)"));
        assert!(!md.contains("#t-geo-regions"));
        let html = document(Format::Html, &p, &[orders()]);
        assert!(html.contains("→ <a href=\"#t-public-users\">public.users</a> (id)"));
        assert!(html.contains("→ geo.regions (code)"));
        assert!(!html.contains("href=\"#t-geo-regions\""));
    }

    #[test]
    fn columns_constraints_indexes_and_estimates_are_all_there() {
        let md = document(Format::Md, &plan(true), &[orders()]);
        assert!(
            md.contains("| id | `bigint` | no | `GENERATED ALWAYS AS IDENTITY` |  |"),
            "{md}"
        );
        assert!(md.contains("| status | `text` | yes | `'new'::text` |  |"));
        assert!(md.contains("who \\| placed it"));
        assert!(md.contains("| primary key | orders_pkey | id |  |"));
        assert!(md.contains("`CHECK ((status = ANY (ARRAY['new'::text, 'a\\|b'::text])))`"));
        assert!(md.contains(
            "| orders_pkey | `CREATE UNIQUE INDEX orders_pkey ON public.orders USING btree (id)` |"
        ));
        assert!(md.contains("≈ 1,234,567"));
        assert!(md.contains("5.0 MB"));
        assert!(md.contains("Customer orders"));
        let html = document(Format::Html, &plan(true), &[orders()]);
        assert!(html.contains("<td>id</td><td><code>bigint</code></td><td>no</td>"));
        assert!(html.contains("Rows (estimate): ≈ 1,234,567 · Total size: 5.0 MB"));
    }

    #[test]
    fn an_object_dropped_mid_export_says_so() {
        let md = document(Format::Md, &plan(true), &[]);
        assert!(md.contains("dropped or renamed during the export"));
    }

    #[test]
    fn sqlite_documents_have_no_size_column() {
        let p = Plan::new(
            "app.db".into(),
            "SQLite",
            false,
            None,
            true,
            listing(),
            OBJECT_CAP,
        );
        let md = document(Format::Md, &p, &[orders()]);
        assert!(!md.contains("Total size"));
        let html = document(Format::Html, &p, &[orders()]);
        assert!(!html.contains("Total size"));
    }

    #[test]
    fn html_escapes_every_name_comment_and_definition() {
        let html = document(Format::Html, &plan(true), &[orders(), hostile()]);
        // Nothing hostile survives as markup...
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("alert('x')"));
        // ...it is all there as text.
        assert!(html.contains(
            "&lt;script&gt;alert(&#39;x&#39;)&lt;/script&gt; &quot;q&quot; &amp; | `tick`"
        ));
        // No scripts, no external loads, and a CSP that forbids both.
        assert!(html.contains("default-src 'none'; style-src 'unsafe-inline'"));
        for bad in [
            "<script", "src=", "<link", "@import", "url(", "http://", "https://",
        ] {
            assert!(!html.contains(bad), "{bad}");
        }
        // The anchor of a hostile name is plain id characters.
        let a = object_anchor("public", HOSTILE);
        assert!(a
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
        assert!(html.contains(&format!("id=\"{a}\"")));
    }

    #[test]
    fn markdown_escapes_pipes_backticks_and_markup() {
        let md = document(Format::Md, &plan(true), &[hostile()]);
        // Raw `<script>` survives only inside code spans, where Markdown
        // shows it as text.
        let outside_code = md
            .replace(&md_code(&format!("'{HOSTILE}'")), "")
            .replace(&md_code(&format!("CHECK (x <> '{HOSTILE}')")), "");
        assert!(!outside_code.contains("<script>"), "{md}");
        assert!(md.contains(
            "\\<script\\>alert('x')\\</script\\> \"q\" \\& \\| \\`tick\\` \\*b\\* \\[l\\](u)"
        ));
        // Every row of every table has exactly as many cell separators as
        // its header: no name, comment or definition split a cell.
        let pipes = |line: &str| {
            line.char_indices()
                .filter(|&(i, c)| c == '|' && (i == 0 || line.as_bytes()[i - 1] != b'\\'))
                .count()
        };
        let mut header: Option<usize> = None;
        let mut rows = 0;
        for line in md.lines() {
            if !line.starts_with('|') {
                header = None;
                continue;
            }
            match header {
                None => header = Some(pipes(line)),
                Some(n) => {
                    assert_eq!(pipes(line), n, "{line}");
                    rows += 1;
                }
            }
        }
        // About, Columns and Constraints of the hostile table, each with
        // its `---` line.
        assert!(rows >= 6, "{rows}");
    }

    #[test]
    fn md_text_and_md_code_rules() {
        assert_eq!(md_text("order_items"), "order_items");
        assert_eq!(md_text("_tmp_"), "\\_tmp\\_");
        assert_eq!(md_text("a|b`c"), "a\\|b\\`c");
        assert_eq!(md_text("l1\nl2\r\nl3"), "l1<br>l2<br>l3");
        assert_eq!(md_text("# not a heading"), "\\# not a heading");
        assert_eq!(md_code("int"), "`int`");
        assert_eq!(md_code("a`b"), "``a`b``");
        assert_eq!(md_code("`x`"), "`` `x` ``");
        assert_eq!(md_code("a|b"), "`a\\|b`");
        assert_eq!(md_code("a\nb"), "`a b`");
        assert_eq!(md_code(""), "");
    }

    #[test]
    fn long_text_is_cut_and_says_so() {
        let long = "x".repeat(TEXT_CAP + 50);
        let out = html(&long);
        assert!(out.ends_with(&format!("… (cut at {TEXT_CAP} characters)")));
        assert_eq!(out.matches('x').count(), TEXT_CAP);
    }

    #[test]
    fn anchors_are_one_to_one() {
        assert_ne!(object_anchor("a", "Users"), object_anchor("a", "users"));
        assert_ne!(object_anchor("a-b", "c"), object_anchor("a", "b-c"));
        assert_ne!(object_anchor("a_2e", "b"), object_anchor("a.", "b"));
        assert_eq!(schema_anchor("public"), "s-public");
    }

    #[test]
    fn numbers_stamps_and_file_names() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(-1234567), "-1,234,567");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(8192), "8.0 KB");
        assert_eq!(bytes(300 * 1024 * 1024), "300 MB");
        assert_eq!(utc_stamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_stamp(1_795_964_400), "2026-11-29 15:00 UTC");
        assert_eq!(
            default_file_name("appdb", None, Format::Md),
            "appdb-dictionary.md"
        );
        assert_eq!(
            default_file_name("a/b", Some("pub lic"), Format::Html),
            "a_b-pub_lic-dictionary.html"
        );
        assert_eq!(
            default_file_name("..", None, Format::Md),
            "database-dictionary.md"
        );
    }

    /// A job writing to a real file, without Tauri: the paging, the byte cap
    /// and the end of the document.
    fn job(p: Plan, f: Format, path: std::path::PathBuf) -> Job {
        Job {
            f,
            linked: p.targets(),
            plan: p,
            sink: crate::ExportSink::create(path).unwrap(),
            generation: 1,
            next: 0,
            next_schema: 0,
            written: 0,
            busy: false,
        }
    }

    fn big_listing(n: usize) -> Vec<(String, Vec<serde_json::Value>)> {
        vec![
            (
                "a".into(),
                (0..n)
                    .map(|i| json!({"name": format!("t{i:05}"), "kind": "table"}))
                    .collect(),
            ),
            ("b".into(), vec![json!({"name": "only", "kind": "table"})]),
        ]
    }

    #[test]
    fn ten_thousand_tables_page_by_schema_and_stop_at_the_cap() {
        let p = Plan::new(
            "big".into(),
            "PostgreSQL",
            true,
            None,
            true,
            big_listing(10_000),
            OBJECT_CAP,
        );
        assert_eq!(p.entries.len(), OBJECT_CAP);
        assert_eq!(p.over_cap, 10_001 - OBJECT_CAP);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.md");
        let mut j = job(p, Format::Md, path.clone());
        let head = head(Format::Md, &j.plan, "now");
        j.write(&head).unwrap();
        let mut steps = 0;
        while j.next < j.plan.entries.len() {
            let (schema, names) = j.page();
            assert!(names.len() <= PAGE);
            assert_eq!(schema, "a");
            let tables = names
                .iter()
                .map(|n| DictTable {
                    name: n.clone(),
                    ..Default::default()
                })
                .collect();
            assert!(!j.append(tables, names.len()).unwrap());
            steps += 1;
        }
        assert_eq!(steps, OBJECT_CAP / PAGE);
        assert_eq!(j.close().unwrap(), 0);
        j.sink.finish().unwrap();
        let doc = std::fs::read_to_string(&path).unwrap();
        assert!(doc.contains("stops at 5,000 objects. 5,001 more"));
        assert!(doc.contains("### a.t04999 (table)"));
        assert!(!doc.contains("t05000"));
        // Schema b had nothing under the cap, and still has its heading.
        assert!(doc.contains("## Schema b"));
    }

    #[test]
    fn the_byte_cap_stops_writing_and_the_tail_says_how_many() {
        let p = Plan::new(
            "db".into(),
            "PostgreSQL",
            true,
            None,
            true,
            big_listing(10),
            OBJECT_CAP,
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cap.html");
        let mut j = job(p, Format::Html, path.clone());
        let head = head(Format::Html, &j.plan, "now");
        j.write(&head).unwrap();
        // Pretend the file is nearly full: a few objects fit, then the cap.
        j.written = BYTE_CAP - 1_200;
        let (_, names) = j.page();
        let tables = names
            .iter()
            .map(|n| DictTable {
                name: n.clone(),
                ..Default::default()
            })
            .collect();
        assert!(j.append(tables, names.len()).unwrap());
        let written = j.next;
        assert!((1..10).contains(&written), "{written}");
        let cut = j.close().unwrap();
        // The rest of schema a, and the one table in b.
        assert_eq!(cut, 11 - written);
        j.sink.finish().unwrap();
        let doc = std::fs::read_to_string(&path).unwrap();
        assert!(doc.contains("a.t00000"));
        assert!(!doc.contains(&format!("a.t{written:05}<")));
        assert!(doc.contains(&format!(
            "the last {cut} objects in the contents were not written"
        )));
        assert!(doc.trim_end().ends_with("</html>"));
    }

    #[test]
    fn a_page_never_spans_two_schemas() {
        let p = Plan::new(
            "db".into(),
            "PostgreSQL",
            true,
            None,
            true,
            big_listing(3),
            OBJECT_CAP,
        );
        let dir = tempfile::tempdir().unwrap();
        let mut j = job(p, Format::Md, dir.path().join("x.md"));
        let (s, names) = j.page();
        assert_eq!((s.as_str(), names.len()), ("a", 3));
        j.append(Vec::new(), 3).unwrap();
        let (s, names) = j.page();
        assert_eq!((s.as_str(), names), ("b", vec!["only".to_string()]));
    }
}
