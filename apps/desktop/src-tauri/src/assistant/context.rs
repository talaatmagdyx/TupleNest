//! What the assistant is allowed to send, and the one place it is assembled.
//!
//! The privacy rule (README "The assistant", PRIVACY.md) is enforced here, by
//! construction: a prompt is built from exactly these inputs and nothing else.
//!
//! - the message the user typed, and earlier turns of the same panel
//!   conversation;
//! - the editor's SQL, for the actions that use it;
//! - for Fix (and Ask about this result on a failed statement), the error's
//!   title, SQLSTATE and the server's message — with the
//!   `Detail:` and `Context:` lines removed, because those carry row values
//!   (`Key (email)=(alice@example.com) already exists`);
//! - schema names: schema, table and column names and column types of the
//!   connected database, read from the metadata cache and capped;
//! - only with the "Keys, indexes and table sizes" setting on (off by
//!   default, `AssistantConfig::schema_details`): for each relation the cache
//!   has them for, its primary key, foreign-key and unique constraint
//!   definitions, `CREATE INDEX` definitions (which can quote the constant of
//!   a partial index's `WHERE`), the planner's row estimate and its size.
//!   Dropped first when the digest is over its cap. CHECK constraints are not
//!   sent;
//! - for Ask about this plan (`explainPlan`) only, and only when the user
//!   presses that button: the text of one query plan (`EXPLAIN` output, text
//!   or JSON), capped. A plan holds node types, costs, timings, row counts and
//!   buffers, and any constants in its conditions — which can include
//!   constants from a view definition or a row-level-security policy the
//!   query touches. It is never result rows: the WebView sends it only from
//!   the Plan tab, the Explain view, or a result that is itself `EXPLAIN`
//!   output. A `plan` on any other action is refused by [`validate`] and
//!   ignored by [`build_prompt`];
//! - for Ask about this result (`askResult`) only, and only when the user
//!   presses that button: the result's shape as structured fields
//!   ([`ResultShape`]) — column names and types, the row count, whether
//!   reading stopped at the row limit, the duration and rows affected — and,
//!   for a failed statement, the error sanitized as for Fix. The text is
//!   written here from those fields; the shape type refuses unknown fields,
//!   so a cell value has no way in. Refused on any other action, and
//!   ignored by [`build_prompt`] outside this one.
//!
//! There is no parameter through which a result cell, a history entry, a
//! connection's host, user or password, or another connection's schema could
//! arrive. The schema digest reads one cache key — the live session's — and
//! from each cached entry takes `name`, `kind` and `dbType` only — comments,
//! index definitions, size and row estimates stay behind — unless the
//! details setting is on, when [`SchemaDetails`] lists what else is read.
//! Comments never leave.

use serde::{Deserialize, Serialize};
use tuplenest_metadata_cache::MetadataCache;

/// Most characters of the user's own message.
pub const MESSAGE_CAP: usize = 8_000;
/// Most characters of editor SQL.
pub const SQL_CAP: usize = 20_000;
/// Most characters of the (sanitized) error.
pub const ERROR_CAP: usize = 2_000;
/// Most characters of the schema digest.
pub const SCHEMA_CAP: usize = 12_000;
/// Most characters of a query plan (Ask about this plan only).
pub const PLAN_CAP: usize = 32_000;
/// Earlier turns kept, and the most characters of each.
pub const TURNS_KEPT: usize = 6;
pub const TURN_CAP: usize = 4_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    /// Free-form question in the panel.
    Chat,
    /// What a query does and why it may be slow.
    Explain,
    /// Correct a statement that failed.
    Fix,
    /// SQL from a plain-English request.
    Write,
    /// Review a query plan the user chose to send. The only action that
    /// carries `plan`.
    #[serde(rename = "explainPlan")]
    ExplainPlan,
    /// Ask about a result from its shape alone. The only action that carries
    /// `result`.
    #[serde(rename = "askResult")]
    AskResult,
}

impl Action {
    /// Every action, for anything that must cover them all (the Claude Code
    /// provider's list of system prompts).
    pub const ALL: [Action; 6] = [
        Action::Chat,
        Action::Explain,
        Action::Fix,
        Action::Write,
        Action::ExplainPlan,
        Action::AskResult,
    ];
}

/// Most columns of a result shape listed, and the most characters of a
/// column's name or type.
pub const SHAPE_COLUMNS: usize = 200;
pub const SHAPE_NAME_CAP: usize = 128;

/// One column of a result: its name and type, never a value.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShapeColumn {
    pub name: String,
    #[serde(default)]
    pub db_type: String,
}

/// The shape of a finished result, for Ask about this result. Structured,
/// so the prompt text is written here and not by the WebView; unknown
/// fields (a `rows` array, a sample) are refused when the request is read.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResultShape {
    #[serde(default)]
    pub columns: Vec<ShapeColumn>,
    /// Rows the query returned (as far as they were read).
    #[serde(default)]
    pub row_count: u64,
    /// True when reading stopped at the app's row limit and the server had
    /// more.
    #[serde(default)]
    pub stopped_at_limit: bool,
    #[serde(default)]
    pub elapsed_ms: Option<u64>,
    #[serde(default)]
    pub rows_affected: Option<u64>,
    /// The statement failed; its error is in `AskInput::error`.
    #[serde(default)]
    pub failed: bool,
}

