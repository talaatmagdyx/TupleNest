//! A dry run of one write: run it, keep what it would change, undo it.
//!
//! Each driver opens a transaction (or a savepoint, when one is already
//! open), runs the statement, and rolls back to where it started, on every
//! path: success, error and cancel. All of it is one driver call, so nothing
//! between the steps can leave the transaction open.
//!
//! It is a real execution. It takes the same locks and fires the same
//! triggers; sequences advance, and what the statement does outside the
//! transaction (`dblink`, a volatile function writing over another
//! connection, a call out of the database) is not undone. `NOTIFY` is sent
//! only at commit, so a dry run sends none. Deferred constraints are checked
//! before the rollback, and a lock is waited for at most a few seconds.

use serde::{Deserialize, Serialize};

use crate::error::{DriverError, ErrorCategory};
use crate::request::{ExecutionSummary, QueryRequest};

/// The statement kinds a dry run takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DmlVerb {
    Insert,
    Update,
    Delete,
    Merge,
}

/// What to dry-run.
#[derive(Debug, Clone)]
pub struct DryRunRequest {
    /// The statement as the user wrote it.
    pub query: QueryRequest,
    pub verb: DmlVerb,
    /// The statement with `RETURNING *` added, run in its place when the
    /// engine can return rows for it. None when the statement has a RETURNING
    /// of its own, which is then run unchanged.
    pub with_returning: Option<String>,
}

/// Where the dry run started, and so what it rolled back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DryRunScope {
    /// No transaction was open: one was begun, and rolled back.
    Transaction,
    /// The user's transaction was open: a savepoint was set inside it, and
    /// rolled back to. What the transaction did before is still there.
    Savepoint,
}

/// Where the rows shown came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DryRunRows {
    /// `RETURNING *` was added.
    Added,
    /// The statement's own RETURNING, unchanged.
    Own,
    /// The engine cannot return rows for this statement (MERGE before
    /// PostgreSQL 17): the count only.
    CountOnly,
}

#[derive(Debug, Clone)]
pub struct DryRunSummary {
    pub execution: ExecutionSummary,
    pub scope: DryRunScope,
    pub rows: DryRunRows,
}

/// The title of the error a failed rollback is reported with. The app looks
/// for it, so a dry run that was not undone is never shown as an ordinary
/// failed statement.
pub const DRY_RUN_NOT_ROLLED_BACK: &str = "Dry run NOT rolled back";

/// The savepoint (or nothing) a dry run sets, unique per execution.
pub fn savepoint_name(query: &QueryRequest) -> String {
    format!(
        "tuplenest_dry_run_{}",
        query.execution_id.to_string().replace('-', "")
    )
}

/// The loud error for a rollback that failed. Keeps the cause's category, so
/// a lost connection still reads as one (and the server, losing the
/// connection, rolls the transaction back itself).
pub fn not_rolled_back(scope: DryRunScope, cause: &DriverError) -> DriverError {
    let explanation = match scope {
        DryRunScope::Transaction => {
            "The dry run's changes are in a transaction TupleNest opened for it, which is \
             still open and not committed. Roll it back before anything else; \
             disconnecting also rolls it back."
        }
        DryRunScope::Savepoint => {
            "The dry run ran inside your open transaction and could not be undone to its \
             savepoint, so its changes are now part of that transaction. Commit is refused \
             until it is resolved: Rollback undoes the dry run together with your earlier \
             work in that transaction, and disconnecting does the same."
        }
    };
    let mut cause_text = cause.title.clone();
    if let Some(m) = &cause.original_message {
        cause_text.push_str(": ");
        cause_text.push_str(m);
    }
    let mut e = DriverError::new(cause.category, DRY_RUN_NOT_ROLLED_BACK)
        .with_explanation(explanation)
        .with_original_message(cause_text);
    e.native_code = cause.native_code.clone();
    e
}

/// The title of `unresolved_refusal`.
pub const UNRESOLVED_TITLE: &str = "Roll back first: the last dry run was not rolled back";

/// The refusal while a dry run's rollback is unconfirmed: the session holds
/// the dry run's changes in an open transaction, and nothing may run in it,
/// above all a COMMIT, until a ROLLBACK or a reconnect ends it.
pub fn unresolved_refusal() -> DriverError {
    DriverError::new(crate::ErrorCategory::Authorization, UNRESOLVED_TITLE).with_explanation(
        "Its changes are still in an open transaction on this connection. Until that \
         transaction is rolled back (Rollback, or a ROLLBACK statement) or the connection \
         is closed, nothing else runs on it, and Commit is refused. Nothing was run.",
    )
}

/// The refusal for a dry run on a read-only connection.
pub fn read_only_refusal() -> DriverError {
    DriverError::new(
        ErrorCategory::Authorization,
        "Dry run is not offered on a read-only connection",
    )
    .with_explanation("A dry run really executes the write, which a read-only connection refuses.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::ExecutionId;

    #[test]
    fn a_failed_rollback_keeps_the_cause_category_and_says_what_is_left_open() {
        let cause = DriverError::new(ErrorCategory::Network, "Connection closed")
            .with_original_message("socket");
        let e = not_rolled_back(DryRunScope::Savepoint, &cause);
        assert_eq!(e.title, DRY_RUN_NOT_ROLLED_BACK);
        assert_eq!(e.category, ErrorCategory::Network);
        assert!(e
            .explanation
            .contains("Commit is refused until it is resolved"));
        assert!(e.original_message.unwrap().contains("socket"));
    }

    #[test]
    fn savepoint_names_are_plain_identifiers() {
        let q = QueryRequest {
            execution_id: ExecutionId::new(),
            sql: String::new(),
            params: Vec::new(),
            row_limit: 0,
        };
        let name = savepoint_name(&q);
        assert!(name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
    }
}
