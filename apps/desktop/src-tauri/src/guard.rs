//! The destructive-statement guard, in Rust.
//!
//! The app's guard lives in the WebView (`guardReason` in `src/lib/sql.tsx`,
//! masking in `maskLiterals` in `src/lib/complete.ts`): on a prod or staging
//! connection it stops a row-wide UPDATE/DELETE, DDL, DO/CALL/MERGE and
//! COPY … FROM and asks the user. The MCP server has no window and no user to
//! ask, so there the same rules refuse the statement instead — and they have
//! to run in Rust. This is a line-for-line port of those two functions; the
//! tests below are the TypeScript tests, case for case. Change one, change
//! both.
//!
//! Like the original it is best-effort, and errs towards stopping something
//! harmless rather than letting something destructive through. It is not a
//! parser.

/// Why a statement is stopped: the verb, and a sentence a person can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardReason {
    pub verb: String,
    pub why: String,
}

fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// A `\w` character in a JavaScript regular expression.
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Opening dollar-quote tag at `i` — `$$` or `$tag$` — or None.
fn dollar_tag_at(sql: &[char], i: usize) -> Option<Vec<char>> {
    if sql.get(i) != Some(&'$') {
        return None;
    }
    let mut j = i + 1;
    while j < sql.len() && is_word(sql[j]) {
        j += 1;
    }
    if sql.get(j) != Some(&'$') {
        return None;
    }
    // `$1$` is a parameter followed by junk: tags cannot start with a digit.
    if sql.get(i + 1).is_some_and(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(sql[i..=j].to_vec())
}

fn find_seq(hay: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&k| &hay[k..k + needle.len()] == needle)
}

/// Blank out comments and string/identifier literals so keyword scanning
/// never trips over their contents. Length (in characters) is preserved, so
/// offsets stay valid. See `maskLiterals` for the cases it handles: dollar
/// quoting, nested block comments, E'' strings and doubled quotes.
pub fn mask_literals(sql: &str) -> String {
    mask_chars(&sql.chars().collect::<Vec<_>>())
        .into_iter()
        .collect()
}

