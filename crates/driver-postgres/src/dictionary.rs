//! Catalog reads for the data dictionary export.
//!
//! `DescribeObject`, `ListConstraints` and `ListIndexes` answer for one table
//! at a time, and none of them carries column defaults or the referenced
//! columns of a foreign key. A dictionary of 10,000 tables made of those
//! would be 30,000 round trips; this is four per page of up to
//! [`DICTIONARY_PAGE_MAX`] relations, each bound to the names asked for.
//!
//! Every query reads the system catalogs and the size functions only: no
//! user table is scanned, nothing is written, and no setting is changed, so
//! it runs as it is on a read-only session. Catalog differences across the
//! supported versions (13 to 18):
//!
//! - `reltuples` is -1 for a table never vacuumed or analyzed from 14 on
//!   (0 before): read as unknown.
//! - PostgreSQL 18 stores NOT NULL as `pg_constraint` rows (`contype = 'n'`);
//!   only `p`, `u`, `f` and `c` are read, so they are not reported twice.
//! - PostgreSQL 18 adds virtual generated columns (`attgenerated = 'v'`).
//! - A foreign key that references a partitioned table has one extra row per
//!   referenced partition (`conparentid <> 0`, PostgreSQL 12 and later):
//!   only the constraint the user wrote is read.

use std::collections::HashMap;

use tuplenest_driver_api::{
    DictCheck, DictColumn, DictForeignKey, DictIndex, DictKey, DictTable, DriverError,
    ErrorCategory, DICTIONARY_PAGE_MAX,
};

use crate::{normalize_error, PostgresSession};

/// Relation kinds the dictionary describes: tables, partitioned tables,
/// views, materialized views and foreign tables.
const KINDS: &str = "('r','p','v','m','f')";

const RELATIONS: &str = "
    SELECT c.relname::text,
           CASE
             WHEN c.relkind = 'v' THEN NULL
             WHEN c.relkind = 'p' THEN (
               SELECT (sum(l.reltuples) FILTER (WHERE l.reltuples >= 0))::bigint
               FROM pg_partition_tree(c.oid) t
               JOIN pg_class l ON l.oid = t.relid
               WHERE t.isleaf)
             WHEN c.reltuples < 0 THEN NULL
             ELSE c.reltuples::bigint
           END AS rows_estimate,
           CASE
             WHEN c.relkind IN ('v', 'f') THEN NULL
             WHEN c.relkind = 'p' THEN (
               SELECT sum(pg_total_relation_size(t.relid))::bigint
               FROM pg_partition_tree(c.oid) t)
             ELSE pg_total_relation_size(c.oid)
           END AS total_bytes
    FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND c.relname = ANY ($2::name[]) AND c.relkind IN ";

const COLUMNS: &str = "
    SELECT c.relname::text,
           a.attname::text,
           format_type(a.atttypid, a.atttypmod),
           NOT a.attnotnull,
           pg_get_expr(d.adbin, d.adrelid),
           a.attgenerated::text,
           a.attidentity::text,
           col_description(a.attrelid, a.attnum)
    FROM pg_attribute a
    JOIN pg_class c ON c.oid = a.attrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
    LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
    WHERE n.nspname = $1 AND c.relname = ANY ($2::name[])
      AND a.attnum > 0 AND NOT a.attisdropped
      AND c.relkind IN ";

const CONSTRAINTS: &str = "
    SELECT c.relname::text,
           con.conname::text,
           con.contype::text,
           pg_get_constraintdef(con.oid),
           ARRAY(SELECT a.attname::text
                 FROM unnest(con.conkey) WITH ORDINALITY AS k(num, ord)
                 JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.num
                 ORDER BY k.ord),
           fn.nspname::text,
           fc.relname::text,
           ARRAY(SELECT a.attname::text
                 FROM unnest(con.confkey) WITH ORDINALITY AS k(num, ord)
                 JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.num
                 ORDER BY k.ord)
    FROM pg_constraint con
    JOIN pg_class c ON c.oid = con.conrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
    LEFT JOIN pg_class fc ON fc.oid = con.confrelid
    LEFT JOIN pg_namespace fn ON fn.oid = fc.relnamespace
    WHERE n.nspname = $1 AND c.relname = ANY ($2::name[])
      AND con.contype IN ('p', 'u', 'f', 'c')
      AND con.conparentid = 0
    ORDER BY c.relname, con.contype, con.conname";

const INDEXES: &str = "
    SELECT c.relname::text, ic.relname::text, pg_get_indexdef(i.indexrelid)
    FROM pg_index i
    JOIN pg_class ic ON ic.oid = i.indexrelid
    JOIN pg_class c ON c.oid = i.indrelid
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = $1 AND c.relname = ANY ($2::name[])
    ORDER BY c.relname, i.indisprimary DESC, ic.relname";