impl ResultShape {
    /// The `<result>` text, built here from the fields above only.
    fn text(&self) -> String {
        let mut out = String::new();
        if self.failed {
            out.push_str("the statement failed; there is no result\n");
        } else if self.columns.is_empty() {
            out.push_str("no columns (a statement that returns no rows)\n");
        } else {
            let cols = self
                .columns
                .iter()
                .take(SHAPE_COLUMNS)
                .map(|c| {
                    let name = cap_text(c.name.trim(), SHAPE_NAME_CAP);
                    let ty = cap_text(c.db_type.trim(), SHAPE_NAME_CAP);
                    if ty.is_empty() {
                        name
                    } else {
                        format!("{name} {ty}")
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let more = self.columns.len().saturating_sub(SHAPE_COLUMNS);
            let more = if more > 0 {
                format!(", …and {more} more")
            } else {
                String::new()
            };
            out.push_str(&format!("columns ({}): {cols}{more}\n", self.columns.len()));
            out.push_str(&format!("rows: {}", self.row_count));
            if self.stopped_at_limit {
                out.push_str(", reading stopped at the app's row limit: the query returns more");
            }
            out.push('\n');
        }
        if let Some(n) = self.rows_affected {
            out.push_str(&format!("rows affected: {n}\n"));
        }
        if let Some(ms) = self.elapsed_ms {
            out.push_str(&format!("duration: {ms} ms\n"));
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Turn {
    pub role: Role,
    pub text: String,
}

/// What the WebView asks for. Every field is text the user can see on screen
/// in the panel or the editor; nothing here is read from a result, except
/// `plan`, which is a query plan the user explicitly chose to send.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskInput {
    pub action: Action,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub sql: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub turns: Vec<Turn>,
    /// The query plan, for [`Action::ExplainPlan`] only.
    #[serde(default)]
    pub plan: Option<String>,
    /// A result's shape, for [`Action::AskResult`] only.
    #[serde(default)]
    pub result: Option<ResultShape>,
}

/// Refuse an input whose fields do not belong to its action: a plan is
/// accepted for Ask about this plan only, a result shape for Ask about this
/// result only, and each of those actions needs its own.
pub fn validate(input: &AskInput) -> Result<(), String> {
    if input.action != Action::ExplainPlan && input.plan.is_some() {
        return Err("A query plan is sent only with Ask about this plan.".into());
    }
    if input.action != Action::AskResult && input.result.is_some() {
        return Err("A result's shape is sent only with Ask about this result.".into());
    }
    match input.action {
        Action::ExplainPlan if input.plan.as_deref().is_none_or(|p| p.trim().is_empty()) => {
            Err("There is no query plan to send.".into())
        }
        Action::AskResult if input.result.is_none() => {
            Err("There is no result to ask about.".into())
        }
        _ => Ok(()),
    }
}

/// A provider-neutral prompt: a system text and alternating messages that
/// start and end with the user.
#[derive(Debug, Clone, PartialEq)]
pub struct Prompt {
    pub system: String,
    pub messages: Vec<(Role, String)>,
}

/// Cut `s` to at most `cap` characters, on a character boundary, saying so.
pub fn cap_text(s: &str, cap: usize) -> String {
    match s.char_indices().nth(cap) {
        None => s.to_string(),
        Some((at, _)) => format!("{}\n…(cut to {cap} characters)", &s[..at]),
    }
}

/// The error text the Fix action may send.
///
/// `err_to_string` in pg.rs lays a database error out as a title line (with
/// `[SQLSTATE xxxxx]`), the server's message, then `Detail:`, `Hint:`,
/// `Context:`, `On:` and `Try:` lines. `Detail:` holds row values and
/// `Context:` can hold function arguments; both are dropped here. A line
/// that continues a dropped one (no recognised prefix after it) is dropped
/// with it.
pub fn sanitize_error(error: &str) -> String {
    const DROP: [&str; 4] = ["detail:", "context:", "where:", "query:"];
    const KEEP: [&str; 3] = ["hint:", "on:", "try:"];
    let mut out: Vec<&str> = Vec::new();
    let mut dropping = false;
    for (i, line) in error.lines().enumerate() {
        let lower = line.trim_start().to_ascii_lowercase();
        if DROP.iter().any(|p| lower.starts_with(p)) {
            dropping = true;
            continue;
        }
        if KEEP.iter().any(|p| lower.starts_with(p)) || i <= 1 {
            dropping = false;
        }
        if !dropping {
            out.push(line);
        }
    }
    cap_text(out.join("\n").trim(), ERROR_CAP)
}

/// One relation in the digest.
#[derive(Debug, Clone, PartialEq)]
pub struct SchemaObject {
    pub schema: String,
    pub name: String,
    pub kind: String,
    /// (name, type); empty when the columns were never loaded into the cache.
    pub columns: Vec<(String, String)>,
    /// Keys, indexes and size. `None` unless the user turned on "Keys,
    /// indexes and table sizes" — and then only what the cache holds.
    pub details: Option<SchemaDetails>,
}

/// The optional extras of one relation: still no values from any row, but
/// an index definition can quote the constant of a partial index's `WHERE`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SchemaDetails {
    /// Primary-key column names, in table order.
    pub primary_key: Vec<String>,
    /// Foreign-key and unique constraint definitions, as the server words
    /// them (`FOREIGN KEY (customer_id) REFERENCES customers(id)`).
    pub constraints: Vec<String>,
    /// `CREATE INDEX` text.
    pub indexes: Vec<String>,
    /// The planner's row estimate (`reltuples`); never a count of rows.
    pub rows_estimate: Option<i64>,
    /// Total size on disk, as the server prints it.
    pub total_size: Option<String>,
}

impl SchemaDetails {
    fn is_empty(&self) -> bool {
        self == &SchemaDetails::default()
    }

    /// The lines under a relation in the digest, each indented two spaces.
    fn lines(&self) -> String {
        let mut out = String::new();
        if !self.primary_key.is_empty() {
            out.push_str(&format!(
                "  primary key ({})\n",
                self.primary_key.join(", ")
            ));
        }
        for c in &self.constraints {
            out.push_str(&format!("  {c}\n"));
        }
        for i in &self.indexes {
            out.push_str(&format!("  {i}\n"));
        }
        match (self.rows_estimate, &self.total_size) {
            (Some(r), Some(s)) => out.push_str(&format!("  about {r} rows, {s}\n")),
            (Some(r), None) => out.push_str(&format!("  about {r} rows\n")),
            (None, Some(s)) => out.push_str(&format!("  {s}\n")),
            (None, None) => {}
        }
        out
    }
}

/// Caps on what one relation's details may add, before the overall cap.
const DETAIL_ITEMS: usize = 20;
const DETAIL_ITEM_CAP: usize = 400;

/// Read the details of one relation from its cached `columns` entry (primary
/// key, index definitions, row estimate, size) and its cached `constraints`
/// entry (foreign keys and unique constraints only: a CHECK constraint is
/// not sent).
fn read_details(cache: &MetadataCache, key: &str, schema: &str, name: &str) -> SchemaDetails {
    let get = |kind: &str| {
        cache
            .get(key, kind, schema, name)
            .ok()
            .flatten()
            .and_then(|e| serde_json::from_str::<serde_json::Value>(&e.payload_json).ok())
    };
    let item = |s: &str| cap_text(s.trim(), DETAIL_ITEM_CAP);
    let mut d = SchemaDetails::default();
    if let Some(v) = get("columns") {
        d.primary_key = v["columns"]
            .as_array()
            .map(|cols| {
                cols.iter()
                    .filter(|c| c["primaryKey"].as_bool() == Some(true))
                    .filter_map(|c| c["name"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        d.indexes = v["indexes"]
            .as_array()
            .map(|ix| {
                ix.iter()
                    .filter_map(|i| i["def"].as_str())
                    .filter(|s| !s.trim().is_empty())
                    .take(DETAIL_ITEMS)
                    .map(item)
                    .collect()
            })
            .unwrap_or_default();
        // reltuples is -1 for a table never analysed: no estimate at all.
        d.rows_estimate = v["rowsEstimate"].as_i64().filter(|r| *r >= 0);
        d.total_size = v["totalSize"].as_str().map(item);
    }
    if let Some(v) = get("constraints") {
        d.constraints = v
            .as_array()
            .map(|cs| {
                cs.iter()
                    .filter(|c| matches!(c["kind"].as_str(), Some("foreign key" | "unique")))
                    .filter_map(|c| c["definition"].as_str())
                    .take(DETAIL_ITEMS)
                    .map(item)
                    .collect()
            })
            .unwrap_or_default();
    }
    d
}

fn is_system_schema(s: &str) -> bool {
    s == "information_schema" || s.starts_with("pg_")
}

/// Read the shape of one database from the metadata cache.
///
/// Only `name`, `kind` and `dbType` are copied out of each cached payload —
/// and, when `details` is on (the "Keys, indexes and table sizes" setting),
/// what [`read_details`] reads.
pub fn read_schema(cache: &MetadataCache, key: &str, details: bool) -> Vec<SchemaObject> {
    let schemas = cache.list(key, "schema", "").unwrap_or_default();
    let mut out = Vec::new();
    for s in schemas {
        let schema = s.name;
        if is_system_schema(&schema) {
            continue;
        }
        for o in cache.list(key, "object", &schema).unwrap_or_default() {
            let v: serde_json::Value = serde_json::from_str(&o.payload_json).unwrap_or_default();
            let kind = v["kind"].as_str().unwrap_or("table").to_string();
            let columns = cache
                .get(key, "columns", &schema, &o.name)
                .ok()
                .flatten()
                .and_then(|e| serde_json::from_str::<serde_json::Value>(&e.payload_json).ok())
                .and_then(|d| {
                    d["columns"].as_array().map(|cols| {
                        cols.iter()
                            .filter_map(|c| {
                                Some((
                                    c["name"].as_str()?.to_string(),
                                    c["dbType"].as_str().unwrap_or("").to_string(),
                                ))
                            })
                            .collect()
                    })
                })
                .unwrap_or_default();
            let details = details
                .then(|| read_details(cache, key, &schema, &o.name))
                .filter(|d| !d.is_empty());
            out.push(SchemaObject {
                schema: schema.clone(),
                name: o.name,
                kind,
                columns,
                details,
            });
        }
    }
    out
}

/// A compact text listing of the schema, at most `cap` characters.
///
/// Relations the SQL names come first, so the tables a question is about
/// survive the cap on a large database. Details (keys, indexes, sizes) are
/// fitted in only after every name and type line that fits: when space runs
/// short they are dropped first, the tables the query names keeping theirs
/// longest.
pub fn schema_digest(objects: &[SchemaObject], sql_hint: &str, cap: usize) -> String {
    let hint = sql_hint.to_ascii_lowercase();
    let mentioned = |o: &SchemaObject| hint.contains(&o.name.to_ascii_lowercase());
    let mut ordered: Vec<&SchemaObject> = objects.iter().collect();
    // Stable: mentioned first, otherwise cache order (schema, then name).
    ordered.sort_by_key(|o| !mentioned(o));
    let mut lines: Vec<(String, Option<String>)> = Vec::new();
    let mut used = 0usize;
    let mut omitted = 0usize;
    for o in ordered {
        let cols = o
            .columns
            .iter()
            .map(|(n, t)| {
                if t.is_empty() {
                    n.clone()
                } else {
                    format!("{n} {t}")
                }
            })
            .collect::<Vec<_>>()
            .join(", ");
        let line = if cols.is_empty() {
            format!("{} {}.{}\n", o.kind, o.schema, o.name)
        } else {
            format!("{} {}.{}({cols})\n", o.kind, o.schema, o.name)
        };
        let n = line.chars().count();
        if used + n > cap {
            omitted += 1;
            continue;
        }
        used += n;
        lines.push((line, o.details.as_ref().map(SchemaDetails::lines)));
    }
    // Then the details, in the same order, while they fit.
    let mut out = String::new();
    let mut dropped = 0usize;
    for (line, details) in lines {
        out.push_str(&line);
        if let Some(d) = details.filter(|d| !d.is_empty()) {
            let n = d.chars().count();
            if used + n <= cap {
                used += n;
                out.push_str(&d);
            } else {
                dropped += 1;
            }
        }
    }
    if dropped > 0 {
        out.push_str(&format!("…keys and indexes of {dropped} more not listed\n"));
    }
    if omitted > 0 {
        out.push_str(&format!("…and {omitted} more not listed\n"));
    }
    out
}

const BASE_SYSTEM: &str = "You are the assistant inside TupleNest, a PostgreSQL client. \
You see the user's question, the SQL in their editor when it is relevant, and the names and \
types of the tables and columns in the connected database. You never see row data or results, \
and you cannot run anything. Write PostgreSQL. Put every SQL statement you suggest in its own \
```sql fenced block. Be brief and concrete. If the schema listing does not include a table you \
need, say so rather than guessing.";

fn action_instructions(action: Action) -> &'static str {
    match action {
        Action::Chat => "Answer the user's question about their query or schema.",
        Action::Explain => {
            "Explain what the query does, step by step, and what is likely to make it slow \
             on a large table (missing indexes, sequential scans, sorts, functions on indexed \
             columns). Suggest an index or a rewrite in a ```sql block only when it helps."
        }
        Action::Fix => {
            "The query failed with the error shown. Reply with the corrected statement, \
             complete, in exactly one ```sql block, then one or two sentences on what was wrong. \
             Change only what the error requires."
        }
        Action::Write => {
            "Write one SQL statement that does what the user asks, in exactly one ```sql \
             block, then one sentence on how it works. Prefer a read-only query unless the user \
             clearly asks to change data."
        }
        Action::ExplainPlan => {
            "The user chose to send the query plan of their query, between <plan> tags; it is \
             the only output of a query you see, and it holds no result rows. Review the plan: \
             name the slowest node (by actual time when the plan has timings, otherwise by \
             cost), any node whose estimated rows are far from the actual rows and what that \
             suggests (stale statistics, correlated columns), buffers and bloat signals (many \
             shared reads, heap fetches, rows removed by filter, sorts or hashes spilling to \
             disk), and missing indexes. Then say what to change, most useful first, with any \
             index or rewrite in a ```sql block."
        }
        Action::AskResult => {
            "The user ran the query and sends the shape of its result, between <result> tags: \
             the column names and types, the row count, whether reading stopped at the app's \
             row limit, the duration and rows affected. You never see a value. Say whether \
             the shape is what the query should produce, explain a surprising row count (no \
             rows, far too many, a likely missing join condition or filter) or a slow \
             duration, and what to check or change. If the statement failed, explain the \
             error. Put any corrected or follow-up query in a ```sql block."
        }
    }
}

/// Assemble the prompt. `schema` is the digest of the live session's
/// database, or empty when not connected.
pub fn build_prompt(input: &AskInput, schema: &str) -> Prompt {
    let system = format!("{BASE_SYSTEM}\n\n{}", action_instructions(input.action));

    let mut body = String::new();
    if !schema.trim().is_empty() {
        body.push_str("<schema>\n");
        body.push_str(schema.trim_end());
        body.push_str("\n</schema>\n\n");
    }
    let uses_sql = matches!(
        input.action,
        Action::Chat | Action::Explain | Action::Fix | Action::ExplainPlan | Action::AskResult
    );
    if uses_sql {
        if let Some(sql) = input.sql.as_deref().filter(|s| !s.trim().is_empty()) {
            body.push_str("<query>\n");
            body.push_str(&cap_text(sql.trim(), SQL_CAP));
            body.push_str("\n</query>\n\n");
        }
    }
    // The plan, for this one action only: any other action's `plan` is
    // ignored here even if `validate` was skipped.
    if input.action == Action::ExplainPlan {
        if let Some(plan) = input.plan.as_deref().filter(|s| !s.trim().is_empty()) {
            body.push_str("<plan>\n");
            body.push_str(&cap_text(plan.trim_end(), PLAN_CAP));
            body.push_str("\n</plan>\n\n");
        }
    }
    // The result's shape, for this one action only, written from its fields.
    if input.action == Action::AskResult {
        if let Some(shape) = &input.result {
            body.push_str("<result>\n");
            body.push_str(&shape.text());
            body.push_str("</result>\n\n");
        }
    }
    if matches!(input.action, Action::Fix | Action::AskResult) {
        if let Some(err) = input.error.as_deref().filter(|s| !s.trim().is_empty()) {
            body.push_str("<error>\n");
            body.push_str(&sanitize_error(err));
            body.push_str("\n</error>\n\n");
        }
    }
    let message = input.message.trim();
    let message = if message.is_empty() {
        match input.action {
            Action::Explain => "Explain this query.",
            Action::Fix => "Fix this error.",
            Action::ExplainPlan => "Review this query plan.",
            Action::AskResult => "What does this result tell me?",
            _ => "",
        }
    } else {
        message
    };
    body.push_str(&cap_text(message, MESSAGE_CAP));

    // Earlier turns of this conversation: the user's own words and the
    // model's own replies, nothing else. Alternation is enforced: a run of
    // one role is joined, and the list starts with the user.
    let mut messages: Vec<(Role, String)> = Vec::new();
    let start = input.turns.len().saturating_sub(TURNS_KEPT);
    for t in &input.turns[start..] {
        let text = cap_text(t.text.trim(), TURN_CAP);
        if text.is_empty() {
            continue;
        }
        match messages.last_mut() {
            Some((role, prev)) if *role == t.role => {
                prev.push_str("\n\n");
                prev.push_str(&text);
            }
            None if t.role == Role::Assistant => {}
            _ => messages.push((t.role, text)),
        }
    }
    match messages.last_mut() {
        Some((Role::User, prev)) => {
            prev.push_str("\n\n");
            prev.push_str(&body);
        }
        _ => messages.push((Role::User, body)),
    }
    Prompt { system, messages }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(action: Action) -> AskInput {
        AskInput {
            action,
            message: "why is this slow?".into(),
            sql: Some("select * from orders where total > 10".into()),
            error: None,
            turns: vec![],
            plan: None,
            result: None,
        }
    }

    fn shape() -> ResultShape {
        ResultShape {
            columns: vec![
                ShapeColumn {
                    name: "id".into(),
                    db_type: "int8".into(),
                },
                ShapeColumn {
                    name: "email".into(),
                    db_type: "text".into(),
                },
            ],
            row_count: 20_000,
            stopped_at_limit: true,
            elapsed_ms: Some(412),
            rows_affected: None,
            failed: false,
        }
    }

    fn result_input(action: Action) -> AskInput {
        AskInput {
            result: Some(shape()),
            ..input(action)
        }
    }

    #[test]
    fn only_ask_result_puts_the_shape_in_the_prompt() {
        let p = build_prompt(&result_input(Action::AskResult), "");
        let text = &p.messages[0].1;
        assert!(text.contains(
            "<result>\ncolumns (2): id int8, email text\nrows: 20000, reading stopped at the app's \
             row limit: the query returns more\nduration: 412 ms\n</result>"
        ));
        assert!(text.contains("<query>\nselect * from orders"));
        assert!(p.system.contains("You never see a value"));
        for action in [
            Action::Chat,
            Action::Explain,
            Action::Fix,
            Action::Write,
            Action::ExplainPlan,
        ] {
            let all = format!("{:?}", build_prompt(&result_input(action), "").messages);
            assert!(!all.contains("<result>"), "{action:?} sent the shape");
            assert!(!all.contains("email text"), "{action:?} sent the shape");
        }
    }

    #[test]
    fn a_shape_is_accepted_for_ask_result_only() {
        assert!(validate(&result_input(Action::AskResult)).is_ok());
        assert!(validate(&input(Action::AskResult)).is_err());
        for action in [Action::Chat, Action::Explain, Action::Fix, Action::Write] {
            assert!(validate(&result_input(action)).is_err(), "{action:?}");
        }
        let mut both = result_input(Action::ExplainPlan);
        both.plan = Some(PLAN.into());
        assert!(validate(&both).is_err());
        let mut both = result_input(Action::AskResult);
        both.plan = Some(PLAN.into());
        assert!(validate(&both).is_err());
    }

    #[test]
    fn no_cell_value_can_ride_in_with_the_shape() {
        // Extra fields inside the shape are refused outright.
        for extra in [
            r#""rows":[["alice@example.com"]]"#,
            r#""sample":"alice@example.com""#,
            r#""values":["alice@example.com"]"#,
        ] {
            let json = format!(
                r#"{{"action":"askResult","sql":"select 1","result":{{"columns":[],"rowCount":1,{extra}}}}}"#
            );
            assert!(serde_json::from_str::<AskInput>(&json).is_err(), "{extra}");
        }
        let col = r#"{"action":"askResult","result":{"columns":[{"name":"email","dbType":"text","value":"alice@example.com"}]}}"#;
        assert!(serde_json::from_str::<AskInput>(col).is_err());
        // Extra fields beside it are never read: nothing in the prompt.
        let v: AskInput = serde_json::from_str(
            r#"{"action":"askResult","sql":"select email from users","rows":[["alice@example.com"]],
                "cells":"alice@example.com","result":{"columns":[{"name":"email","dbType":"text"}],"rowCount":1,"elapsedMs":3}}"#,
        )
        .unwrap();
        assert!(validate(&v).is_ok());
        let p = build_prompt(&v, "");
        let all = format!("{}{:?}", p.system, p.messages);
        assert!(!all.contains("alice@example.com"), "{all}");
        assert!(all.contains("columns (1): email text\\nrows: 1\\nduration: 3 ms"));
    }

    #[test]
    fn a_failed_statement_sends_its_sanitized_error_and_no_columns() {
        let mut f = input(Action::AskResult);
        f.result = Some(ResultShape {
            columns: vec![],
            row_count: 0,
            stopped_at_limit: false,
            elapsed_ms: None,
            rows_affected: None,
            failed: true,
        });
        f.error = Some(
            "Unique constraint violated [SQLSTATE 23505]\nduplicate key\nDetail: Key (email)=(bob@corp.test) already exists."
                .into(),
        );
        let text = build_prompt(&f, "").messages[0].1.clone();
        assert!(text.contains("the statement failed; there is no result"));
        assert!(text.contains("SQLSTATE 23505"));
        assert!(!text.contains("bob@corp.test"));
    }

    #[test]
    fn a_wide_shape_is_capped() {
        let mut s = shape();
        s.columns = (0..SHAPE_COLUMNS + 50)
            .map(|i| ShapeColumn {
                name: format!("c{i}_{}", "n".repeat(SHAPE_NAME_CAP * 2)),
                db_type: "text".into(),
            })
            .collect();
        let text = s.text();
        assert!(text.contains("…and 50 more"));
        assert!(text.chars().count() < (SHAPE_COLUMNS + 1) * (SHAPE_NAME_CAP + 60));
    }

    const PLAN: &str = "Seq Scan on orders  (cost=0.00..1834.00 rows=33333 width=48) \
                        (actual time=0.012..9.871 rows=31012 loops=1)\n  \
                        Filter: (total > '10'::numeric)\n  Rows Removed by Filter: 68988";

    fn plan_input(action: Action) -> AskInput {
        AskInput {
            plan: Some(PLAN.into()),
            ..input(action)
        }
    }

    #[test]
    fn only_explain_plan_puts_the_plan_in_the_prompt() {
        let p = build_prompt(&plan_input(Action::ExplainPlan), "");
        let text = &p.messages[0].1;
        assert!(text.contains("<plan>\nSeq Scan on orders"));
        assert!(text.contains("Rows Removed by Filter: 68988\n</plan>"));
        // The SQL comes first, then the plan, then the message.
        let q = text.find("<query>").unwrap();
        let pl = text.find("<plan>").unwrap();
        let m = text.find("why is this slow?").unwrap();
        assert!(q < pl && pl < m, "{text}");
        assert!(p.system.contains("slowest node"));

        for action in [Action::Chat, Action::Explain, Action::Fix, Action::Write] {
            let p = build_prompt(&plan_input(action), "");
            let all = format!("{}{:?}", p.system, p.messages);
            assert!(!all.contains("Seq Scan"), "{action:?} sent the plan");
            assert!(!all.contains("<plan>"), "{action:?} sent the plan");
        }
    }

    #[test]
    fn a_plan_is_accepted_for_explain_plan_only() {
        assert!(validate(&plan_input(Action::ExplainPlan)).is_ok());
        for action in [Action::Chat, Action::Explain, Action::Fix, Action::Write] {
            assert!(validate(&plan_input(action)).is_err(), "{action:?}");
            assert!(validate(&input(action)).is_ok(), "{action:?}");
            let mut blank = input(action);
            blank.plan = Some("  ".into());
            assert!(validate(&blank).is_err(), "{action:?}");
        }
        assert!(validate(&input(Action::ExplainPlan)).is_err());
        let mut blank = input(Action::ExplainPlan);
        blank.plan = Some("\n".into());
        assert!(validate(&blank).is_err());
    }

    #[test]
    fn the_plan_is_capped() {
        let mut big = input(Action::ExplainPlan);
        big.plan = Some("p".repeat(PLAN_CAP * 3));
        let text = &build_prompt(&big, "").messages[0].1;
        assert!(text.contains(&format!("cut to {PLAN_CAP} characters")));
        assert!(text.matches('p').count() <= PLAN_CAP + 10);
        assert!(text.chars().count() < PLAN_CAP + SQL_CAP + 300);
    }

    #[test]
    fn explain_plan_deserialises_from_the_webview_name() {
        let v: AskInput = serde_json::from_str(
            r#"{"action":"explainPlan","sql":"select 1","plan":"Result  (cost=0.00..0.01 rows=1 width=4)"}"#,
        )
        .unwrap();
        assert_eq!(v.action, Action::ExplainPlan);
        assert!(v.plan.unwrap().starts_with("Result"));
        let v: AskInput = serde_json::from_str(r#"{"action":"chat"}"#).unwrap();
        assert!(v.plan.is_none());
        let mut e = input(Action::ExplainPlan);
        e.message = String::new();
        e.plan = Some(PLAN.into());
        assert!(build_prompt(&e, "").messages[0]
            .1
            .ends_with("Review this query plan."));
    }

    fn cache_with_schema() -> MetadataCache {
        let mut c = MetadataCache::open_in_memory().unwrap();
        let key = "svc@prod.db:5432/app";
        c.replace_list(
            key,
            "schema",
            "",
            &[
                ("public".into(), "\"public\"".into()),
                ("pg_catalog".into(), "\"pg_catalog\"".into()),
            ],
        )
        .unwrap();
        c.replace_list(
            key,
            "object",
            "public",
            &[
                (
                    "orders".into(),
                    r#"{"name":"orders","kind":"table","comment":"SECRET-COMMENT"}"#.into(),
                ),
                (
                    "customers".into(),
                    r#"{"name":"customers","kind":"table","comment":null}"#.into(),
                ),
            ],
        )
        .unwrap();
        c.put(
            key,
            "columns",
            "public",
            "orders",
            r#"{"columns":[{"name":"id","dbType":"bigint","nullable":false,"primaryKey":true,
                "comment":"COLUMN-COMMENT","generated":false},
               {"name":"total","dbType":"numeric(10,2)","nullable":true,"primaryKey":false,
                "comment":null,"generated":false}],
               "indexes":[{"name":"orders_pkey","def":"CREATE UNIQUE INDEX orders_pkey ON public.orders USING btree (id) WHERE secret_flag"}],
               "rowsEstimate":987654321,"totalSize":"42 GB","comment":"TABLE-COMMENT"}"#,
        )
        .unwrap();
        // Another connection's schema in the same cache.
        c.replace_list(
            "other@elsewhere:5432/hr",
            "schema",
            "",
            &[("payroll".into(), "\"payroll\"".into())],
        )
        .unwrap();
        c.replace_list(
            "other@elsewhere:5432/hr",
            "object",
            "payroll",
            &[(
                "salaries".into(),
                r#"{"name":"salaries","kind":"table"}"#.into(),
            )],
        )
        .unwrap();
        c
    }

    #[test]
    fn the_digest_holds_names_and_types_only() {
        let cache = cache_with_schema();
        let objects = read_schema(&cache, "svc@prod.db:5432/app", false);
        let digest = schema_digest(&objects, "", SCHEMA_CAP);
        assert!(digest.contains("table public.orders(id bigint, total numeric(10,2))"));
        assert!(digest.contains("table public.customers"));
        for leaked in [
            "SECRET-COMMENT",
            "COLUMN-COMMENT",
            "TABLE-COMMENT",
            "987654321",
            "42 GB",
            "secret_flag",
            "orders_pkey",
            "pg_catalog",
        ] {
            assert!(!digest.contains(leaked), "digest leaked {leaked}: {digest}");
        }
    }

    #[test]
    fn the_digest_never_reads_another_connection() {
        let cache = cache_with_schema();
        let digest = schema_digest(
            &read_schema(&cache, "svc@prod.db:5432/app", false),
            "",
            SCHEMA_CAP,
        );
        assert!(!digest.contains("payroll"));
        assert!(!digest.contains("salaries"));
        // And an unknown key reads nothing at all.
        assert!(read_schema(&cache, "nobody@nowhere:1/x", true).is_empty());
    }

    #[test]
    fn the_digest_is_capped_and_says_what_it_left_out() {
        let objects: Vec<SchemaObject> = (0..500)
            .map(|i| SchemaObject {
                schema: "public".into(),
                name: format!("table_number_{i}"),
                kind: "table".into(),
                columns: vec![
                    ("id".into(), "bigint".into()),
                    ("name".into(), "text".into()),
                ],
                details: None,
            })
            .collect();
        let digest = schema_digest(&objects, "", 2_000);
        assert!(digest.chars().count() <= 2_000 + 40);
        assert!(digest.contains("more not listed"));
    }

    #[test]
    fn tables_the_query_names_survive_the_cap() {
        let mut objects: Vec<SchemaObject> = (0..200)
            .map(|i| SchemaObject {
                schema: "public".into(),
                name: format!("filler_{i:03}"),
                kind: "table".into(),
                columns: vec![("id".into(), "bigint".into())],
                details: None,
            })
            .collect();
        objects.push(SchemaObject {
            schema: "public".into(),
            name: "invoices".into(),
            kind: "table".into(),
            columns: vec![("amount".into(), "numeric".into())],
            details: None,
        });
        let digest = schema_digest(&objects, "select amount from invoices", 300);
        assert!(digest.starts_with("table public.invoices(amount numeric)"));
    }

    /// The cache fixture, plus constraints for `orders` as the explorer
    /// caches them.
    fn cache_with_details() -> MetadataCache {
        let c = cache_with_schema();
        c.put(
            "svc@prod.db:5432/app",
            "constraints",
            "public",
            "orders",
            r#"[{"name":"orders_pkey","kind":"primary key","definition":"PRIMARY KEY (id)","isValid":true},
                {"name":"orders_customer_fk","kind":"foreign key","definition":"FOREIGN KEY (customer_id) REFERENCES customers(id)","isValid":true},
                {"name":"orders_ref_key","kind":"unique","definition":"UNIQUE (ref)","isValid":true},
                {"name":"orders_total_check","kind":"check","definition":"CHECK ((total > 'CHECK-CONSTANT'::numeric))","isValid":true}]"#,
        )
        .unwrap();
        c
    }

    #[test]
    fn details_are_left_out_unless_asked_for() {
        let cache = cache_with_details();
        let objects = read_schema(&cache, "svc@prod.db:5432/app", false);
        assert!(objects.iter().all(|o| o.details.is_none()));
        let digest = schema_digest(&objects, "", SCHEMA_CAP);
        for absent in [
            "PRIMARY KEY",
            "primary key",
            "FOREIGN KEY",
            "UNIQUE",
            "CREATE",
            "rows",
            "42 GB",
        ] {
            assert!(
                !digest.contains(absent),
                "{absent} without the setting: {digest}"
            );
        }
    }

    #[test]
    fn with_the_setting_keys_indexes_and_sizes_are_listed() {
        let cache = cache_with_details();
        let digest = schema_digest(
            &read_schema(&cache, "svc@prod.db:5432/app", true),
            "",
            SCHEMA_CAP,
        );
        assert!(digest
            .contains("table public.orders(id bigint, total numeric(10,2))\n  primary key (id)\n"));
        assert!(digest.contains("  FOREIGN KEY (customer_id) REFERENCES customers(id)\n"));
        assert!(digest.contains("  UNIQUE (ref)\n"));
        assert!(digest.contains("  CREATE UNIQUE INDEX orders_pkey ON public.orders USING btree (id) WHERE secret_flag\n"));
        assert!(digest.contains("  about 987654321 rows, 42 GB\n"));
        // Still never a comment, a CHECK constraint, or another connection.
        for leaked in [
            "SECRET-COMMENT",
            "COLUMN-COMMENT",
            "TABLE-COMMENT",
            "CHECK-CONSTANT",
            "payroll",
        ] {
            assert!(!digest.contains(leaked), "{leaked}: {digest}");
        }
        // A table with nothing cached gets no detail lines.
        assert!(digest.contains("table public.customers\n"));
    }

    #[test]
    fn details_are_dropped_before_any_table_and_the_cap_holds() {
        let detailed = |i: usize| SchemaObject {
            schema: "public".into(),
            name: format!("t{i:03}"),
            kind: "table".into(),
            columns: vec![("id".into(), "bigint".into())],
            details: Some(SchemaDetails {
                primary_key: vec!["id".into()],
                indexes: vec![format!(
                    "CREATE INDEX t{i:03}_x ON public.t{i:03} USING btree (x) {}",
                    "y".repeat(60)
                )],
                ..Default::default()
            }),
        };
        let plain = |n: usize, hint: &str| {
            let objects: Vec<SchemaObject> = (0..n)
                .map(detailed)
                .map(|o| SchemaObject { details: None, ..o })
                .collect();
            schema_digest(&objects, hint, 1_000)
        };
        // More tables than fit: details give way to every table line.
        let many: Vec<SchemaObject> = (0..40).map(detailed).collect();
        let rich = schema_digest(&many, "", 1_000);
        for line in plain(40, "").lines().filter(|l| l.starts_with("table ")) {
            assert!(rich.contains(line), "{line} lost to details");
        }
        assert!(
            rich.chars().count() <= 1_000 + 120,
            "{}",
            rich.chars().count()
        );
        assert!(!rich.contains("CREATE INDEX"), "{rich}");

        // Room for some details: the table the query names gets them first.
        let objects: Vec<SchemaObject> = (0..28).map(detailed).collect();
        let rich = schema_digest(&objects, "select * from t027", 1_000);
        for line in plain(28, "select * from t027")
            .lines()
            .filter(|l| l.starts_with("table "))
        {
            assert!(rich.contains(line), "{line} lost to details");
        }
        assert!(rich.chars().count() <= 1_000 + 120);
        assert!(rich.contains("keys and indexes of"));
        // The table the query names keeps its details longest.
        assert!(rich.starts_with("table public.t027(id bigint)\n  primary key (id)\n"));
    }

    #[test]
    fn detail_and_context_lines_never_leave() {
        let err = "Unique constraint violated [SQLSTATE 23505]\n\
                   duplicate key value violates unique constraint \"users_email_key\"\n\
                   Detail: Key (email)=(alice@example.com) already exists.\n\
                   Hint: use ON CONFLICT\n\
                   Context: SQL function \"f\" statement 1 with arg 'bob-secret'\n\
                   continued context line 'more-secret'\n\
                   On: table \"users\", constraint \"users_email_key\"\n\
                   Try: Check for an existing row first";
        let clean = sanitize_error(err);
        assert!(clean.contains("SQLSTATE 23505"));
        assert!(clean.contains("users_email_key"));
        assert!(clean.contains("Hint: use ON CONFLICT"));
        assert!(clean.contains("Try: Check"));
        assert!(!clean.contains("alice@example.com"));
        assert!(!clean.contains("bob-secret"));
        assert!(!clean.contains("more-secret"));
    }

    #[test]
    fn the_prompt_carries_only_the_allowed_parts() {
        let cache = cache_with_schema();
        let schema = schema_digest(
            &read_schema(&cache, "svc@prod.db:5432/app", false),
            "",
            SCHEMA_CAP,
        );
        let mut fix = input(Action::Fix);
        fix.error = Some(
            "Bad value [SQLSTATE 22P02]\ninvalid input\nDetail: row (42, 'carol@corp.test')".into(),
        );
        let p = build_prompt(&fix, &schema);
        let all = format!("{}{:?}", p.system, p.messages);
        assert!(all.contains("select * from orders"));
        assert!(all.contains("SQLSTATE 22P02"));
        assert!(all.contains("public.orders"));
        for leaked in ["carol@corp.test", "prod.db", "svc@", "5432", "payroll"] {
            assert!(!all.contains(leaked), "prompt leaked {leaked}");
        }
    }

    #[test]
    fn write_does_not_send_the_editor_and_only_fix_sends_the_error() {
        let mut w = input(Action::Write);
        w.error = Some("boom [SQLSTATE 42703]".into());
        let p = build_prompt(&w, "");
        let all = format!("{:?}", p.messages);
        assert!(!all.contains("select * from orders"));
        assert!(!all.contains("SQLSTATE"));

        let mut c = input(Action::Chat);
        c.error = Some("boom [SQLSTATE 42703]".into());
        let all = format!("{:?}", build_prompt(&c, "").messages);
        assert!(all.contains("select * from orders"));
        assert!(!all.contains("SQLSTATE"));
    }

    #[test]
    fn oversized_inputs_are_capped() {
        let mut big = input(Action::Explain);
        big.sql = Some("x".repeat(SQL_CAP * 3));
        big.message = "é".repeat(MESSAGE_CAP * 2);
        let p = build_prompt(&big, "");
        let text = &p.messages[0].1;
        assert!(text.chars().count() < SQL_CAP + MESSAGE_CAP + 200);
        assert!(text.contains("cut to"));
    }

    #[test]
    fn turns_alternate_and_start_with_the_user() {
        let mut c = input(Action::Chat);
        c.turns = vec![
            Turn {
                role: Role::Assistant,
                text: "orphan reply".into(),
            },
            Turn {
                role: Role::User,
                text: "first".into(),
            },
            Turn {
                role: Role::Assistant,
                text: "answer".into(),
            },
            Turn {
                role: Role::Assistant,
                text: "more answer".into(),
            },
        ];
        let p = build_prompt(&c, "");
        let roles: Vec<Role> = p.messages.iter().map(|m| m.0).collect();
        assert_eq!(roles, vec![Role::User, Role::Assistant, Role::User]);
        assert!(!format!("{:?}", p.messages).contains("orphan reply"));
        assert!(p.messages[1].1.contains("more answer"));

        // Only the last few turns are kept.
        c.turns = (0..20)
            .map(|i| Turn {
                role: if i % 2 == 0 {
                    Role::User
                } else {
                    Role::Assistant
                },
                text: format!("turn-{i}"),
            })
            .collect();
        let all = format!("{:?}", build_prompt(&c, "").messages);
        assert!(!all.contains("turn-0\""));
        assert!(all.contains("turn-19"));
    }

    #[test]
    fn a_trailing_user_turn_absorbs_the_new_message() {
        let mut c = input(Action::Chat);
        c.turns = vec![Turn {
            role: Role::User,
            text: "earlier".into(),
        }];
        let p = build_prompt(&c, "");
        assert_eq!(p.messages.len(), 1);
        assert!(p.messages[0].1.starts_with("earlier"));
    }

    #[test]
    fn empty_messages_get_a_default_for_explain_and_fix() {
        let mut e = input(Action::Explain);
        e.message = String::new();
        assert!(build_prompt(&e, "").messages[0]
            .1
            .ends_with("Explain this query."));
        let mut f = input(Action::Fix);
        f.message = "  ".into();
        assert!(build_prompt(&f, "").messages[0]
            .1
            .ends_with("Fix this error."));
    }

    #[test]
    fn cap_text_keeps_short_text_whole() {
        assert_eq!(cap_text("abc", 3), "abc");
        assert!(cap_text("abcd", 3).starts_with("abc\n"));
    }
}
