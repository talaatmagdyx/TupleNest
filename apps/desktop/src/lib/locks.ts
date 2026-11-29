/**
 * Which lock a PostgreSQL schema change takes, what that lock blocks, and a
 * safer way to write it: the "Locks" section of the guard dialog on `prod`
 * and `staging`.
 *
 * Pure classification of the SQL text, like the guard itself (`guardReason`
 * in sql.tsx): no server is asked, so nothing here knows the table's size,
 * whether it is partitioned, or a column's current type. Where the text alone
 * cannot settle it, the wording says "may".
 *
 * Every lock named here is from the PostgreSQL documentation, versions 13 to
 * 18, which agree on all of it:
 *   - Concurrency Control › Explicit Locking › Table-Level Locks: the modes,
 *     which commands take which, and the conflict table. ACCESS EXCLUSIVE
 *     conflicts with every mode, plain SELECT's ACCESS SHARE included; SHARE
 *     and SHARE ROW EXCLUSIVE conflict with ROW EXCLUSIVE (INSERT, UPDATE,
 *     DELETE) but not with ACCESS SHARE; SHARE UPDATE EXCLUSIVE conflicts
 *     with neither.
 *   - SQL Commands: CREATE INDEX, DROP INDEX, REINDEX, ALTER TABLE, VACUUM,
 *     CLUSTER, TRUNCATE; cited at each case below.
 *
 * The rewrites splice the user's own text: identifiers, quoting, comments and
 * keyword case are sliced from what was typed, never re-spelled.
 */
import { maskLiterals } from "./complete";
import { firstKeyword } from "./sql";
import type { Engine } from "./engine";

export type LockInfo = {
  /** The statement, as the section names it: "CREATE INDEX". */
  what: string;
  /** The strongest lock mode it takes: "SHARE", "ACCESS EXCLUSIVE". */
  lock: string;
  /** Where, when it is not simply "on the table": "on the index, and SHARE on its table". */
  on: string;
  /** false when the text cannot settle it: the section says "may take". */
  certain: boolean;
  /** What waits while the lock is held. */
  blocks: string;
  /** Further facts: a rewrite, a scan, a restriction. */
  notes: string[];
  /** The safer alternative, in one line, or null when there is none to give. */
  advice: string | null;
  /** The statement written the safer way, or null when there is no automatic
   *  rewrite (a type change, VACUUM FULL, an unnamed constraint). */
  safer: SaferForm | null;
  /** For an ACCESS EXCLUSIVE lock: `SET lock_timeout`, the statement, then
   *  `RESET lock_timeout`, as three steps. */
  lockTimeout: SaferForm | null;
};

/** One statement of a multi-step form, and the name of the tab it opens in. */
export type Step = { label: string; sql: string };

/**
 * A safer form. The editor sends one statement per Run, so a button must
 * never leave several statements in one editor (they would fail together):
 *   - `replace`: one statement, put in the guarded statement's place;
 *   - `steps`: one statement per step, each opened in a tab of its own, in
 *     order, so each goes through Run and the guard by itself.
 */
export type SaferForm = { kind: "replace"; sql: string } | { kind: "steps"; steps: Step[] };

/** The tab a step opens in: `step 1 of 3 · set lock_timeout.sql`. */
export function stepTabName(index: number, count: number, label: string): string {
  return `step ${index + 1} of ${count} · ${label}.sql`;
}

export const BLOCKS_WRITES = "writes (INSERT, UPDATE, DELETE); reads go on";
export const BLOCKS_ALL = "reads and writes: every query on the table waits";
export const BLOCKS_NONE = "neither reads nor writes";

const NO_TX_BLOCK = "CONCURRENTLY can't run inside a transaction block: run it outside BEGIN … COMMIT.";

/** One identifier in *masked* text. `maskLiterals` blanks the inside of a
 *  quoted identifier but keeps its quotes, and keeps every offset, so the
 *  same span of the original text is the identifier exactly as typed. */
const IDENT = String.raw`(?:"[^"]*"|[A-Za-z_][A-Za-z0-9_$]*)`;
/** A name, optionally schema-qualified, in masked text. */
const NAME = String.raw`${IDENT}(?:\s*\.\s*${IDENT})*`;

