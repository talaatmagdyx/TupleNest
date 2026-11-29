import { describe, expect, it } from "vitest";
import { BLOCKS_ALL, BLOCKS_NONE, BLOCKS_WRITES, lockInfo, lockWarning, stepTabName, type SaferForm } from "./locks";
import { guardReason, guardTarget } from "./sql";
import { maskLiterals } from "./complete";

const L = (sql: string) => {
  const i = lockInfo(sql);
  if (!i) throw new Error(`no lock info for ${sql}`);
  return i;
};

/** How many statements a text is, by top-level `;` on masked text. A
 *  `;` inside a string or comment does not count. */
function statementCount(sql: string): number {
  return maskLiterals(sql)
    .split(";")
    .filter((part) => part.trim() !== "").length;
}

/** A one-statement form: its text. */
const replaced = (f: SaferForm | null) => {
  if (f?.kind !== "replace") throw new Error(`expected a replace form, got ${JSON.stringify(f)}`);
  expect(statementCount(f.sql)).toBe(1);
  return f.sql;
};

/** A multi-step form: each step's text, after checking each is one statement. */
const stepSql = (f: SaferForm | null) => {
  if (f?.kind !== "steps") throw new Error(`expected a steps form, got ${JSON.stringify(f)}`);
  for (const st of f.steps) expect(statementCount(st.sql), st.sql).toBe(1);
  return f.steps.map((st) => st.sql);
};

const labels = (f: SaferForm | null) => (f?.kind === "steps" ? f.steps.map((st) => st.label) : []);

describe("statementCount (the test's own splitter)", () => {
  it("counts top-level statements only", () => {
    expect(statementCount("select 1")).toBe(1);
    expect(statementCount("select 1;")).toBe(1);
    expect(statementCount("select ';'; -- ; \n")).toBe(1);
    expect(statementCount("set x = 1; select 1")).toBe(2);
  });
});

describe("stepTabName", () => {
  it("names a step's tab", () => {
    expect(stepTabName(0, 3, "add constraint NOT VALID")).toBe("step 1 of 3 · add constraint NOT VALID.sql");
    expect(stepTabName(1, 2, "validate")).toBe("step 2 of 2 · validate.sql");
  });
});

describe("lock_timeout, as three steps", () => {
  it.each([
    ["TRUNCATE orders", "SET", "RESET", "truncate"],
    ['drop index "S"."Ix"', "set", "reset", "drop index"],
    ["ALTER TABLE t RENAME COLUMN a TO b;", "SET", "RESET", "alter table"],
  ])("%s: SET, the statement as typed, RESET", (sql, set, reset, label) => {
    const f = L(sql).lockTimeout;
    expect(stepSql(f)).toEqual([`${set} lock_timeout = '5s';`, sql, `${reset} lock_timeout;`]);
    expect(labels(f)).toEqual(["set lock_timeout", label, "reset lock_timeout"]);
  });

  it("keeps a leading and a trailing comment with the statement", () => {
    expect(stepSql(L("-- weekly\nTRUNCATE t; -- done").lockTimeout)[1]).toBe("-- weekly\nTRUNCATE t; -- done");
  });

  it("is not offered below ACCESS EXCLUSIVE", () => {
    expect(L("CREATE INDEX i ON t (a)").lockTimeout).toBeNull();
    expect(L("ALTER TABLE t ADD CONSTRAINT f FOREIGN KEY (a) REFERENCES u (id)").lockTimeout).toBeNull();
  });
});

describe("lockWarning — where the section shows", () => {
  it.each(["prod", "staging"])("shows on %s PostgreSQL", (env) => {
    expect(lockWarning("CREATE INDEX i ON t (a)", env, "postgres")?.lock).toBe("SHARE");
  });

  it.each(["dev", "test", null, undefined])("not on %s", (env) => {
    expect(lockWarning("CREATE INDEX i ON t (a)", env, "postgres")).toBeNull();
  });

  it("not on SQLite, not without an engine", () => {
    expect(lockWarning("CREATE INDEX i ON t (a)", "prod", "sqlite")).toBeNull();
    expect(lockWarning("DROP TABLE t", "prod", null)).toBeNull();
  });
});

