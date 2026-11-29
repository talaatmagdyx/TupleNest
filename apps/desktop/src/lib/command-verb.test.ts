import { describe, expect, it } from "vitest";
import { commandVerb } from "./sql";

describe("commandVerb — what a statement without rows did", () => {
  it.each([
    ["create index on t (a)", "CREATE INDEX"],
    ["CREATE UNIQUE INDEX CONCURRENTLY i ON t (a)", "CREATE INDEX"],
    ["create or replace view v as select 1", "CREATE VIEW"],
    ["create temp table t (a int)", "CREATE TABLE"],
    ["create unlogged table t (a int)", "CREATE TABLE"],
    ["create materialized view m as select 1", "CREATE MATERIALIZED VIEW"],
    ["create foreign data wrapper w", "CREATE FOREIGN DATA WRAPPER"],
    ["create text search configuration c (copy = english)", "CREATE TEXT SEARCH CONFIGURATION"],
    ["create user bob", "CREATE USER"],
    ["create user mapping for bob server s", "CREATE USER MAPPING"],
    ["create constraint trigger t after insert on a for each row execute function f()", "CREATE TRIGGER"],
    ["alter table t add column b int", "ALTER TABLE"],
    ["alter default privileges grant select on tables to bob", "ALTER DEFAULT PRIVILEGES"],
    ["drop table if exists t", "DROP TABLE"],
    ["drop index concurrently i", "DROP INDEX"],
    ["truncate t", "TRUNCATE"],
    ["vacuum (verbose) t", "VACUUM"],
    ["analyze t", "ANALYZE"],
    ["grant select on t to bob", "GRANT"],
    ["revoke all on t from bob", "REVOKE"],
    ["reindex table t", "REINDEX"],
    ["comment on table t is 'x'", "COMMENT"],
    ["set search_path = app", "SET"],
    ["begin", "BEGIN"],
    ["commit", "COMMIT"],
    ["do $$ begin perform 1; end $$", "DO"],
    ["call p()", "CALL"],
    ["refresh materialized view concurrently m", "REFRESH MATERIALIZED VIEW"],
    ["start transaction", "START TRANSACTION"],
    ["pragma foreign_keys = on", "PRAGMA"],
    ["-- a note first\n/* and this */ create index on t (a)", "CREATE INDEX"],
  ])("%s → %s", (sql, verb) => expect(commandVerb(sql)).toBe(verb));

  it.each(["insert into t values (1)", "update t set a = 1", "delete from t", "merge into t using u on true when matched then delete", "copy t from stdin", "replace into t values (1)", "with x as (select 1) delete from t", "   "])(
    "is null for a write of rows, which is told as a count: %s",
    (sql) => expect(commandVerb(sql)).toBeNull(),
  );
});