/** Mode strength, to report the strongest of several ALTER TABLE actions. */
const RANK: Record<string, number> = {
  "SHARE UPDATE EXCLUSIVE": 1,
  SHARE: 2,
  "SHARE ROW EXCLUSIVE": 3,
  "ACCESS EXCLUSIVE": 4,
};

/**
 * The Locks section for a statement, or null when there is none to show:
 * not prod or staging, not PostgreSQL (SQLite has no such lock modes), or
 * not one of the schema changes below.
 */
export function lockWarning(sql: string, env: string | null | undefined, engine: Engine | null | undefined): LockInfo | null {
  if (env !== "prod" && env !== "staging") return null;
  if (engine !== "postgres") return null;
  return lockInfo(sql);
}

/** A statement's parts: the masked text, where its code starts and ends, and
 *  the text before (leading comments) and after it (a trailing comment, with
 *  the closing `;` taken out). */
type Shape = { sql: string; m: string; start: number; end: number; lead: string; tail: string; lower: boolean };

function shape(sql: string): Shape | null {
  const m = maskLiterals(sql);
  const first = /\S/.exec(m);
  if (!first) return null;
  const start = first.index;
  let end = m.trimEnd().length;
  if (m[end - 1] === ";") end = m.slice(0, end - 1).trimEnd().length;
  // One statement, as the editor runs: a second one is not classified.
  if (m.slice(start, end).includes(";")) return null;
  const semi = m.indexOf(";", end);
  const tail = (semi === -1 ? sql.slice(end) : sql.slice(end, semi) + sql.slice(semi + 1)).trimEnd();
  // Keywords added by a rewrite follow the case of the statement's own verb.
  const verb = /[A-Za-z]+/.exec(sql.slice(start))?.[0] ?? "";
  return { sql, m, start, end, lead: sql.slice(0, start), tail, lower: verb === verb.toLowerCase() };
}

/** A keyword in the statement's own case. */
const kw = (s: Shape, word: string) => (s.lower ? word.toLowerCase() : word);

/** The statement's code, comments before and after kept where they were. */
const body = (s: Shape) => s.sql.slice(s.start, s.end);

/** A step of an ALTER TABLE rewrite. `original` marks the one that is the
 *  user's statement (or grows from it): it keeps their comments. */
type Draft = { label: string; sql: string; original?: boolean };

/** Drafts as steps, one statement each, ending in `;`. */
function steps(s: Shape, drafts: Draft[]): SaferForm {
  return {
    kind: "steps",
    steps: drafts.map((d) => ({
      label: d.label,
      sql: d.original ? `${s.lead}${d.sql};${s.tail}` : `${d.sql};`,
    })),
  };
}

/** The statement with a keyword inserted after offset `at` (a space before it). */
const insertAt = (s: Shape, at: number, word: string): SaferForm => ({
  kind: "replace",
  sql: s.sql.slice(0, at) + " " + kw(s, word) + s.sql.slice(at),
});

/** `SET lock_timeout`, the statement as typed, `RESET lock_timeout`. */
function withLockTimeout(s: Shape, what: string): SaferForm {
  // Client Connection Defaults › Statement Behavior, lock_timeout: a
  // statement waiting longer than this for a lock is cancelled, rather than
  // waiting in the queue, where everything after it waits behind it. One
  // session serves every tab, so the SET reaches step 2, and the RESET puts
  // the session back to its default.
  return {
    kind: "steps",
    steps: [
      { label: "set lock_timeout", sql: `${kw(s, "SET")} lock_timeout = '5s';` },
      { label: what.toLowerCase(), sql: s.sql.trimEnd() },
      { label: "reset lock_timeout", sql: `${kw(s, "RESET")} lock_timeout;` },
    ],
  };
}

type Given = Pick<LockInfo, "what" | "lock" | "certain" | "blocks"> & Partial<Omit<LockInfo, "lockTimeout">>;