fn mask_chars(sql: &[char]) -> Vec<char> {
    let mut out = sql.to_vec();
    let blank = |out: &mut Vec<char>, from: usize, to: usize| {
        for c in out.iter_mut().take(to.min(sql.len())).skip(from) {
            if *c != '\n' {
                *c = ' ';
            }
        }
    };
    let mut i = 0;
    while i < sql.len() {
        let two = (sql[i], sql.get(i + 1).copied().unwrap_or('\0'));
        if two == ('-', '-') {
            let j = (i..sql.len())
                .find(|&k| sql[k] == '\n')
                .unwrap_or(sql.len());
            blank(&mut out, i, j);
            i = j;
        } else if two == ('/', '*') {
            let mut depth = 1;
            let mut j = i + 2;
            while j < sql.len() && depth > 0 {
                let pair = (sql[j], sql.get(j + 1).copied().unwrap_or('\0'));
                if pair == ('/', '*') {
                    depth += 1;
                    j += 2;
                } else if pair == ('*', '/') {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            let j = j.min(sql.len());
            blank(&mut out, i, j);
            i = j;
        } else if let Some(tag) = dollar_tag_at(sql, i) {
            let close = find_seq(sql, &tag, i + tag.len());
            blank(&mut out, i + tag.len(), close.unwrap_or(sql.len()));
            i = close.map_or(sql.len(), |c| c + tag.len());
        } else if sql[i] == '\'' || sql[i] == '"' {
            let q = sql[i];
            let escaped = q == '\''
                && i > 0
                && matches!(sql[i - 1], 'E' | 'e')
                && !(i >= 2 && is_ident(sql[i - 2]));
            let mut j = i + 1;
            while j < sql.len() {
                // A backslash escape in E'…', or a doubled quote: skip both.
                let escape = escaped && sql[j] == '\\';
                let doubled = sql[j] == q && sql.get(j + 1) == Some(&q);
                if escape || doubled {
                    j += 2;
                } else if sql[j] == q {
                    j += 1;
                    break;
                } else {
                    j += 1;
                }
            }
            blank(&mut out, i + 1, j.saturating_sub(1));
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

/// Blank the inside of SQLite's other identifier quotes, `[name]` and
/// `` `name` ``, in text `mask_chars` has already masked: `DELETE FROM
/// [where]` is an unbounded DELETE, not a bounded one. In PostgreSQL `[…]` is
/// an array subscript, and blanking one can only hide a WHERE, which errs
/// towards stopping. `maskBracketQuotes` in the WebView; change both.
fn mask_bracket_quotes(masked: &[char]) -> Vec<char> {
    let mut out = masked.to_vec();
    let mut i = 0;
    while i < out.len() {
        let close = match out[i] {
            '[' => ']',
            '`' => '`',
            _ => {
                i += 1;
                continue;
            }
        };
        let end = (i + 1..out.len())
            .find(|&k| out[k] == close)
            .unwrap_or(out.len());
        for c in out.iter_mut().take(end).skip(i + 1) {
            if *c != '\n' {
                *c = ' ';
            }
        }
        i = end + 1;
    }
    out
}

/// Position of the next whole word `word` (lowercase) in `hay` (already
/// lowercased) at or after `from`, with `\b` on both sides.
fn find_word(hay: &[char], word: &str, from: usize) -> Option<usize> {
    let w: Vec<char> = word.chars().collect();
    let mut k = from;
    while let Some(at) = find_seq(hay, &w, k) {
        let before_ok = at == 0 || !is_word(hay[at - 1]);
        let after_ok = hay.get(at + w.len()).is_none_or(|c| !is_word(*c));
        if before_ok && after_ok {
            return Some(at);
        }
        k = at + 1;
    }
    None
}

/// The first of `words` to appear as a whole word, and where.
fn first_of<'a>(hay: &[char], words: &[&'a str], from: usize) -> Option<(usize, &'a str)> {
    words
        .iter()
        .filter_map(|w| find_word(hay, w, from).map(|at| (at, *w)))
        .min_by_key(|(at, _)| *at)
}

fn lower(chars: &[char]) -> Vec<char> {
    chars.iter().map(|c| c.to_ascii_lowercase()).collect()
}

/// First real keyword of a statement, skipping comments and whitespace.
fn first_keyword(masked_lower: &[char]) -> Option<String> {
    let start = masked_lower
        .iter()
        .position(|c| c.is_ascii_alphabetic() || *c == '_')?;
    Some(
        masked_lower[start..]
            .iter()
            .take_while(|c| is_word(**c))
            .collect(),
    )
}

const DDL_VERBS: [&str; 9] = [
    "drop", "truncate", "alter", "create", "grant", "revoke", "reindex", "vacuum", "cluster",
];

/// Why this statement would be stopped on a guarded (prod or staging)
/// connection, or None. `guardReason(sql, "prod")` in the WebView.
pub fn guard_reason(sql: &str) -> Option<GuardReason> {
    reason_of(&sql.chars().collect::<Vec<_>>())
}

/// Statements a read-only feature (a dashboard chart) accepts as their first
/// word. Anything else — SET, COPY, CALL, a DDL verb — is not a plain read.
const READ_VERBS: [&str; 6] = ["select", "with", "values", "table", "show", "explain"];

/// Does this statement need the user's confirmation before it runs on a
/// connection tagged `env`? The window asks the same question before it runs
/// anything (`needsGuard`, `writeReason` and the dry-run prompt in
/// `lib/sql.tsx`); this is the answer `pg_query` and `pg_dry_run` enforce,
/// so no caller in the window can run such a statement without having asked.
///
/// - prod and staging: anything the guard calls destructive, and every
///   statement that writes rows (`writes_rows`). A dry run is exempt from the
///   second (it is rolled back) but on prod asks anyway: it really executes.
/// - elsewhere: only the worst cases, a DROP, a TRUNCATE, or an UPDATE or
///   DELETE that reaches every row.
///
/// It reads the text, so it is a check on the app's own paths, not a
/// security boundary: database roles are that.
pub fn needs_confirmation(sql: &str, env: Option<&str>, dry_run: bool) -> bool {
    let reason = guard_reason(sql);
    match env {
        Some("prod" | "staging") => {
            reason.is_some()
                || if dry_run {
                    env == Some("prod")
                } else {
                    writes_rows(sql)
                }
        }
        _ => reason.is_some_and(|r| {
            matches!(
                r.verb.to_ascii_uppercase().as_str(),
                "DROP" | "TRUNCATE" | "UPDATE" | "DELETE"
            )
        }),
    }
}

/// Does the statement write rows? `INSERT`, `UPDATE`, `DELETE`, `MERGE` or
/// `SELECT … INTO` anywhere outside literals and comments, a writing CTE
/// included; `FOR UPDATE` and `FOR NO KEY UPDATE` lock rows and are not
/// writes, and a plain `EXPLAIN` only plans. The window's `hasWriteVerb`.
pub fn writes_rows(sql: &str) -> bool {
    let masked = lower(&mask_chars(&sql.chars().collect::<Vec<_>>()));
    if first_keyword(&masked).as_deref() == Some("explain") {
        let analyzes = explain_head(&masked).is_some_and(|(opts, _)| analyzes(&opts));
        if !analyzes {
            return false;
        }
    }
    let mut previous = String::new();
    let mut i = 0;
    while i < masked.len() {
        if !is_word(masked[i]) || (i > 0 && is_word(masked[i - 1])) {
            i += 1;
            continue;
        }
        let word: String = masked[i..].iter().take_while(|c| is_word(**c)).collect();
        let len = word.chars().count();
        match word.as_str() {
            "insert" | "delete" | "merge" | "into" => return true,
            "update" if !matches!(previous.as_str(), "for" | "key") => return true,
            _ => {}
        }
        previous = word;
        i += len;
    }
    false
}

/// Why this statement is not a plain read, or None when it only reads.
///
/// Stricter than [`guard_reason`], which asks only about the destructive
/// cases on prod: here any write at all is refused, on any environment —
/// a bounded `UPDATE … WHERE id = 1` too, a `WITH … DELETE`, `SELECT … INTO`
/// (which creates a table), and more than one statement. It cannot see a
/// function with side effects (`SELECT purge()`); nothing short of the
/// server can. Errs towards refusing, like `hasWriteVerb` in the WebView.
pub fn write_reason(sql: &str) -> Option<String> {
    let masked = lower(&mask_chars(&sql.chars().collect::<Vec<_>>()));
    if let Some(i) = masked.iter().position(|c| *c == ';') {
        if masked[i..]
            .iter()
            .any(|c| !matches!(c, ';' | ' ' | '\t' | '\r' | '\n'))
        {
            return Some("It holds more than one statement.".into());
        }
    }
    let Some(verb) = first_keyword(&masked) else {
        return Some("There is no statement in it.".into());
    };
    if !READ_VERBS.contains(&verb.as_str()) {
        return Some(format!(
            "{} is not a query that only reads.",
            verb.to_ascii_uppercase()
        ));
    }
    if let Some(r) = guard_reason(sql) {
        return Some(r.why);
    }
    // Word by word, so `updated_at` is not `update`. `FOR UPDATE` and
    // `FOR NO KEY UPDATE` lock rows; they do not change them.
    let mut previous = String::new();
    let mut i = 0;
    while i < masked.len() {
        if !is_word(masked[i]) {
            i += 1;
            continue;
        }
        let word: String = masked[i..].iter().take_while(|c| is_word(**c)).collect();
        i += word.chars().count();
        let locks = word == "update" && (previous == "for" || previous == "key");
        if !locks
            && matches!(
                word.as_str(),
                "insert" | "update" | "delete" | "merge" | "into"
            )
        {
            return Some(format!(
                "It contains {}, which writes.",
                word.to_ascii_uppercase()
            ));
        }
        previous = word;
    }
    None
}

fn reason_of(sql: &[char]) -> Option<GuardReason> {
    let masked = lower(&mask_bracket_quotes(&mask_chars(sql)));
    let verb = first_keyword(&masked)?;

    // EXPLAIN ANALYZE runs what it explains: judge the statement inside it.
    if verb == "explain" {
        let (options, head_end) = explain_head(&masked)?;
        if !analyzes(&options) {
            return None;
        }
        let inner = reason_of(&sql[head_end..])?;
        return Some(GuardReason {
            verb: inner.verb,
            why: format!("EXPLAIN ANALYZE runs the statement. {}", inner.why),
        });
    }

    // A CTE can front a DELETE: look for the real verb after `with`.
    let effective = if verb == "with" {
        first_of(&masked, &["insert", "update", "delete", "merge"], 0)
            .map_or(verb.clone(), |(_, w)| w.to_string())
    } else {
        verb.clone()
    };

    if DDL_VERBS.contains(&effective.as_str()) {
        return Some(GuardReason {
            verb: effective.to_ascii_uppercase(),
            why: "This changes or removes database objects, not just rows.".into(),
        });
    }
    if matches!(effective.as_str(), "do" | "call" | "merge") {
        return Some(GuardReason {
            verb: effective.to_ascii_uppercase(),
            why: "What this changes cannot be seen from the statement itself.".into(),
        });
    }
    // Top level only: `COPY (SELECT … FROM t) TO STDOUT` reads.
    if effective == "copy" {
        let flat = strip_innermost_parens(&strip_innermost_parens(&masked));
        if find_word(&flat, "from", 0).is_some() {
            return Some(GuardReason {
                verb: "COPY".into(),
                why: "COPY … FROM writes rows straight into the table.".into(),
            });
        }
    }
    unbounded_dml(&masked).map(|(verb, trivial)| GuardReason {
        verb: verb.to_ascii_uppercase(),
        why: if trivial {
            "Its WHERE clause is always true, so it affects every row in the table.".into()
        } else {
            "It has no WHERE clause, so it affects every row in the table.".into()
        },
    })
}

/// `EXPLAIN (opts)` or `EXPLAIN ANALYZE VERBOSE …`: the option text and where
/// the explained statement starts. `masked` is lowercased.
fn explain_head(masked: &[char]) -> Option<(Vec<char>, usize)> {
    let mut i = masked.iter().position(|c| !c.is_whitespace())?;
    if masked.get(i..i + 7)? != ['e', 'x', 'p', 'l', 'a', 'i', 'n'] {
        return None;
    }
    i += 7;
    while masked.get(i).is_some_and(|c| c.is_whitespace()) {
        i += 1;
    }
    if masked.get(i) == Some(&'(') {
        if let Some(close) = (i + 1..masked.len()).find(|&k| masked[k] == ')') {
            return Some((masked[i + 1..close].to_vec(), close + 1));
        }
    }
    // Bare words: `ANALYZE`, `ANALYSE`, `VERBOSE`, as many as there are.
    let start = i;
    let mut end = i;
    loop {
        let mut k = end;
        while masked.get(k).is_some_and(|c| c.is_whitespace()) {
            k += 1;
        }
        let word: String = masked[k.min(masked.len())..]
            .iter()
            .take_while(|c| is_word(**c))
            .collect();
        if matches!(word.as_str(), "analyze" | "analyse" | "verbose") {
            end = k + word.len();
        } else {
            break;
        }
    }
    Some((masked[start..end].to_vec(), end))
}

/// `\banaly[sz]e\b(?!\s*(?:false|off|0)\b)` over the option text.
fn analyzes(options: &[char]) -> bool {
    for word in ["analyze", "analyse"] {
        let mut from = 0;
        while let Some(at) = find_word(options, word, from) {
            let mut k = at + word.len();
            while options.get(k).is_some_and(|c| c.is_whitespace()) {
                k += 1;
            }
            let next: String = options[k..].iter().take_while(|c| is_word(**c)).collect();
            if !matches!(next.as_str(), "false" | "off" | "0") {
                return true;
            }
            from = at + 1;
        }
    }
    false
}

/// One pass of `replace(/\([^()]*\)/g, " ")`.
fn strip_innermost_parens(text: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i] == '(' {
            if let Some(len) = text[i + 1..].iter().position(|c| *c == '(' || *c == ')') {
                if text[i + 1 + len] == ')' {
                    out.push(' ');
                    i += len + 2;
                    continue;
                }
            }
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

/// The first UPDATE or DELETE that reaches every row — no WHERE of its own,
/// or a plainly always-true one — and whether it was the always-true kind.
/// `masked` is lowercased. Mirrors `unboundedDml`.
fn unbounded_dml(masked: &[char]) -> Option<(String, bool)> {
    let mut from = 0;
    while let Some((at, verb)) = first_of(masked, &["update", "delete"], from) {
        from = at + 1;
        let before: String = masked[..at].iter().collect();
        let before = before.trim_end();
        let tail: String = before
            .chars()
            .rev()
            .take_while(|c| is_word(*c))
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        if matches!(tail.as_str(), "do" | "for" | "key") {
            continue;
        }
        let mut depth = 0usize;
        let mut own: Vec<char> = Vec::new();
        let mut pos: Vec<usize> = Vec::new();
        let mut end = masked.len();
        for (i, &c) in masked.iter().enumerate().skip(at) {
            if c == '(' {
                depth += 1;
            } else if c == ')' {
                if depth == 0 {
                    end = i;
                    break;
                }
                depth -= 1;
            } else if c == ';' && depth == 0 {
                end = i;
                break;
            }
            if depth == 0 {
                own.push(c);
                pos.push(i);
            }
        }
        let Some(w) = find_word(&own, "where", 0) else {
            return Some((verb.to_string(), false));
        };
        if always_true(&masked[pos[w] + 5..end]) {
            return Some((verb.to_string(), true));
        }
    }
    None
}

/// Is this WHERE condition (masked, lowercased) one of the plainly-always-true
/// ones? Mirrors `alwaysTrue`.
fn always_true(condition: &[char]) -> bool {
    let whole = match find_word(condition, "returning", 0) {
        Some(at) => &condition[..at],
        None => condition,
    };
    let mut parts: Vec<&[char]> = Vec::new();
    let mut start = 0;
    let mut from = 0;
    while let Some(at) = find_word(whole, "or", from) {
        parts.push(&whole[start..at]);
        start = at + 2;
        from = at + 2;
    }
    parts.push(&whole[start..]);
    parts.iter().any(|part| {
        let mut c: String = part.iter().collect::<String>().trim().to_string();
        while c.starts_with('(') && c.ends_with(')') && c.len() >= 2 {
            c = c[1..c.len() - 1].trim().to_string();
        }
        let c: String = c.chars().filter(|ch| !ch.is_whitespace()).collect();
        c == "true" || c == "notfalse" || c == "1" || same_number(&c) || empty_strings_equal(&c)
    })
}

/// `^(\d+)=\1$`
fn same_number(c: &str) -> bool {
    c.split_once('=')
        .is_some_and(|(a, b)| !a.is_empty() && a.chars().all(|ch| ch.is_ascii_digit()) && a == b)
}

/// `^('')?=('')?$` — two literals compared, their contents masked away.
fn empty_strings_equal(c: &str) -> bool {
    c.split_once('=')
        .is_some_and(|(a, b)| matches!(a, "" | "''") && matches!(b, "" | "''"))
}

/// What a dry run takes from a statement: its verb, and the statement with
/// `RETURNING *` added (None when it has a RETURNING of its own, which is
/// then run unchanged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DryRunShape {
    pub verb: tuplenest_driver_api::DmlVerb,
    /// The statement as it is sent for the dry run: the user's text up to
    /// its last code character, without a trailing `;` or comment, so it
    /// can be wrapped. Run for real sends the user's own text.
    pub statement: String,
    pub with_returning: Option<String>,
}

/// Whether `sql` can be dry-run, and how; or why not, as a sentence.
///
/// One INSERT, UPDATE, DELETE or MERGE, possibly behind a WITH: the verb that
/// counts is the top-level one, so `WITH d AS (DELETE …) SELECT …` is a
/// query and is refused (there is nowhere to put a RETURNING). TRUNCATE and
/// DDL are refused by name: DDL is transactional in PostgreSQL, but a dry run
/// is for rows. `dryRunVerb` in `src/lib/sql.tsx` decides when the button is
/// shown; change both.
///
/// The RETURNING goes on a line of its own after the last character of code,
/// so a trailing `-- comment` or `;` cannot swallow or end it.
pub fn dry_run_shape(sql: &str) -> Result<DryRunShape, String> {
    use tuplenest_driver_api::DmlVerb;
    let chars: Vec<char> = sql.chars().collect();
    let masked = lower(&mask_bracket_quotes(&mask_chars(&chars)));
    if let Some(i) = masked.iter().position(|c| *c == ';') {
        if masked[i..]
            .iter()
            .any(|c| !matches!(c, ';' | ' ' | '\t' | '\r' | '\n'))
        {
            return Err(
                "A dry run takes one statement at a time, and this holds more than one.".into(),
            );
        }
    }
    let Some(first) = first_keyword(&masked) else {
        return Err("There is no statement to dry-run.".into());
    };
    // The top-level verb and where it is: depth 0, outside every bracket.
    let mut depth = 0usize;
    let mut top: Option<(String, usize)> = None;
    let mut returning = false;
    let mut i = 0;
    while i < masked.len() {
        let c = masked[i];
        if c == '(' {
            depth += 1;
        } else if c == ')' {
            depth = depth.saturating_sub(1);
        }
        if !is_word(c) || (i > 0 && is_word(masked[i - 1])) {
            i += 1;
            continue;
        }
        let word: String = masked[i..].iter().take_while(|c| is_word(**c)).collect();
        if depth == 0 {
            match (&top, word.as_str()) {
                (
                    None,
                    "insert" | "update" | "delete" | "merge" | "select" | "values" | "table",
                ) => top = Some((word.clone(), i)),
                (Some(_), "returning") => returning = true,
                _ => {}
            }
        }
        i += word.chars().count();
    }
    let verb = match top.as_ref().map(|(w, _)| w.as_str()) {
        Some("insert") if first == "insert" || first == "with" => DmlVerb::Insert,
        Some("update") if first == "update" || first == "with" => DmlVerb::Update,
        Some("delete") if first == "delete" || first == "with" => DmlVerb::Delete,
        Some("merge") if first == "merge" || first == "with" => DmlVerb::Merge,
        _ if first == "truncate" => {
            return Err(
                "TRUNCATE cannot be dry-run: it empties the table at once rather than row by \
                 row, so there are no rows to show."
                    .into(),
            )
        }
        _ if DDL_VERBS.contains(&first.as_str()) => {
            return Err(format!(
                "A dry run is for INSERT, UPDATE, DELETE and MERGE. {} changes database \
                 objects, not rows.",
                first.to_ascii_uppercase()
            ))
        }
        _ if first == "with" => {
            return Err(
                "A dry run is for INSERT, UPDATE, DELETE and MERGE, and the statement after \
                 this WITH is a query."
                    .into(),
            )
        }
        _ => {
            return Err(format!(
                "A dry run is for INSERT, UPDATE, DELETE and MERGE, not {}.",
                first.to_ascii_uppercase()
            ))
        }
    };
    let end = masked
        .iter()
        .rposition(|c| !matches!(c, ';' | ' ' | '\t' | '\r' | '\n'))
        .map_or(0, |k| k + 1);
    let statement: String = chars[..end].iter().collect();
    let with_returning = (!returning).then(|| format!("{statement}\nRETURNING *"));
    Ok(DryRunShape {
        verb,
        statement,
        with_returning,
    })
}

/// The marker a dry run carries into the audit log and history.
pub const DRY_RUN_MARKER: &str = "-- tuplenest:dry-run";

/// `sql` as the audit log and history record a dry run of it.
pub fn dry_run_record(sql: &str) -> String {
    format!("{DRY_RUN_MARKER}\n{sql}")
}

#[cfg(test)]
mod tests {
    //! The cases of `sql.test.tsx` (`needsGuard`, `guardReason`,
    //! `dmlWithoutWhere`) and `complete.test.ts` (`maskLiterals`), with the
    //! environment fixed at prod: the MCP server applies the guard to every
    //! read-and-write connection.
    use super::*;

    fn guarded(sql: &str) -> bool {
        guard_reason(sql).is_some()
    }
    fn why(sql: &str) -> String {
        guard_reason(sql).map(|r| r.why).unwrap_or_default()
    }

    #[test]
    fn sqlite_identifier_quotes_never_look_like_a_where() {
        assert!(guarded("DELETE FROM [where]"));
        assert!(guarded("DELETE FROM `where`"));
        assert!(guarded("UPDATE [t] SET [where] = 1"));
        assert!(!guarded("DELETE FROM [orders] WHERE [id] = 1"));
        assert!(!guarded("UPDATE `t` SET x = 1 WHERE `id` = 2"));
        // SQLite spellings of the statements the guard stops.
        assert!(guarded("DROP TABLE IF EXISTS logs"));
        assert!(guarded("ALTER TABLE t DROP COLUMN x"));
        assert!(guarded("VACUUM"));
        assert!(guarded("UPDATE OR REPLACE t SET x = 1"));
        assert!(guarded("DELETE FROM main.t"));
        assert!(!guarded("INSERT OR REPLACE INTO t VALUES (1)"));
        // A PostgreSQL subscript is still read.
        assert!(!guarded("UPDATE t SET a[1] = 0 WHERE id = 1"));
    }

    #[test]
    fn a_where_in_a_cte_does_not_bound_the_delete_after_it() {
        assert!(guarded(
            "WITH d AS (DELETE FROM a WHERE false) DELETE FROM users"
        ));
        assert!(guarded("WITH d AS (DELETE FROM a) SELECT 1"));
    }

    #[test]
    fn a_where_inside_a_subquery_does_not_bound_the_outer_statement() {
        assert!(guarded("DELETE FROM t USING (SELECT id FROM x WHERE y) s"));
        assert!(guarded("UPDATE t SET a = (SELECT b FROM c WHERE d)"));
    }

    #[test]
    fn still_lets_a_bounded_statement_through() {
        assert!(!guarded(
            "DELETE FROM t WHERE id IN (SELECT id FROM x WHERE y)"
        ));
        assert!(!guarded(
            "WITH d AS (DELETE FROM a WHERE id = 1) DELETE FROM b WHERE id = 2"
        ));
    }

    #[test]
    fn stops_statements_whose_effect_is_not_in_the_text() {
        for sql in [
            "DO $$ BEGIN DELETE FROM t; END $$",
            "CALL purge()",
            "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE",
            "COPY t FROM '/tmp/x.csv'",
        ] {
            assert!(guarded(sql), "{sql}");
        }
    }

    #[test]
    fn does_not_cry_wolf_on_upserts_row_locks_and_copy_to() {
        for sql in [
            "INSERT INTO t VALUES (1) ON CONFLICT (id) DO UPDATE SET a = 1",
            "SELECT * FROM t WHERE id = 1 FOR UPDATE",
            "SELECT * FROM t WHERE id = 1 FOR NO KEY UPDATE",
            "COPY (SELECT * FROM t) TO STDOUT",
            "COPY t TO STDOUT",
        ] {
            assert!(!guarded(sql), "{sql}");
        }
    }

    #[test]
    fn an_always_true_where_is_not_a_where() {
        for sql in [
            "DELETE FROM users WHERE true",
            "delete from users where TRUE;",
            "UPDATE users SET active = false WHERE 1=1",
            "UPDATE users SET active = false WHERE 1 = 1",
            "DELETE FROM users WHERE (1=1)",
            "DELETE FROM users WHERE ((true))",
            "DELETE FROM users WHERE 'a' = 'a'",
            "DELETE FROM users WHERE NOT false",
            "DELETE FROM users WHERE 1",
            "DELETE FROM users WHERE id = 5 OR 1=1",
            "DELETE FROM users WHERE true OR id = 5",
            "DELETE FROM users WHERE 1=1 RETURNING id",
            "WITH gone AS (DELETE FROM users WHERE true RETURNING id) SELECT count(*) FROM gone",
            "DELETE FROM users WHERE 42 = 42 -- just this once",
        ] {
            assert!(why(sql).contains("always true"), "{sql}: {:?}", why(sql));
        }
    }

    #[test]
    fn a_real_where_is_left_alone() {
        for sql in [
            "DELETE FROM users WHERE id = 5",
            "DELETE FROM users WHERE (id = 5)",
            "DELETE FROM users WHERE active = true",
            "DELETE FROM users WHERE true AND id = 5",
            "DELETE FROM users WHERE 1=1 AND id = 5",
            "DELETE FROM users WHERE 1 = 2",
            "DELETE FROM users WHERE name = 'true'",
            "DELETE FROM users WHERE name = 'x' OR name = 'y'",
            "DELETE FROM users WHERE id IN (SELECT id FROM old WHERE true)",
            "UPDATE users SET note = 'where 1=1' WHERE id = 7",
            "DELETE FROM users WHERE flag",
            "DELETE FROM users WHERE id = 11",
        ] {
            assert_eq!(guard_reason(sql), None, "{sql}");
        }
    }

    #[test]
    fn says_there_is_no_where_when_there_is_none() {
        assert!(why("DELETE FROM users").contains("no WHERE clause"));
        assert_eq!(
            unbounded_dml(&lower(&mask_chars(
                &"delete from users".chars().collect::<Vec<_>>()
            ))),
            Some(("delete".into(), false))
        );
    }

    #[test]
    fn explain_analyze_runs_the_statement() {
        for sql in [
            "EXPLAIN ANALYZE DELETE FROM users",
            "explain analyze delete from users",
            "EXPLAIN (ANALYZE) DELETE FROM users",
            "EXPLAIN (ANALYZE, BUFFERS) UPDATE users SET a = 1",
            "EXPLAIN (BUFFERS, ANALYZE true, FORMAT JSON) DELETE FROM users WHERE true",
            "EXPLAIN ANALYZE VERBOSE DROP TABLE users",
            "EXPLAIN ANALYSE DELETE FROM users",
            "/* plan */ EXPLAIN ANALYZE TRUNCATE users",
            "EXPLAIN ANALYZE WITH gone AS (DELETE FROM users RETURNING id) SELECT * FROM gone",
        ] {
            assert!(
                why(sql).starts_with("EXPLAIN ANALYZE runs the statement."),
                "{sql}: {:?}",
                why(sql)
            );
        }
        assert_eq!(
            guard_reason("EXPLAIN ANALYZE DELETE FROM users")
                .unwrap()
                .verb,
            "DELETE"
        );
        assert_eq!(
            guard_reason("EXPLAIN (ANALYZE) DROP TABLE users")
                .unwrap()
                .verb,
            "DROP"
        );
    }

    #[test]
    fn a_plain_explain_is_left_alone() {
        for sql in [
            "EXPLAIN DELETE FROM users",
            "EXPLAIN (BUFFERS false) DELETE FROM users",
            "EXPLAIN (ANALYZE false) DELETE FROM users",
            "EXPLAIN (ANALYZE off, VERBOSE) DELETE FROM users",
            "EXPLAIN VERBOSE DROP TABLE users",
            "EXPLAIN ANALYZE SELECT * FROM users",
            "EXPLAIN ANALYZE DELETE FROM users WHERE id = 1",
            "EXPLAIN (ANALYZE) UPDATE users SET a = 1 WHERE id = 1",
            "EXPLAIN SELECT 'analyze delete from users'",
        ] {
            assert_eq!(guard_reason(sql), None, "{sql}");
        }
    }

    #[test]
    fn needs_guard_basics() {
        assert!(guarded("update t set a=1"));
        assert!(guarded("delete from t"));
        assert!(!guarded("update t set a=1 where id=2"));
        assert!(guarded("   DELETE FROM t"));
        assert!(!guarded("select * from t"));
        assert!(!guarded(""));
        assert!(!guarded("-- only a comment"));
    }

    #[test]
    fn adversarial_corpus_each_of_these_once_slipped_through() {
        for sql in [
            "DELETE FROM users -- where",
            "DELETE FROM users /* where */",
            "UPDATE t SET a='where'",
            "UPDATE t SET a=$$where$$",
            "UPDATE t SET a=$x$where$x$",
            "-- audit\nDELETE FROM users",
            "/*x*/DELETE FROM users",
            "WITH x AS (SELECT 1) DELETE FROM users",
            "WITH x AS (SELECT 1) UPDATE users SET a=1",
            "TRUNCATE users",
            "DROP TABLE users",
            "ALTER TABLE users DROP COLUMN a",
            "GRANT ALL ON users TO public",
        ] {
            assert!(guarded(sql), "{sql}");
        }
        for sql in [
            "UPDATE t SET a=1 -- note\nWHERE id=1",
            "UPDATE t SET a='where' WHERE id=1",
            "DELETE FROM t /* note */ WHERE id=1",
            "SELECT * FROM t",
            "INSERT INTO t VALUES (1)",
            "WITH x AS (SELECT 1) SELECT * FROM x",
        ] {
            assert!(!guarded(sql), "{sql}");
        }
    }

    #[test]
    fn explains_itself() {
        let r = guard_reason("delete from t").unwrap();
        assert_eq!(r.verb, "DELETE");
        assert!(r.why.contains("every row"));
        let r = guard_reason("drop table t").unwrap();
        assert_eq!(r.verb, "DROP");
        assert!(r.why.contains("database objects"));
        assert_eq!(guard_reason("select 1"), None);
    }

    #[test]
    fn masking_keeps_length_and_blanks_what_is_not_code() {
        let sp = |n: usize| " ".repeat(n);
        let cases = [
            ("select 'a;b' from t", format!("select '{}' from t", sp(3))),
            ("select $$x;y$$", format!("select $${}$$", sp(3))),
            ("select $t$ 'q $t$", format!("select $t${}$t$", sp(4))),
            ("/* a /* b */ c */x", format!("{}x", sp(17))),
            ("e'it\\'s' x", format!("e'{}' x", sp(5))),
            ("'it''s' x", format!("'{}' x", sp(5))),
            ("\"Col\" -- c\ny", format!("\"{}\"{}\ny", sp(3), sp(5))),
            ("select $1, $2", "select $1, $2".to_string()),
            // As in TypeScript: an unterminated literal keeps its last char.
            ("'unterminated", format!("'{}d", sp(11))),
            ("/* open", sp(7)),
        ];
        for (sql, want) in cases {
            let got = mask_literals(sql);
            assert_eq!(got, want, "{sql:?}");
            assert_eq!(got.chars().count(), sql.chars().count());
        }
        // Non-ASCII text keeps its character count too.
        assert_eq!(mask_literals("'héllo' é").chars().count(), 9);
    }

    #[test]
    fn write_reason_accepts_plain_reads() {
        for sql in [
            "select status, count(*) from orders group by 1",
            "  -- monthly\nSELECT 1;",
            "with t as (select 1 as n) select n from t",
            "select updated_at, deleted from orders",
            "select * from orders for update",
            "select * from orders for no key update",
            "select 'insert into x' as s",
            "select \"update\" from t",
            "values (1), (2)",
            "table orders",
            "show work_mem",
            "explain select 1",
        ] {
            assert_eq!(write_reason(sql), None, "{sql}");
        }
    }

    #[test]
    fn write_reason_refuses_any_write() {
        for sql in [
            "update orders set x = 1 where id = 1",
            "delete from orders where id = 1",
            "insert into t values (1)",
            "with gone as (delete from users returning id) select count(*) from gone",
            "select * into backup_t from t",
            "explain analyze delete from t where id = 1",
            "drop table t",
            "set work_mem = '1GB'",
            "copy t to stdout",
            "call purge()",
            "select 1; delete from t",
            "",
            "-- nothing",
        ] {
            assert!(write_reason(sql).is_some(), "{sql}");
        }
        assert_eq!(
            write_reason("select 1; select 2").as_deref(),
            Some("It holds more than one statement.")
        );
    }
}

#[cfg(test)]
mod dry_run_tests {
    use super::*;
    use tuplenest_driver_api::DmlVerb;

    fn shape(sql: &str) -> DryRunShape {
        dry_run_shape(sql).unwrap_or_else(|e| panic!("{sql}: {e}"))
    }

    #[test]
    fn each_dml_verb_is_taken_and_gets_returning_on_its_own_line() {
        for (sql, verb) in [
            ("UPDATE t SET a = 1 WHERE id = 2", DmlVerb::Update),
            ("delete from t where id = 2;", DmlVerb::Delete),
            ("INSERT INTO t VALUES (1)", DmlVerb::Insert),
            (
                "MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE",
                DmlVerb::Merge,
            ),
            (
                "WITH x AS (SELECT 1 AS id) DELETE FROM t USING x WHERE t.id = x.id",
                DmlVerb::Delete,
            ),
            ("-- note\nUPDATE t SET a = 1", DmlVerb::Update),
        ] {
            let s = shape(sql);
            assert_eq!(s.verb, verb, "{sql}");
            let r = s.with_returning.unwrap();
            assert!(r.ends_with("\nRETURNING *"), "{sql}: {r}");
            assert!(!r.contains(';'), "{sql}: {r}");
        }
    }

    #[test]
    fn a_trailing_comment_or_semicolon_cannot_swallow_the_returning() {
        assert_eq!(
            shape("UPDATE t SET a = 1 -- just one\n")
                .with_returning
                .unwrap(),
            "UPDATE t SET a = 1\nRETURNING *"
        );
        assert_eq!(
            shape("DELETE FROM t WHERE id = 1; /* done */ ")
                .with_returning
                .unwrap(),
            "DELETE FROM t WHERE id = 1\nRETURNING *"
        );
        assert_eq!(
            shape("UPDATE t SET a = 'x;y' WHERE b = 'returning'")
                .with_returning
                .unwrap(),
            "UPDATE t SET a = 'x;y' WHERE b = 'returning'\nRETURNING *"
        );
    }

    #[test]
    fn a_statement_with_its_own_returning_is_left_as_it_is() {
        for sql in [
            "DELETE FROM t WHERE id = 1 RETURNING id",
            "INSERT INTO t VALUES (1) RETURNING *;",
            "UPDATE t SET a = 1 returning a, b",
        ] {
            assert_eq!(shape(sql).with_returning, None, "{sql}");
        }
        // A RETURNING inside a CTE belongs to the CTE, not the statement.
        assert!(
            shape("WITH d AS (DELETE FROM a RETURNING id) INSERT INTO b SELECT id FROM d")
                .with_returning
                .is_some()
        );
        // Nor does one in a comment or string count.
        assert!(shape("UPDATE t SET a = 1 -- RETURNING *")
            .with_returning
            .is_some());
    }

    #[test]
    fn the_statement_sent_ends_at_its_last_code_so_it_can_be_wrapped() {
        // A trailing semicolon, whitespace or comment would break the CTE the
        // driver wraps a dry run in: `WITH x AS (… RETURNING id;)`.
        for (sql, statement) in [
            (
                "DELETE FROM t WHERE id = 1 RETURNING id;",
                "DELETE FROM t WHERE id = 1 RETURNING id",
            ),
            (
                "DELETE FROM t WHERE id = 1 RETURNING id ;  \n",
                "DELETE FROM t WHERE id = 1 RETURNING id",
            ),
            ("UPDATE t SET a = 1 -- note\n;", "UPDATE t SET a = 1"),
            ("UPDATE t SET a = 1; -- done", "UPDATE t SET a = 1"),
            (
                "/* lead */ UPDATE \"Odd Name\" SET a = ';' WHERE b = 2;",
                "/* lead */ UPDATE \"Odd Name\" SET a = ';' WHERE b = 2",
            ),
            (
                "INSERT INTO t VALUES ($$a;b$$)",
                "INSERT INTO t VALUES ($$a;b$$)",
            ),
        ] {
            let s = shape(sql);
            assert_eq!(s.statement, statement, "{sql}");
            if let Some(r) = s.with_returning {
                assert_eq!(r, format!("{statement}\nRETURNING *"), "{sql}");
            }
        }
    }

    #[test]
    fn several_statements_truncate_ddl_and_queries_are_refused() {
        for (sql, says) in [
            ("UPDATE t SET a = 1; DELETE FROM t", "one statement"),
            ("TRUNCATE t", "TRUNCATE"),
            ("DROP TABLE t", "DROP"),
            ("ALTER TABLE t ADD c int", "ALTER"),
            ("CREATE TABLE x (a int)", "CREATE"),
            ("SELECT * FROM t", "SELECT"),
            (
                "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
                "query",
            ),
            ("EXPLAIN ANALYZE DELETE FROM t", "EXPLAIN"),
            ("DO $$ BEGIN DELETE FROM t; END $$", "DO"),
            ("CALL purge()", "CALL"),
            ("COPY t FROM '/tmp/x'", "COPY"),
            ("-- nothing", "no statement"),
        ] {
            let e = dry_run_shape(sql).expect_err(sql);
            assert!(e.contains(says), "{sql}: {e}");
        }
    }

    #[test]
    fn the_record_is_marked() {
        assert_eq!(
            dry_run_record("DELETE FROM t"),
            "-- tuplenest:dry-run\nDELETE FROM t"
        );
    }
}

#[cfg(test)]
mod confirmation_tests {
    use super::*;

    #[test]
    fn prod_and_staging_ask_for_every_write_and_every_destructive_statement() {
        for env in ["prod", "staging"] {
            for sql in [
                "delete from orders where status = 'new'",
                "update users set a = 1 where id = 7",
                "insert into t default values",
                "with d as (delete from t where id = 1 returning *) select * from d",
                "select * into t2 from t",
                "merge into t using s on t.id = s.id when matched then delete",
                "do $$ begin delete from orders; end $$",
                "call purge()",
                "copy t from '/tmp/rows.csv'",
                "explain analyze update t set a = 1 where id = 1",
                "drop table t",
                "alter table t add column c int",
                "delete from t",
            ] {
                assert!(needs_confirmation(sql, Some(env), false), "{env}: {sql}");
            }
            for sql in [
                "select 1",
                "select * from t where id = 1 for update",
                "select * from t for no key update",
                "explain delete from t where id = 1",
                "select 'insert into' as text",
                "-- update t set a = 1\nselect 1",
                "BEGIN",
                "SAVEPOINT tuplenest_edit",
                "SET search_path = app",
                "select updated_at from t",
            ] {
                assert!(!needs_confirmation(sql, Some(env), false), "{env}: {sql}");
            }
        }
    }

    #[test]
    fn a_dry_run_asks_on_prod_and_only_for_destructive_statements_on_staging() {
        let bounded = "delete from t where id = 1";
        assert!(needs_confirmation(bounded, Some("prod"), true));
        assert!(!needs_confirmation(bounded, Some("staging"), true));
        assert!(needs_confirmation("delete from t", Some("staging"), true));
        assert!(!needs_confirmation(bounded, Some("dev"), true));
    }

    #[test]
    fn elsewhere_only_the_worst_cases_ask() {
        for env in [Some("dev"), Some("test"), None] {
            for sql in [
                "delete from t",
                "update t set a = 1",
                "delete from t where 1 = 1",
                "drop table t",
                "truncate t",
            ] {
                assert!(needs_confirmation(sql, env, false), "{env:?}: {sql}");
            }
            for sql in [
                "delete from t where id = 1",
                "insert into t values (1)",
                "alter table t add column c int",
                "create table x (id int)",
                "select 1",
            ] {
                assert!(!needs_confirmation(sql, env, false), "{env:?}: {sql}");
            }
        }
    }
}
