//! The structure of tables and views, for the data dictionary export.
//!
//! One shape for every engine, so the document builder in the app never
//! learns which catalog a fact came from. A driver fills what its engine
//! knows and leaves the rest empty: SQLite has no comments and no sizes, and
//! says so with `None`, not with an empty string or a zero that reads as a
//! fact.
//!
//! Structure only. Nothing here is a row of user data: defaults and check
//! constraints may hold constants, but those are part of the schema.

/// The most relations one `dictionary_tables` call describes. The catalog
/// queries are bound to the names asked for, so this is also the bound on
/// what one call reads; a caller with more pages through them.
pub const DICTIONARY_PAGE_MAX: usize = 200;

/// One table or view, with everything the dictionary prints about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictTable {
    pub name: String,
    pub columns: Vec<DictColumn>,
    pub primary_key: Option<DictKey>,
    pub uniques: Vec<DictKey>,
    pub foreign_keys: Vec<DictForeignKey>,
    pub checks: Vec<DictCheck>,
    pub indexes: Vec<DictIndex>,
    /// The planner's estimate (`reltuples`, `sqlite_stat1`); `None` when the
    /// engine has none (never analyzed, or a view).
    pub rows_estimate: Option<i64>,
    /// Table, indexes and TOAST together; `None` where the engine keeps no
    /// size (SQLite) or the relation has no storage (a view).
    pub total_bytes: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictColumn {
    pub name: String,
    pub db_type: String,
    pub nullable: bool,
    /// The default expression, or how the column is generated
    /// (`GENERATED ALWAYS AS IDENTITY`, `GENERATED ALWAYS AS (…) STORED`).
    pub default: Option<String>,
    pub comment: Option<String>,
}

/// A primary key or unique constraint. SQLite names neither.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictKey {
    pub name: Option<String>,
    pub columns: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictForeignKey {
    pub name: Option<String>,
    pub columns: Vec<String>,
    pub ref_schema: String,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    /// The whole constraint as the engine prints it, with its ON DELETE /
    /// ON UPDATE actions.
    pub definition: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictCheck {
    pub name: Option<String>,
    pub definition: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DictIndex {
    pub name: String,
    pub definition: String,
}