function info(s: Shape, i: Given): LockInfo {
  return {
    on: "on the table",
    notes: [],
    advice: null,
    safer: null,
    ...i,
    lockTimeout: i.lock === "ACCESS EXCLUSIVE" ? withLockTimeout(s, i.what) : null,
  };
}

/** The classification itself, for any engine and environment. */
export function lockInfo(sql: string): LockInfo | null {
  const s = shape(sql);
  if (!s) return null;
  switch (firstKeyword(sql)) {
    case "create":
      return createIndex(s);
    case "drop":
      return drop(s);
    case "reindex":
      return reindex(s);
    case "alter":
      return alterTable(s);
    case "vacuum":
      return vacuumFull(s);
    case "cluster":
      return cluster(s);
    case "truncate":
      // TRUNCATE: "acquires an ACCESS EXCLUSIVE lock on each table it
      // operates on".
      return info(s, { what: "TRUNCATE", lock: "ACCESS EXCLUSIVE", on: "on each table it empties", certain: true, blocks: BLOCKS_ALL });
    default:
      return null;
  }
}

/* ------------------------------------------------------------ indexes */

function createIndex(s: Shape): LockInfo | null {
  const head = /^\s*create\s+(?:unique\s+)?index\b/i.exec(s.m);
  if (!head) return null;
  const at = head[0].length;
  const after = s.m.slice(at, s.end);
  // CREATE INDEX › Building Indexes Concurrently: CONCURRENTLY takes SHARE
  // UPDATE EXCLUSIVE, so writes go on; it waits for transactions that could
  // use the index, and a build that fails leaves an INVALID index behind.
  if (/^\s+concurrently\b/i.test(after)) {
    return info(s, {
      what: "CREATE INDEX CONCURRENTLY",
      lock: "SHARE UPDATE EXCLUSIVE",
      certain: true,
      blocks: BLOCKS_NONE,
      notes: [NO_TX_BLOCK, "It waits for transactions already using the table, and a build that fails leaves an INVALID index to drop."],
    });
  }
  // CREATE INDEX: "a standard index build locks out writes (but not reads)
  // on the table" — a SHARE lock. Concurrent builds are not supported on a
  // partitioned table; `ON ONLY` is that table's parent-only form, so it gets
  // no rewrite.
  const only = /\bon\s+only\b/i.test(after);
  return info(s, {
    what: "CREATE INDEX",
    lock: "SHARE",
    certain: true,
    blocks: BLOCKS_WRITES,
    notes: ["The lock is held for the whole build, which reads every row of the table."],
    advice:
      "CREATE INDEX CONCURRENTLY builds it without blocking writes. It takes longer and can't run inside a transaction block. On a partitioned table, build it concurrently on each partition, then on the parent.",
    safer: only ? null : insertAt(s, at, "CONCURRENTLY"),
  });
}

function drop(s: Shape): LockInfo | null {
  const index = /^\s*drop\s+index\b/i.exec(s.m);
  if (index) {
    const at = index[0].length;
    const after = s.m.slice(at, s.end);
    // DROP INDEX, CONCURRENTLY: "Drop the index without locking out
    // concurrent selects, inserts, updates, and deletes on the index's table.
    // A normal DROP INDEX acquires an ACCESS EXCLUSIVE lock on the table".
    // One index only, no CASCADE, not in a transaction block.
    if (/^\s+concurrently\b/i.test(after)) {
      return info(s, { what: "DROP INDEX CONCURRENTLY", lock: "SHARE UPDATE EXCLUSIVE", certain: true, blocks: BLOCKS_NONE, notes: [NO_TX_BLOCK] });
    }
    const names = new RegExp(String.raw`^(?:\s+if\s+exists)?\s+(${NAME}(?:\s*,\s*${NAME})*)(?:\s+(cascade|restrict))?\s*$`, "i").exec(after);
    const one = !!names && !names[1].includes(",") && names[2]?.toLowerCase() !== "cascade";
    return info(s, {
      what: "DROP INDEX",
      lock: "ACCESS EXCLUSIVE",
      on: "on the index's table",
      certain: true,
      blocks: BLOCKS_ALL,
      advice:
        "DROP INDEX CONCURRENTLY waits for queries using the index instead of locking the table. One index at a time, without CASCADE, outside a transaction block.",
      safer: one ? insertAt(s, at, "CONCURRENTLY") : null,
    });
  }
  // Table-Level Locks, ACCESS EXCLUSIVE: "Acquired by the DROP TABLE,
  // TRUNCATE, REINDEX, CLUSTER, VACUUM FULL, and REFRESH MATERIALIZED VIEW
  // (without CONCURRENTLY) commands."
  if (/^\s*drop\s+table\b/i.test(s.m)) {
    return info(s, { what: "DROP TABLE", lock: "ACCESS EXCLUSIVE", on: "on each table it drops", certain: true, blocks: BLOCKS_ALL });
  }
  return null;
}