/// How a column gets its value when none is given: its default, or how the
/// server generates it.
fn column_default(expr: Option<String>, generated: &str, identity: &str) -> Option<String> {
    match (identity, generated) {
        ("a", _) => Some("GENERATED ALWAYS AS IDENTITY".into()),
        ("d", _) => Some("GENERATED BY DEFAULT AS IDENTITY".into()),
        (_, "s") => Some(format!(
            "GENERATED ALWAYS AS ({}) STORED",
            expr.unwrap_or_default()
        )),
        (_, "v") => Some(format!(
            "GENERATED ALWAYS AS ({}) VIRTUAL",
            expr.unwrap_or_default()
        )),
        _ => expr,
    }
}

impl PostgresSession {
    /// The structure of `names` in `schema`, in the order asked for. A name
    /// that is not a table or view (or no longer exists) is left out.
    pub async fn dictionary_tables(
        &self,
        schema: &str,
        names: &[String],
    ) -> Result<Vec<DictTable>, Box<DriverError>> {
        if names.len() > DICTIONARY_PAGE_MAX {
            return Err(DriverError::new(
                ErrorCategory::Internal,
                format!("At most {DICTIONARY_PAGE_MAX} relations are described at a time"),
            )
            .into());
        }
        if names.is_empty() {
            return Ok(Vec::new());
        }
        let names = names.to_vec();
        let mut by_name: HashMap<String, DictTable> = HashMap::new();

        let rows = self
            .client
            .query(&format!("{RELATIONS}{KINDS}"), &[&schema, &names])
            .await
            .map_err(normalize_error)?;
        for r in rows {
            let name: String = r.get(0);
            by_name.insert(
                name.clone(),
                DictTable {
                    name,
                    rows_estimate: r.get(1),
                    total_bytes: r.get(2),
                    ..Default::default()
                },
            );
        }

        let rows = self
            .client
            .query(
                &format!("{COLUMNS}{KINDS} ORDER BY c.relname, a.attnum"),
                &[&schema, &names],
            )
            .await
            .map_err(normalize_error)?;
        for r in rows {
            let Some(t) = by_name.get_mut(r.get::<_, &str>(0)) else {
                continue;
            };
            let generated: String = r.get(5);
            let identity: String = r.get(6);
            t.columns.push(DictColumn {
                name: r.get(1),
                db_type: r.get(2),
                nullable: r.get(3),
                default: column_default(r.get(4), &generated, &identity),
                comment: r.get(7),
            });
        }

        let rows = self
            .client
            .query(CONSTRAINTS, &[&schema, &names])
            .await
            .map_err(normalize_error)?;
        for r in rows {
            let Some(t) = by_name.get_mut(r.get::<_, &str>(0)) else {
                continue;
            };
            let name: String = r.get(1);
            let kind: String = r.get(2);
            let definition: String = r.get::<_, Option<String>>(3).unwrap_or_default();
            let columns: Vec<String> = r.get(4);
            match kind.as_str() {
                "p" => {
                    t.primary_key = Some(DictKey {
                        name: Some(name),
                        columns,
                    })
                }
                "u" => t.uniques.push(DictKey {
                    name: Some(name),
                    columns,
                }),
                "f" => t.foreign_keys.push(DictForeignKey {
                    name: Some(name),
                    columns,
                    ref_schema: r.get::<_, Option<String>>(5).unwrap_or_default(),
                    ref_table: r.get::<_, Option<String>>(6).unwrap_or_default(),
                    ref_columns: r.get(7),
                    definition,
                }),
                _ => t.checks.push(DictCheck {
                    name: Some(name),
                    definition,
                }),
            }
        }

        let rows = self
            .client
            .query(INDEXES, &[&schema, &names])
            .await
            .map_err(normalize_error)?;
        for r in rows {
            if let Some(t) = by_name.get_mut(r.get::<_, &str>(0)) {
                t.indexes.push(DictIndex {
                    name: r.get(1),
                    definition: r.get(2),
                });
            }
        }

        Ok(names.iter().filter_map(|n| by_name.remove(n)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::column_default;

    #[test]
    fn identity_and_generated_columns_say_how_they_are_filled() {
        assert_eq!(column_default(None, "", ""), None);
        assert_eq!(
            column_default(Some("now()".into()), "", "").as_deref(),
            Some("now()")
        );
        assert_eq!(
            column_default(None, "", "a").as_deref(),
            Some("GENERATED ALWAYS AS IDENTITY")
        );
        assert_eq!(
            column_default(None, "", "d").as_deref(),
            Some("GENERATED BY DEFAULT AS IDENTITY")
        );
        assert_eq!(
            column_default(Some("(a * 2)".into()), "s", "").as_deref(),
            Some("GENERATED ALWAYS AS ((a * 2)) STORED")
        );
        assert_eq!(
            column_default(Some("(a * 2)".into()), "v", "").as_deref(),
            Some("GENERATED ALWAYS AS ((a * 2)) VIRTUAL")
        );
    }
}