describe("CREATE INDEX", () => {
  it("takes SHARE, blocks writes, and offers CONCURRENTLY", () => {
    const i = L("CREATE INDEX orders_by_customer ON orders (customer_id)");
    expect(i).toMatchObject({ lock: "SHARE", certain: true, blocks: BLOCKS_WRITES, lockTimeout: null });
    expect(i.advice).toMatch(/CONCURRENTLY builds it without blocking writes/);
    expect(i.advice).toMatch(/can't run inside a transaction block/);
    expect(replaced(i.safer)).toBe("CREATE INDEX CONCURRENTLY orders_by_customer ON orders (customer_id)");
  });

  it("keeps UNIQUE, IF NOT EXISTS, quoting, schema and a trailing semicolon", () => {
    expect(replaced(L('CREATE UNIQUE INDEX IF NOT EXISTS "Ix" ON "Sales"."Order Lines" ("Id");').safer)).toBe(
      'CREATE UNIQUE INDEX CONCURRENTLY IF NOT EXISTS "Ix" ON "Sales"."Order Lines" ("Id");',
    );
  });

  it("lowercase in, lowercase out; comments are skipped and kept", () => {
    expect(replaced(L("-- for the report\ncreate /* hot */ index i on t (a)").safer)).toBe(
      "-- for the report\ncreate /* hot */ index concurrently i on t (a)",
    );
  });

  it("an index without a name still gets the rewrite", () => {
    expect(replaced(L("create index on t (a)").safer)).toBe("create index concurrently on t (a)");
  });

  it("ON ONLY (a partitioned parent) gets no rewrite", () => {
    expect(L("CREATE INDEX i ON ONLY measurements (logdate)").safer).toBeNull();
  });

  it("already CONCURRENTLY: no rewrite, and says what it does take", () => {
    const i = L("create index concurrently i on t (a)");
    expect(i).toMatchObject({ lock: "SHARE UPDATE EXCLUSIVE", blocks: BLOCKS_NONE, safer: null, lockTimeout: null });
    expect(i.notes.join(" ")).toMatch(/INVALID index/);
  });

  it("CREATE TABLE and friends get no section", () => {
    expect(lockInfo("CREATE TABLE t (a int)")).toBeNull();
    expect(lockInfo("create view v as select 1")).toBeNull();
  });
});

describe("DROP INDEX", () => {
  it("takes ACCESS EXCLUSIVE on the table and offers CONCURRENTLY", () => {
    const i = L('DROP INDEX IF EXISTS "public"."Ix"');
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", on: "on the index's table", blocks: BLOCKS_ALL });
    expect(replaced(i.safer)).toBe('DROP INDEX CONCURRENTLY IF EXISTS "public"."Ix"');
    expect(stepSql(i.lockTimeout)[1]).toBe('DROP INDEX IF EXISTS "public"."Ix"');
  });

  it("no rewrite for several indexes or CASCADE, which CONCURRENTLY refuses", () => {
    expect(L("drop index a, b").safer).toBeNull();
    expect(L("drop index a cascade").safer).toBeNull();
    expect(replaced(L("drop index a restrict").safer)).toBe("drop index concurrently a restrict");
  });

  it("already CONCURRENTLY: no rewrite", () => {
    expect(L("DROP INDEX CONCURRENTLY a")).toMatchObject({ lock: "SHARE UPDATE EXCLUSIVE", safer: null, lockTimeout: null });
  });
});

describe("REINDEX", () => {
  it("INDEX: ACCESS EXCLUSIVE on the index, SHARE on the table", () => {
    const i = L('REINDEX INDEX "S"."Ix"');
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", on: "on the index, and SHARE on its table" });
    expect(i.blocks).toBe("writes, and reads that use the index");
    expect(replaced(i.safer)).toBe('REINDEX INDEX CONCURRENTLY "S"."Ix"');
    expect(i.lockTimeout).not.toBeNull();
  });

  it("TABLE, with an option list, lowercase", () => {
    expect(replaced(L("reindex (verbose) table orders").safer)).toBe("reindex (verbose) table concurrently orders");
  });

  it("SYSTEM can't be concurrent", () => {
    const i = L("REINDEX SYSTEM");
    expect(i.safer).toBeNull();
    expect(i.advice).toMatch(/System catalogs/);
  });

  it("already CONCURRENTLY, either spelling: no rewrite", () => {
    expect(L("REINDEX TABLE CONCURRENTLY t")).toMatchObject({ lock: "SHARE UPDATE EXCLUSIVE", safer: null });
    expect(L("REINDEX (CONCURRENTLY) TABLE t")).toMatchObject({ lock: "SHARE UPDATE EXCLUSIVE", safer: null });
  });
});

describe("ALTER TABLE … ADD CONSTRAINT FOREIGN KEY / CHECK", () => {
  it("FOREIGN KEY: SHARE ROW EXCLUSIVE on both tables, then NOT VALID + VALIDATE", () => {
    const i = L('ALTER TABLE "Sales"."Orders" ADD CONSTRAINT "Orders_Customer_fk" FOREIGN KEY ("CustomerId") REFERENCES "Sales"."Customers" ("Id");');
    expect(i).toMatchObject({ lock: "SHARE ROW EXCLUSIVE", on: "on the table and the table it references", blocks: "writes on both tables; reads go on" });
    expect(i.lockTimeout).toBeNull();
    expect(i.notes.join(" ")).toMatch(/checked against the referenced table/);
    expect(i.advice).toMatch(/NOT VALID/);
    expect(stepSql(i.safer)).toEqual([
      'ALTER TABLE "Sales"."Orders" ADD CONSTRAINT "Orders_Customer_fk" FOREIGN KEY ("CustomerId") REFERENCES "Sales"."Customers" ("Id") NOT VALID;',
      'ALTER TABLE "Sales"."Orders" VALIDATE CONSTRAINT "Orders_Customer_fk";',
    ]);
    expect(labels(i.safer)).toEqual(["add constraint NOT VALID", "validate"]);
  });

  it("CHECK: ACCESS EXCLUSIVE, lowercase, with IF EXISTS ONLY kept", () => {
    const i = L("alter table if exists only orders add constraint qty_pos check (qty > 0) -- no negatives");
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", blocks: BLOCKS_ALL });
    // The comment stays with the statement it was written on.
    expect(stepSql(i.safer)).toEqual([
      "alter table if exists only orders add constraint qty_pos check (qty > 0) not valid; -- no negatives",
      "alter table if exists only orders validate constraint qty_pos;",
    ]);
    expect(stepSql(i.lockTimeout)).toEqual([
      "set lock_timeout = '5s';",
      "alter table if exists only orders add constraint qty_pos check (qty > 0) -- no negatives",
      "reset lock_timeout;",
    ]);
  });

  it("a string with a comma, a keyword or a semicolon in the CHECK does not split it", () => {
    expect(stepSql(L("ALTER TABLE t ADD CONSTRAINT c CHECK (s <> 'a, not valid;')").safer)).toEqual([
      "ALTER TABLE t ADD CONSTRAINT c CHECK (s <> 'a, not valid;') NOT VALID;",
      "ALTER TABLE t VALIDATE CONSTRAINT c;",
    ]);
  });

  it("unnamed: advice to name it, no rewrite", () => {
    const i = L("ALTER TABLE t ADD FOREIGN KEY (a) REFERENCES u (id)");
    expect(i.safer).toBeNull();
    expect(i.advice).toMatch(/Name the constraint/);
  });

  it("already NOT VALID: no rewrite, says to VALIDATE later", () => {
    const i = L("ALTER TABLE t ADD CONSTRAINT f FOREIGN KEY (a) REFERENCES u (id) NOT VALID");
    expect(i.safer).toBeNull();
    expect(i.notes.join(" ")).toMatch(/VALIDATE CONSTRAINT afterwards/);
  });
});

describe("ALTER TABLE … SET NOT NULL", () => {
  it("ACCESS EXCLUSIVE and a scan; the CHECK route, quoting kept", () => {
    const i = L('ALTER TABLE "S"."Users" ALTER COLUMN "Email" SET NOT NULL;');
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", blocks: BLOCKS_ALL });
    expect(i.notes.join(" ")).toMatch(/scanned for NULLs/);
    expect(stepSql(i.safer)).toEqual([
      'ALTER TABLE "S"."Users" ADD CONSTRAINT "Email_not_null" CHECK ("Email" IS NOT NULL) NOT VALID;',
      'ALTER TABLE "S"."Users" VALIDATE CONSTRAINT "Email_not_null";',
      'ALTER TABLE "S"."Users" ALTER COLUMN "Email" SET NOT NULL;',
      'ALTER TABLE "S"."Users" DROP CONSTRAINT "Email_not_null";',
    ]);
    expect(labels(i.safer)).toEqual(["add check NOT VALID", "validate", "set not null", "drop check"]);
  });

  it("lowercase, without COLUMN, the leading comment kept with the user's own statement", () => {
    expect(stepSql(L("-- make it required\nalter table users alter email set not null").safer)).toEqual([
      "alter table users add constraint email_not_null check (email is not null) not valid;",
      "alter table users validate constraint email_not_null;",
      "-- make it required\nalter table users alter email set not null;",
      "alter table users drop constraint email_not_null;",
    ]);
  });
});

describe("ALTER TABLE … ALTER COLUMN TYPE", () => {
  it("ACCESS EXCLUSIVE, warns of a rewrite, explains the pattern, no rewrite button", () => {
    const i = L("ALTER TABLE t ALTER COLUMN amount TYPE numeric(12,2)");
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", safer: null });
    expect(i.notes.join(" ")).toMatch(/may rewrite the whole table/);
    expect(i.advice).toMatch(/add a new column, backfill it in batches, then swap/);
    expect(i.lockTimeout).not.toBeNull();
  });

  it("SET DATA TYPE too", () => {
    expect(L("alter table t alter column a set data type bigint").notes.join(" ")).toMatch(/rewrite/);
  });
});

describe("ALTER TABLE … ADD COLUMN … DEFAULT", () => {
  const note = (sql: string) => L(sql).notes.join(" ");

  it.each([
    "ALTER TABLE t ADD COLUMN flag boolean DEFAULT false NOT NULL",
    "ALTER TABLE t ADD COLUMN IF NOT EXISTS n int DEFAULT 0",
    "alter table t add column s text default 'a, b'::text",
    "ALTER TABLE t ADD COLUMN created timestamptz DEFAULT now()",
    "ALTER TABLE t ADD COLUMN created timestamptz DEFAULT CURRENT_TIMESTAMP",
    "ALTER TABLE t ADD COLUMN x int DEFAULT NULL",
    "ALTER TABLE t ADD x int",
  ])("no rewrite for a constant or stable default: %s", (sql) => {
    expect(note(sql)).toMatch(/^No rewrite/);
    expect(L(sql).advice).toBeNull();
    expect(L(sql).lock).toBe("ACCESS EXCLUSIVE");
  });

  it.each([
    "ALTER TABLE t ADD COLUMN id uuid DEFAULT gen_random_uuid()",
    "ALTER TABLE t ADD COLUMN r float8 DEFAULT random()",
    "ALTER TABLE t ADD COLUMN at timestamptz DEFAULT clock_timestamp()",
    "ALTER TABLE t ADD COLUMN n bigserial",
    "ALTER TABLE t ADD COLUMN n int GENERATED ALWAYS AS IDENTITY",
    "ALTER TABLE t ADD COLUMN total numeric GENERATED ALWAYS AS (qty * price) STORED",
  ])("a rewrite for a volatile default: %s", (sql) => {
    expect(note(sql)).toMatch(/rewrites the whole table/);
    expect(L(sql).advice).toMatch(/SET DEFAULT/);
  });

  it("says 'possible' when it can't tell", () => {
    expect(note("ALTER TABLE t ADD COLUMN c text DEFAULT my_func()")).toMatch(/A rewrite is possible/);
  });
});

describe("ALTER TABLE — other actions", () => {
  it("ADD PRIMARY KEY / UNIQUE: builds an index under the lock", () => {
    expect(L("ALTER TABLE t ADD CONSTRAINT t_pk PRIMARY KEY (id)").advice).toMatch(/CREATE UNIQUE INDEX CONCURRENTLY/);
    expect(L("ALTER TABLE t ADD CONSTRAINT u UNIQUE USING INDEX t_u").notes.join(" ")).toMatch(/brief/);
  });

  it("an action it does not know: may take ACCESS EXCLUSIVE", () => {
    const i = L("ALTER TABLE t RENAME COLUMN a TO b");
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", certain: false, safer: null });
    expect(stepSql(i.lockTimeout)[1]).toBe("ALTER TABLE t RENAME COLUMN a TO b");
  });

  it("several actions: the strongest lock, no rewrite", () => {
    const i = L("ALTER TABLE t ADD CONSTRAINT f FOREIGN KEY (a) REFERENCES u (id), ALTER COLUMN b SET NOT NULL");
    expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", certain: true, safer: null });
    expect(i.advice).toMatch(/one ALTER TABLE per change/);
  });

  it("ALTER of anything but a table: no section", () => {
    expect(lockInfo("ALTER INDEX i RENAME TO j")).toBeNull();
    expect(lockInfo("ALTER ROLE r LOGIN")).toBeNull();
  });
});

describe("VACUUM FULL, CLUSTER, TRUNCATE, DROP TABLE", () => {
  it.each(["VACUUM FULL orders", "vacuum (full, analyze) orders", "CLUSTER orders USING orders_pkey"])(
    "%s: ACCESS EXCLUSIVE, a rewrite, pg_repack named, no button",
    (sql) => {
      const i = L(sql);
      expect(i).toMatchObject({ lock: "ACCESS EXCLUSIVE", blocks: BLOCKS_ALL, safer: null });
      expect(i.notes.join(" ")).toMatch(/rewrites the whole table/);
      expect(i.advice).toMatch(/pg_repack, an external extension/);
      expect(i.lockTimeout).not.toBeNull();
    },
  );

  it("plain VACUUM, and FULL false, get no section", () => {
    expect(lockInfo("VACUUM orders")).toBeNull();
    expect(lockInfo("VACUUM (FULL false) orders")).toBeNull();
    expect(lockInfo("vacuum analyze orders")).toBeNull();
  });

  it("TRUNCATE and DROP TABLE: ACCESS EXCLUSIVE, lock_timeout only", () => {
    expect(L('TRUNCATE "S"."T"')).toMatchObject({ lock: "ACCESS EXCLUSIVE", on: "on each table it empties", safer: null });
    expect(stepSql(L('TRUNCATE "S"."T"').lockTimeout)[1]).toBe('TRUNCATE "S"."T"');
    expect(L("drop table if exists a, b")).toMatchObject({ lock: "ACCESS EXCLUSIVE", on: "on each table it drops" });
  });
});

describe("what gets no section", () => {
  it.each([
    "SELECT * FROM t",
    "select 'create index i on t (a)'",
    "-- CREATE INDEX i ON t (a)\nSELECT 1",
    "UPDATE t SET a = 1",
    "DELETE FROM t",
    "INSERT INTO t VALUES (1)",
    "WITH x AS (SELECT 1) SELECT * FROM x",
    "",
    "   ",
    "CREATE INDEX i ON t (a); DROP TABLE t",
  ])("%s", (sql) => {
    expect(lockInfo(sql)).toBeNull();
  });
});

describe("the guard itself is unchanged by it", () => {
  it.each([
    ["CREATE INDEX i ON t (a)", "prod", "CREATE", null],
    ["DROP TABLE users", "prod", "DROP", "users"],
    ["DROP INDEX i", "staging", "DROP", "i"],
    ["ALTER TABLE t ALTER COLUMN a SET NOT NULL", "staging", "ALTER", null],
    ["VACUUM FULL t", "prod", "VACUUM", null],
  ])("%s on %s", (sql, env, verb, name) => {
    expect(guardReason(sql, env)?.verb).toBe(verb);
    expect(guardTarget(sql, env)?.name ?? null).toBe(name);
  });
});