function reindex(s: Shape): LockInfo | null {
  const r = /^\s*reindex\s*(\([^)]*\))?\s*(index|table|schema|database|system)\b/i.exec(s.m);
  if (!r) return null;
  const kind = r[2].toLowerCase();
  const options = r[1] ?? "";
  const after = s.m.slice(r[0].length, s.end);
  // REINDEX › Rebuilding Indexes Concurrently (PostgreSQL 12 and later; the
  // option list form from 14): SHARE UPDATE EXCLUSIVE, so neither reads nor
  // writes wait. System catalogs cannot be reindexed concurrently.
  if (/^\s+concurrently\b/i.test(after) || /\bconcurrently\b(?!\s*(?:false|off|0)\b)/i.test(options)) {
    return info(s, { what: "REINDEX CONCURRENTLY", lock: "SHARE UPDATE EXCLUSIVE", certain: true, blocks: BLOCKS_NONE, notes: [NO_TX_BLOCK] });
  }
  // REINDEX › Notes: "REINDEX locks out writes but not reads of the index's
  // parent table. It also takes an ACCESS EXCLUSIVE lock on the specific
  // index being processed, which will block reads that attempt to use that
  // index."
  return info(s, {
    what: "REINDEX",
    lock: "ACCESS EXCLUSIVE",
    on: kind === "index" ? "on the index, and SHARE on its table" : "on each index, and SHARE on each table",
    certain: true,
    blocks: "writes, and reads that use the index",
    advice:
      kind === "system"
        ? "System catalogs can't be reindexed concurrently."
        : "REINDEX … CONCURRENTLY builds a new copy beside the old one and swaps them, blocking neither reads nor writes. Outside a transaction block.",
    safer: kind === "system" ? null : insertAt(s, r[0].length, "CONCURRENTLY"),
  });
}

/* ------------------------------------------------------------ rewrites */

const REPACK = "pg_repack, an external extension, can rebuild a table without holding this lock for the whole rewrite. It is not part of PostgreSQL.";

function vacuumFull(s: Shape): LockInfo | null {
  // VACUUM, FULL: rewrites the table into a new file and "requires an ACCESS
  // EXCLUSIVE lock on each table while it is being processed". Plain VACUUM
  // takes SHARE UPDATE EXCLUSIVE and blocks neither reads nor writes.
  const plain = /^\s*vacuum\s+full\b/i.test(s.m);
  const opts = /^\s*vacuum\s*\(([^)]*)\)/i.exec(s.m)?.[1] ?? "";
  if (!plain && !/\bfull\b(?!\s*(?:false|off|0)\b)/i.test(opts)) return null;
  return info(s, {
    what: "VACUUM FULL",
    lock: "ACCESS EXCLUSIVE",
    certain: true,
    blocks: BLOCKS_ALL,
    notes: ["It rewrites the whole table and its indexes, and needs disk space for the new copy while it runs."],
    advice: REPACK,
  });
}

function cluster(s: Shape): LockInfo {
  // CLUSTER › Notes: "When a table is being clustered, an ACCESS EXCLUSIVE
  // lock is acquired on it." It rewrites the table in index order.
  return info(s, {
    what: "CLUSTER",
    lock: "ACCESS EXCLUSIVE",
    certain: true,
    blocks: BLOCKS_ALL,
    notes: ["It rewrites the whole table in index order, and needs disk space for the new copy while it runs."],
    advice: REPACK,
  });
}

/* ---------------------------------------------------------- ALTER TABLE */

type Action = {
  lock: string;
  certain: boolean;
  blocks: string;
  notes: string[];
  advice: string | null;
  /** The safer statements, when this is the statement's only action. */
  safer: ((head: string) => Draft[]) | null;
};

/**
 * ALTER TABLE › Description: "An ACCESS EXCLUSIVE lock is acquired unless
 * explicitly noted", and each subform notes its own. The actions are split at
 * top-level commas; with several, the strongest lock is the one reported and
 * no rewrite is offered.
 */
function alterTable(s: Shape): LockInfo | null {
  const h = new RegExp(String.raw`^\s*alter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?${NAME}(?:\s*\*)?`, "i").exec(s.m);
  if (!h) return null;
  const head = s.sql.slice(s.start, h[0].length);
  const actions = split(s, h[0].length).map((a) => action(s, a.from, a.to));
  if (actions.length === 0) return null;

  const top = actions.reduce((a, b) => ((RANK[b.lock] ?? 0) > (RANK[a.lock] ?? 0) ? b : a));
  const one = actions.length === 1 ? actions[0] : null;
  const drafts = one?.safer?.(head) ?? null;
  return info(s, {
    what: "ALTER TABLE",
    lock: top.lock,
    on: top.lock === "SHARE ROW EXCLUSIVE" ? "on the table and the table it references" : "on the table",
    certain: top.certain,
    blocks: top.blocks,
    notes: [...new Set(actions.flatMap((a) => a.notes))],
    advice: one ? one.advice : "Write one ALTER TABLE per change to see a safer form for each.",
    safer: drafts ? steps(s, drafts) : null,
  });
}

/** The actions of an ALTER TABLE after its head, split at top-level commas. */
function split(s: Shape, from: number): { from: number; to: number }[] {
  const out: { from: number; to: number }[] = [];
  let depth = 0;
  let at = from;
  const push = (to: number) => {
    const lead = /^\s*/.exec(s.m.slice(at, to))![0].length;
    if (at + lead < to) out.push({ from: at + lead, to: at + lead + s.m.slice(at + lead, to).trimEnd().length });
  };
  for (let i = from; i < s.end; i++) {
    const c = s.m[i];
    if (c === "(") depth++;
    else if (c === ")") depth--;
    else if (c === "," && depth === 0) {
      push(i);
      at = i + 1;
    }
  }
  push(s.end);
  return out;
}

function action(s: Shape, from: number, to: number): Action {
  const a = s.m.slice(from, to);
  const text = (re: RegExp) => {
    // `re` is `^(what comes before)(the identifier)…`: the second group's
    // span, read from the original text, is the identifier as typed.
    const m = re.exec(a);
    if (!m || m[2] === undefined) return null;
    const at = from + m[1].length;
    return s.sql.slice(at, at + m[2].length);
  };
  const generic: Action = { lock: "ACCESS EXCLUSIVE", certain: false, blocks: BLOCKS_ALL, notes: [], advice: null, safer: null };

  // ADD table_constraint [ NOT VALID ]: "Addition of a foreign key constraint
  // requires a SHARE ROW EXCLUSIVE lock on the referenced table, in addition
  // to the lock on the table on which the constraint is declared" — itself
  // SHARE ROW EXCLUSIVE for a foreign key; a CHECK takes ACCESS EXCLUSIVE.
  // Without NOT VALID, every existing row is checked under that lock. VALIDATE
  // CONSTRAINT takes SHARE UPDATE EXCLUSIVE (and ROW SHARE on the referenced
  // table): it blocks neither reads nor writes.
  const constraint = new RegExp(String.raw`^add\s+(?:constraint\s+${IDENT}\s+)?(foreign\s+key|check)\b`, "i").exec(a);
  if (constraint) {
    const fk = /^foreign/i.test(constraint[1]);
    const name = text(new RegExp(String.raw`^(add\s+constraint\s+)(${IDENT})`, "i"));
    const lock = fk ? "SHARE ROW EXCLUSIVE" : "ACCESS EXCLUSIVE";
    const blocks = fk ? "writes on both tables; reads go on" : BLOCKS_ALL;
    if (/\bnot\s+valid\b/i.test(a)) {
      return {
        lock,
        certain: true,
        blocks,
        notes: ["NOT VALID skips checking the existing rows, so the lock is brief. Run ALTER TABLE … VALIDATE CONSTRAINT afterwards."],
        advice: null,
        safer: null,
      };
    }
    return {
      lock,
      certain: true,
      blocks,
      notes: [fk ? "Every existing row is checked against the referenced table while the lock is held." : "Every existing row is checked while the lock is held."],
      advice:
        "Add it NOT VALID (a brief lock, no check of existing rows), then VALIDATE CONSTRAINT as a second statement, which blocks neither reads nor writes." +
        (name ? "" : " Name the constraint (ADD CONSTRAINT name …) to get the rewrite."),
      safer: name
        ? (head) => [
            { label: "add constraint NOT VALID", sql: `${body(s)} ${kw(s, "NOT VALID")}`, original: true },
            { label: "validate", sql: `${head} ${kw(s, "VALIDATE CONSTRAINT")} ${name}` },
          ]
        : null,
    };
  }

  // ADD … UNIQUE / PRIMARY KEY builds a unique index under ACCESS EXCLUSIVE,
  // unless USING INDEX adopts one already built.
  if (new RegExp(String.raw`^add\s+(?:constraint\s+${IDENT}\s+)?(?:unique|primary\s+key)\b`, "i").test(a)) {
    if (/\busing\s+index\b/i.test(a)) {
      return { ...generic, certain: true, notes: ["USING INDEX adopts an index already built, so the lock is brief."] };
    }
    return {
      ...generic,
      certain: true,
      notes: ["It builds a unique index while holding the lock."],
      advice: "Build the index first with CREATE UNIQUE INDEX CONCURRENTLY, then ADD CONSTRAINT … USING INDEX, which only holds the lock briefly.",
    };
  }

  // ALTER COLUMN … SET NOT NULL: "Ordinarily this is checked during the
  // ALTER TABLE by scanning the entire table; however, if a valid CHECK
  // constraint is found which proves no NULL can exist, then the table scan
  // is skipped" (PostgreSQL 12 and later).
  const notNull = new RegExp(String.raw`^(alter\s+(?:column\s+)?)(${IDENT})\s+set\s+not\s+null$`, "i");
  if (notNull.test(a)) {
    const col = text(notNull)!;
    const check = col.startsWith('"') ? `"${col.slice(1, -1)}_not_null"` : `${col}_not_null`;
    return {
      lock: "ACCESS EXCLUSIVE",
      certain: true,
      blocks: BLOCKS_ALL,
      notes: ["Every row is scanned for NULLs while the lock is held."],
      advice:
        "Add CHECK (column IS NOT NULL) NOT VALID, VALIDATE it (no blocking lock), then SET NOT NULL, which trusts the validated check instead of scanning (PostgreSQL 12 and later), and drop the check.",
      safer: (head) => [
        {
          label: "add check NOT VALID",
          sql: `${head} ${kw(s, "ADD CONSTRAINT")} ${check} ${kw(s, "CHECK")} (${col} ${kw(s, "IS NOT NULL")}) ${kw(s, "NOT VALID")}`,
        },
        { label: "validate", sql: `${head} ${kw(s, "VALIDATE CONSTRAINT")} ${check}` },
        { label: "set not null", sql: body(s), original: true },
        { label: "drop check", sql: `${head} ${kw(s, "DROP CONSTRAINT")} ${check}` },
      ],
    };
  }

  // ALTER COLUMN … TYPE: ALTER TABLE › Notes: "changing the type of an
  // existing column will require the entire table and its indexes to be
  // rewritten", except when the old type is binary coercible to the new one
  // and USING does not change the contents.
  if (new RegExp(String.raw`^alter\s+(?:column\s+)?${IDENT}\s+(?:set\s+data\s+)?type\b`, "i").test(a)) {
    return {
      lock: "ACCESS EXCLUSIVE",
      certain: true,
      blocks: BLOCKS_ALL,
      notes: [
        "It may rewrite the whole table and rebuild its indexes while holding the lock. A change that needs no conversion (varchar to text, a longer varchar) skips the rewrite.",
      ],
      advice: "To avoid a long lock: add a new column, backfill it in batches, then swap the names in one short transaction.",
      safer: null,
    };
  }

  // ADD COLUMN: ACCESS EXCLUSIVE (not noted otherwise). ALTER TABLE › Notes:
  // "When a column is added with ADD COLUMN and a non-volatile DEFAULT is
  // specified, the default is evaluated at the time of the statement and the
  // result stored in the table's metadata" (PostgreSQL 11 and later), while
  // "Adding a column with a volatile DEFAULT … will require the entire table
  // and its indexes to be rewritten." So do a stored generated column and an
  // identity column, whose values are computed for every row.
  const add = new RegExp(
    String.raw`^add\s+(?:column\s+)?(?:if\s+not\s+exists\s+)?(?!(?:constraint|primary|unique|foreign|check|exclude)\b)${IDENT}\s+([\s\S]*)$`,
    "i",
  ).exec(a);
  if (add) {
    const rewrite = addColumnRewrite(add[1]);
    const notes = {
      no: "No rewrite: a column with no default, or a constant one, is added without touching the rows (PostgreSQL 11 and later). The lock is brief.",
      yes: "It rewrites the whole table and its indexes while holding the lock: every existing row gets its own computed value.",
      maybe: "A rewrite is possible: whether this default is volatile can't be told from the text. A volatile default rewrites the whole table under the lock.",
    };
    return {
      lock: "ACCESS EXCLUSIVE",
      certain: true,
      blocks: BLOCKS_ALL,
      notes: [notes[rewrite]],
      advice:
        rewrite === "no"
          ? null
          : "Add the column without the default, then SET DEFAULT (it applies to new rows only), then backfill the existing rows in batches.",
      safer: null,
    };
  }

  return generic;
}

/** Does adding a column with this definition (masked, after the name) rewrite the table? */
function addColumnRewrite(def: string): "yes" | "no" | "maybe" {
  // A serial type is an integer with a nextval() default: volatile.
  if (/^\s*(?:small|big)?serial\d?\b/i.test(def)) return "yes";
  if (/\bgenerated\s+(?:always|by\s+default)\s+as\s+identity\b/i.test(def)) return "yes";
  if (/\bgenerated\s+always\s+as\s*\(/i.test(def)) return "yes";
  const d = /\bdefault\b/i.exec(def);
  if (!d) return "no";
  const rest = def.slice(d.index + d[0].length).trim();
  if (/^null\b/i.test(rest)) return "no";
  const expr = rest
    .split(/\b(?:not\s+null|null|check|references|unique|primary\s+key|constraint|collate)\b/i)[0]
    .trim()
    .toLowerCase();
  // Volatile in pg_proc: a fresh value per row.
  if (/\b(?:random|gen_random_uuid|uuid_generate_v[14]|uuidv4|uuidv7|clock_timestamp|timeofday|nextval)\s*\(/.test(expr)) return "yes";
  // A cast is stripped first: `'x'::text`, `0::bigint`, `now()::date`.
  const bare = expr.replace(/\s*::\s*[a-z_][a-z0-9_ ]*(?:\([0-9, ]*\))?(?:\[\])*\s*$/, "").trim();
  // A literal (masked: quotes around blanks), a number, a boolean or NULL.
  if (/^(?:'[^']*'|[-+]?\d+(?:\.\d+)?|true|false|null)$/.test(bare)) return "no";
  // Stable, not volatile: evaluated once, at the ALTER.
  if (/^(?:now\s*\(\s*\)|current_timestamp|current_date|current_time|localtimestamp|localtime|transaction_timestamp\s*\(\s*\)|statement_timestamp\s*\(\s*\)|current_user|session_user|current_role)$/.test(bare)) {
    return "no";
  }
  return "maybe";
}
