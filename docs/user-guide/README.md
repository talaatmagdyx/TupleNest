# User guide

Screenshots are from the app, taken on the demo data described in
[docs/site/shots](../site/shots/).

## Editor

- **Autocomplete** knows your schema: tables after `FROM`, in-scope columns,
  and `alias.` columns.
- **Editing:** format (<kbd>⇧⌘F</kbd>), find and replace, comment toggling,
  and multiple tabs.
- **Tab names:** double-click a tab, right-click it and choose *Rename*, or
  press <kbd>F2</kbd> in the tab bar or the editor, to rename it in place.
  <kbd>Enter</kbd> or clicking away saves, <kbd>Esc</kbd> cancels. `.sql` is
  added if you leave it off. A name can't be empty, can't contain `/`, `\` or
  control characters, and is at most 120 characters. Names come back with
  the tab after a restart (below).
- **Tabs reopen after a restart:** the tabs you had open come back in order,
  with their names, their text (unsaved text too), which had unsaved changes,
  and the tab you were on. Only text and names: results, connections (you
  connect again yourself), open transactions and Explain state are not kept.
  - The tabs are written to the app's local store a second after you stop
    typing and when the window closes. Up to 50 tabs and 5 MB are kept; past
    that the newest are kept and the app says so.
  - The text is kept exactly as typed, not redacted, so anything you typed
    into a tab — a password in an `ALTER ROLE`, say — stays on this computer
    until you close the tab. See [PRIVACY.md](../../PRIVACY.md).
  - Settings › General › *Reopen tabs after a restart* (on by default) turns
    it off; turning it off deletes the kept tabs.
  - If what was kept can't be read, it is ignored and the app opens with a
    fresh tab.
- **.sql files:** <kbd>⌘S</kbd> saves the tab to a file. The first time it
  asks where, suggesting the tab's name; after that it saves to the same file
  without asking, and the tab takes the file's name. <kbd>⇧⌘S</kbd> (*Save
  As…*) always asks. <kbd>⇧⌘O</kbd> (*Open SQL file…* in the palette) opens a
  `.sql` or `.txt` file into a new tab linked to it, so <kbd>⌘S</kbd> saves
  back; opening a file that is already open switches to its tab. Dropping a
  `.sql` file on the window opens it the same way.
  - A dot on the tab means its text differs from the file. Closing such a
    tab, or a tab with typed text that was never saved, asks first, and so
    does quitting with unsaved files.
  - Files are read and written by the app's core, not the window: the window
    never sees or chooses a path. A save replaces the file in one step (a
    temporary file beside it, then a rename), keeps its permissions, and
    refuses a file that is a symbolic link. Files are limited to 10 MB, and a
    file that is not UTF-8 is refused with a message.
  - The link between a tab and its file lasts for the session; file paths
    are never stored. After a restart the tab comes back with its name and
    text, its tooltip says it was saved to a file, and its first
    <kbd>⌘S</kbd> asks where to save, suggesting that name.
- **Parameters:** `$1…$n` are bound as real parameters, never pasted into
  the text.
- **Run and cancel:** <kbd>⌘↵</kbd> (<kbd>Ctrl</kbd>+<kbd>Enter</kbd> on
  Windows and Linux) runs **the statement under the cursor**, or **the
  selected text** if there is a selection. An editor holding one statement
  sends its whole text, as it always has. The statement that ran is
  highlighted for a moment. Cancel stops the statement on the server, not
  just in the window.
- **Statement timeouts:** every query has a time limit. Each connection
  (each database) can have its own, in the connection form's **Query
  timeout**. Settings › General › Running queries sets a **default per
  environment** (`prod`, `staging`, `test`, `dev`, and connections with no
  tag) for connections that have none of their own. An environment left
  empty uses the built-in default: 60 s on `prod` and `staging`, 5 minutes
  elsewhere.
  - Which applies: the connection's own timeout, if it has one; else the
    default for its environment; else the built-in one. On PostgreSQL it is
    set on the session when you connect (`SET statement_timeout`), so the
    server cancels a statement that runs longer and a changed default
    applies from the next connect. AI tools connected over MCP get the same
    limit.
  - **Run ▾ › Run without timeout** (or the palette) runs one statement with
    no limit. It is still a Run: the guard asks first. The app sets the
    session's timeout to 0 for that statement and puts it back after it; if
    the statement fails inside a transaction, the transaction's `ROLLBACK`
    puts it back. PostgreSQL only.
  - A statement that runs into the limit fails with "Statement timed out",
    saying which limit it was (the connection's, or the environment
    default's) and how long, and pointing at Run without timeout.
  - SQLite connections get the same limit, enforced by the app's own timer.
    There is no Run without timeout on SQLite: raise the connection's
    Query timeout instead.
  - Statements are split at the `;` that ends them, never at one inside a
    string (`'…'`, `E'…'`), a dollar-quoted body (`$$ … $$`, `$tag$ … $tag$`),
    a quoted name (`"…"`, and SQLite's `[…]` and `` `…` ``) or a comment
    (`--`, and nested `/* … */`). A SQLite `CREATE TRIGGER … BEGIN … END`,
    a PostgreSQL `CREATE FUNCTION … BEGIN ATOMIC … END` and a `CREATE RULE …
    DO (…; …)` stay whole. A cursor in blank space or a trailing comment
    takes the statement before it; a cursor just after a `;` on the same line
    takes the statement that `;` ended.
  - A selection holding several statements does not run with <kbd>⌘↵</kbd>;
    the app points you at Run script.
- **Run script:** <kbd>⇧⌘↵</kbd> (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Enter</kbd>),
  the *Run script* button or the palette runs every statement in the editor
  (or in the selection) in order, **one statement per call**: the text is
  split in the app, and several statements are never sent to the server as
  one.
  - It **stops at the first error**. Cancel stops the running statement and
    every one after it.
  - Each statement is treated exactly as if you ran it by itself: the guard
    asks about a guarded one, and the script waits for the answer (*Don't run
    it* stops the script, *Run anyway* carries on); `$1…$n` ask for values;
    the audit log and history get one row per statement. `BEGIN`, `COMMIT`
    and `ROLLBACK` in a script behave as if typed one by one, including the
    rule that only the tab that began a transaction can end it.
  - The status line shows progress ("Running statement 3 of 7…") and then
    the outcome. The grid shows the last result that had rows; the
    **Messages** tab lists every statement with its rows or rows affected,
    its time, or its error.
- **Transactions:** *Begin transaction* opens one owned by that tab. Another
  tab can't commit it, and closing a tab mid-transaction asks first.
- **Dry run:** for one `INSERT`, `UPDATE`, `DELETE` or `MERGE`, *Dry run*
  (next to Run) runs the statement and rolls it back. The result is labelled
  "Dry run, rolled back: N rows would change", with the rows it touched:
  new values for an `UPDATE`, the rows that would go for a `DELETE`, the new
  rows for an `INSERT`. `RETURNING *` is added unless the statement has its
  own `RETURNING`, which is left alone. Only the first 100 rows come back
  from the server, but the count is of every row: on PostgreSQL the
  statement runs in full inside a CTE that counts its rows, so an `UPDATE` of
  millions of rows doesn't send them all over the network. (A statement with
  its own `WITH`, or a `MERGE` before PostgreSQL 17, runs as written and its
  rows are counted as they arrive.) The count is the statement's own rows:
  rows changed by triggers or `ON DELETE CASCADE` aren't in it. *Run for
  real* then runs your original statement through the normal Run path, guard
  included, and may change a different number of rows if the data changes
  in between.
  - It begins a transaction and rolls it back. If one is already open, it
    sets a savepoint in it and rolls back to that, so your earlier work in the
    transaction stays; a transaction owned by another tab is refused. The
    rollback happens on error and on cancel too, inside the app's core, so
    reloading the window can't leave it open. If the rollback fails twice on
    a connection that is still open, the app says so, shows the transaction
    as open, and refuses everything on that connection, Commit included,
    until a Rollback succeeds or you disconnect.
  - **It is a real execution.** It takes the same locks and fires triggers,
    sequences advance, and anything done outside the transaction (`dblink`,
    writes by functions over other connections, external calls, session
    advisory locks) is not undone. `NOTIFY` is sent only at commit, so a dry
    run sends none.
  - **It checks what COMMIT would.** Deferred constraints are checked before
    the rollback, so a statement that would fail at COMMIT fails the dry run.
    On SQLite the same is done with its count of pending deferred
    foreign-key violations; inside a transaction that already has some, it
    can't tell the statement's own apart and doesn't check. It waits at most
    5 s for a lock held by someone else, and the connection's statement
    timeout applies.
  - On production a dry run asks first, with one click, because it really
    executes. On production and staging the guard asks first, as for Run, and the audit
    log records the statement before it runs, marked `-- tuplenest:dry-run`.
    History marks it too.
  - Not offered on read-only connections. Several statements, `TRUNCATE` and
    DDL are refused. `MERGE` returns rows from PostgreSQL 17; before that the
    dry run shows the count only. SQLite needs 3.35 for `RETURNING` (the
    bundled SQLite is newer). SQLite rolls back a whole open transaction when
    a write in it is cancelled; if that happens during a dry run, the app
    tells you.

## Guard and locks

- **The guard** asks before a destructive statement runs. On `prod` and
  `staging` it asks about schema changes (`CREATE`, `ALTER`, `DROP`,
  `TRUNCATE`, `REINDEX`, `VACUUM`, `CLUSTER`), `GRANT` and `REVOKE`, an
  `UPDATE` or `DELETE` without a real `WHERE`, `MERGE`, `DO`, `CALL` and
  `COPY … FROM`. For `DROP`,
  `TRUNCATE` and every-row writes there you type the object's name back.
  Elsewhere it asks only about those worst cases, and one click answers.
- **In a script** the guard asks about each guarded statement when the
  script reaches it, with the statements before it already run. *Don't run
  it* (or <kbd>Esc</kbd>) stops the script there; *Run anyway* runs that
  statement and carries on.
- **Heavy queries** (PostgreSQL, `prod` only): before a `SELECT` (or
  `WITH`, `VALUES`, `TABLE`) or an `INSERT`, `UPDATE`, `DELETE` or `MERGE`
  runs, the app asks the planner with a plain `EXPLAIN (FORMAT JSON)` —
  never `ANALYZE`, so nothing runs — and, if one sequential scan in the plan
  is estimated to read more than **10,000,000 rows**, asks you to confirm,
  naming the estimate and the table. Settings › General › Running queries
  changes the number or turns the warning off.
  - The measure is the largest sequential scan's estimated rows (a parallel
    scan counts every worker). It is the planner's estimate of a table read
    end to end, and names a table you can do something about. It is an
    estimate: a scan that filters a huge table down to a few rows, or the
    inner side of a nested loop that runs many times, reads more than it
    says.
  - DDL is not checked: the guard and the lock notes cover it. Nor are dev,
    staging or SQLite connections.
  - **Not checked inside an open transaction** — one from *Begin
    transaction*, a typed `BEGIN`, or a script's own `BEGIN`; the server is
    asked, and if it can't say, the check is skipped. A failed `EXPLAIN`
    there would abort the whole transaction.
  - If the `EXPLAIN` itself fails, the statement runs as normal, without a
    warning: the check never blocks a run.
  - The `EXPLAIN` goes through the normal statement path, so on production
    it is in the audit log and in history like any statement. In a script
    the check runs for each statement; *Don't run it* stops the script.
- **Locks** (PostgreSQL, `prod` and `staging`): for a schema change the
  dialog also says which lock the statement takes, what that lock blocks, and
  a safer way to write it. It is read from the SQL text alone; when the text
  can't settle it, it says "may take".

  | Statement | Lock | Safer form |
  |---|---|---|
  | `CREATE INDEX` | SHARE: blocks writes | `CREATE INDEX CONCURRENTLY` |
  | `DROP INDEX` | ACCESS EXCLUSIVE on the table | `DROP INDEX CONCURRENTLY` (one index, no `CASCADE`) |
  | `REINDEX` | ACCESS EXCLUSIVE on the index, SHARE on the table | `REINDEX … CONCURRENTLY` |
  | `ADD CONSTRAINT … FOREIGN KEY` | SHARE ROW EXCLUSIVE on both tables, and a check of every row | Add it `NOT VALID`, then `VALIDATE CONSTRAINT` |
  | `ADD CONSTRAINT … CHECK` | ACCESS EXCLUSIVE, and a check of every row | Add it `NOT VALID`, then `VALIDATE CONSTRAINT` |
  | `ALTER COLUMN … SET NOT NULL` | ACCESS EXCLUSIVE, and a scan | `CHECK (col IS NOT NULL) NOT VALID`, `VALIDATE`, `SET NOT NULL`, drop the check |
  | `ALTER COLUMN … TYPE` | ACCESS EXCLUSIVE, often a rewrite | Explained (new column, backfill, swap); no rewrite |
  | `ADD COLUMN … DEFAULT` | ACCESS EXCLUSIVE; a rewrite only for a volatile default | Explained; no rewrite |
  | `VACUUM FULL`, `CLUSTER` | ACCESS EXCLUSIVE, a rewrite | `pg_repack` is named, as an external tool |
  | `TRUNCATE`, `DROP TABLE` | ACCESS EXCLUSIVE | |

  **Use the safer form** runs nothing. A one-statement form (adding
  `CONCURRENTLY`) replaces the statement in the editor. The editor sends one
  statement per Run, so a form of several statements opens **one new query
  tab per step**, in order, named like `step 1 of 2 · add constraint NOT
  VALID.sql`, with the first in front and your original tab left as it was.
  Run the tabs in order; each goes through Run and the guard by itself.

  For any ACCESS EXCLUSIVE lock, **Add lock_timeout** opens three such tabs:
  `SET lock_timeout = '5s';`, your statement, then `RESET lock_timeout;`.
  One session serves every tab, so the SET applies to step 2, which then
  gives up after 5 seconds instead of queueing behind a long transaction
  with every other query on the table queued behind it. The RESET puts the
  session back.

## Results

![A query on a production connection with value bars in the results grid](../site/shots/screen-query-3.jpg)

- **The grid** is streamed, virtualized and keyboard-navigable. Numeric
  columns get value bars.
- **Statements without rows:** DDL and utility statements say what they
  did, as PostgreSQL's command tag names it: "✓ CREATE INDEX completed in
  168 ms", "✓ ALTER TABLE completed", "✓ VACUUM completed", in the status
  line, the result panel and a script's Messages. `CREATE`, `ALTER` and
  `DROP` are named with their object (`CREATE UNIQUE INDEX` is `CREATE
  INDEX`, `CREATE OR REPLACE VIEW` is `CREATE VIEW`, `DROP MATERIALIZED
  VIEW` keeps all three words). `INSERT`, `UPDATE`, `DELETE`, `MERGE` and
  `COPY` still say "N rows affected".
- **Row limit:** a result keeps up to 20,000 rows. A plain read stops at that
  limit rather than reading the rest, and says so ("20,000+ rows (stopped at
  the limit)").
- **Quick filter:** type in the box above the grid to keep only the rows with
  a cell containing the text, in any column, ignoring case. It runs over every
  loaded row (the backend's copy, not just the rows on screen) and says how
  many match: "12 of 1,204 rows match". It compares the text the grid shows,
  so a NULL matches `null`. <kbd>Esc</kbd> in the box clears it. On a result
  cut at the row limit it filters the loaded rows only, and says so.
- **Sort:** click a column header (or focus it and press <kbd>↵</kbd>) to sort
  by it: ascending, then descending, then back to the server's order. The
  sort is of the loaded rows, not a new query; when the result was cut at the
  row limit the bar above the grid says "Sorted the 20,000 loaded rows, not
  the server's full result". Add `ORDER BY` to the query to sort all of it.
- **Pin columns:** right-click a column header (or focus it and press
  <kbd>⇧</kbd><kbd>F10</kbd>) › *Pin* to keep it at the left while you scroll
  sideways; *Unpin* the same way. Pinned columns come first, in the order you
  pinned them, and the arrow keys follow that order.
- **Copy rows:** select rows with a click, then <kbd>⇧</kbd>-click or
  <kbd>⇧</kbd><kbd>↑</kbd>/<kbd>↓</kbd> to extend; right-click the selection
  (or <kbd>⇧</kbd><kbd>F10</kbd>) and pick *Copy as CSV*, *Copy as Markdown*
  or *Copy as INSERT statements*. Rows are copied in the grid's order, with
  its filter, straight from the backend, so a selection longer than the
  screen is copied whole, up to 10,000 rows (the toast says when it stopped
  there). CSV follows the *spreadsheet-safe* export setting. INSERT
  statements name the result's table when it is one table's rows (the same
  check row editing makes); otherwise they say `"table_name"`, and you can
  type another name in the menu before copying. Identifiers are double-quoted;
  text is single-quoted with `'` doubled; numbers and numeric columns' values
  are unquoted; NULL is `NULL`; booleans are `TRUE`/`FALSE` in PostgreSQL and
  `1`/`0` in SQLite; `bytea` is `'\x…'::bytea` and SQLite BLOBs `X'…'`.
- **Row editing:** a single-table result that includes the full primary key
  (or SQLite `rowid`) can be edited. You review the exact `UPDATE` statements
  before anything is sent.
- **Charts and export:** draw a result as a chart from the **Chart** tab, or
  export it to CSV, JSON or Markdown.

![The same result as a chart](../site/shots/screen-query-4-chart.jpg)

## Explain

![The Explain view](../site/shots/screen-explain.jpg)

- **Plan view:** highlights the node that costs the time.
- **Index suggestions:** for a sequential scan with a filter, it offers
  candidate `CREATE INDEX` statements to copy. It never runs them.
- **Pasted plans:** you can paste a plan (psql text or JSON) and have it
  analysed without a connection. Nothing is uploaded unless you press *Ask
  the assistant about this plan*.
- **Ask the assistant about this plan:** in the Explain view, under a pasted
  plan, and above a result that is a typed `EXPLAIN` (or SQLite's `EXPLAIN
  QUERY PLAN`). It sends that plan and the query to the assistant for a
  review: the slowest node, wrong row estimates, buffers, missing indexes,
  what to change. The plan can include constants from its conditions. It is
  sent only when you press the button, and never result rows.
- **Compare two plans:** *Compare with…* in the Explain view puts the plan on
  screen next to another one, to see what an index or a rewrite changed. The
  other side is one of the last 10 plans you ran or analysed this session, or
  a plan you paste (text or JSON). The older plan is *before*; ⇄ swaps them.
  - **Headline:** execution time, planning time, shared buffers hit and read,
    and the top node's rows, each as a difference and a ratio ("3.4×
    faster"). Only numbers both plans have are shown. If either plan ran
    without ANALYZE, estimated cost and rows are compared instead, and
    marked as estimates.
  - **Side by side:** the two trees, one row per pair of nodes. Nodes are
    paired by place in the tree and by node type plus relation or index. A
    row is *replaced* when a different node does the step (a Seq Scan that
    became an Index Scan), *moved* when the same node sits elsewhere (a
    reordered join), or *only before* / *only after*. Where two siblings
    look the same, the pairing is a guess and is marked *ambiguous*.
  - **Per node:** each row's change button opens its actual time (inclusive,
    per loop, as PostgreSQL reports it), self time (exclusive), rows, loops,
    buffers and cost. The biggest improvement and the biggest regression, by
    self time, are named at the top.
  - Plans for different SQL are still compared (a rewrite is a fair
    comparison), with a note saying so. A pasted plan has no SQL to check.
  - The kept plans live in memory only and are gone when the app quits.
    Comparing runs nothing and sends nothing. YAML and XML plans are not
    kept, and SQLite's `EXPLAIN QUERY PLAN` is not compared: it has no
    timings or costs, only a tree.

## Schema

![The schema explorer](../site/shots/screen-explorer.jpg)

- **Explorer:** schemas, tables, columns, indexes and constraints, loaded as
  you expand them.
- **Object search:** <kbd>⌘P</kbd> searches every object.
- **ER diagram:** built from the real foreign keys.
- **Schema diff:** compares two databases and generates an `ALTER` script.
  Destructive lines are commented out, and the script is never run.
- **Data dictionary:** **Export data dictionary…** in the command palette,
  or right-click a schema (or the Explorer header, for the whole database).
  It writes the connected database's structure as a document to read or
  share. Structure only: no rows are read.
  - **Scope:** the whole database or one schema, with or without views.
  - **Format:** Markdown (`.md`), or one self-contained HTML file with its
    styles inline and no scripts or external resources.
  - **Contents:** a table of contents, then each schema and, for each table
    and view, its kind and comment; its columns (name, type, nullable,
    default, comment); its primary key, unique constraints, foreign keys
    (linked to the table they reference, when that table is in the
    document), check constraints and indexes; and the estimated row count
    and size. PostgreSQL's row count is the planner's estimate
    (`reltuples`) and its size is `pg_total_relation_size`. A partitioned
    table shows the sum over its partitions; partitions are not listed on
    their own. SQLite has no sizes, has a row estimate only if `ANALYZE` has
    been run, and has no comments.
  - **Large databases:** it is built page by page with a progress bar and
    **Cancel export**, which removes the partial file. One document holds at
    most 5,000 tables and views and 64 MB; what is left out is counted at the
    top or the end of the document. Export one schema at a time to see the
    rest.
  - The file is chosen in the system save panel, as for every export.

## Pages

| Page | What it does |
|---|---|
| **Dashboards** | Saved queries that only read, pinned as bar, line or single-number charts. They re-run when the page opens and, if you choose, every 1, 5 or 15 minutes. Each run keeps at most 1,000 rows |
| **SQL notebooks** | Text, SQL and chart cells in one document. A SQL cell runs only when you press its Run, through the guard and the audit log, and keeps its last 200 rows. Exports to Markdown |
| **History** | Search and filters (this connection, writes, failed, today), showing who sent each statement: you, or an MCP client. On `prod` the SQL text is not stored |
| **Saved queries and snippets** | Saved queries as tagged cards; reusable snippets in the editor |
| **Backup and restore** (PostgreSQL) | Runs your own `pg_dump` (custom format) and `pg_restore` without a shell. The password goes in a private temporary pgpass file. Restoring into `prod` or `staging` asks you to type the database name |
| **Users and roles** (PostgreSQL) | Each role's table privileges, with a warning when a role that looks read-only can write. The matching `GRANT`/`REVOKE` is text to copy; nothing is changed |
| **Server monitor** (PostgreSQL) | Backends, cache hit ratio, blocked locks, and sessions you can cancel or terminate. Terminate asks first, and on `prod` you type the process ID |
| **Audit log** | On `prod` and `staging`, each statement's SQL (with secret values removed), written before it runs |

![Dashboard](../site/shots/screen-dashboard.jpg)

![History on a production connection](../site/shots/screen-history.jpg)

## SQLite

![A SQLite file](../site/shots/screen-sqlite.jpg)

A SQLite profile is a file path. Read-only is enforced by SQLite itself: the
file is opened read-only, and `PRAGMA query_only` is set before every
statement. The same guard, audit log and history rules apply as for
PostgreSQL.

## Assistant

<kbd>⌘J</kbd> opens the assistant. You can ask it about the query or your
tables, have it **explain** a query, **write SQL** from a plain request, or
**fix** a failed statement (shown as a diff). Wherever a plan is on screen,
*Ask the assistant about this plan* sends that plan for a review
([Explain](#explain)). On any finished run — rows, no rows, a write or an
error — *Ask the assistant about this result* sends the SQL and the
result's shape: column names and types, the row count, whether it stopped
at the row limit, the timing and rows affected. Never a value from the
grid. Open
*What will be sent* under the message box to read the exact request your
next Send would make, as the chosen provider would get it. It is built on
this computer and sends nothing. Set it up in
**Settings › Assistant**:

- **Rules by environment**, at the top. For each environment tag (`prod`,
  `staging`, `test`, `dev`, and no tag), choose **Any provider** (the
  default everywhere), **Local models only** (Ollama on this computer: no
  Ollama cloud model, no Ollama on another computer, no Anthropic key, no
  Claude Code) or **Off** (nothing is sent). The rule follows the
  environment you are connected to, as the Rust core knows it from the saved
  connection, and a request it does not allow is refused with a message
  naming the rule. While a rule applies, the panel says so in one line and
  the Model menu marks the models it does not allow as unavailable.
- **Anthropic, with your own API key.** The key is stored in the OS keychain
  and deleted when you remove the provider.
- **Ollama.** `http://localhost:11434` by default.
  - A server on another computer needs *Allow a server on another computer*.
  - Ollama *cloud* models run on ollama.com. They are labelled as leaving this
    computer, are never the default, and are refused until you turn on
    *Allow Ollama cloud models*.
- **Claude via your Claude Code.** Off by default. If you already have
  [Claude Code](https://code.claude.com/docs/en/setup) installed and signed in,
  turn this on and the assistant runs Claude Code on this computer to answer,
  using your existing sign-in. No API key is needed and TupleNest never signs
  in for you: if Claude Code is not signed in, run `claude` in a terminal and
  use `/login`, then press *Test*. Settings shows which `claude` it found and
  its version; set the full path if yours is somewhere unusual. Usage counts
  against your own Claude plan. Each question is a new, unsaved session with
  no tools, so it can only answer, never act. Your Claude Code settings file is
  not loaded, so a sign-in set up there (an `apiKeyHelper`, or Bedrock or
  Vertex in its `env` block) does not apply; `/login`, or the same values as
  environment variables, does.

**What the assistant may receive** (Settings › Assistant) lists what is
always sent — your question, the SQL, error messages, and table and column
names and types — and has a switch for each of the rest:

| Switch | Default | What it allows |
|---|---|---|
| **Keys, indexes and table sizes** | Off | Primary and foreign keys, unique constraints, `CREATE INDEX` definitions, row estimates and table sizes, for the tables the explorer has loaded. A partial index's definition can contain a constant from its `WHERE` |
| **Query plans** (when you press *Ask about this plan*) | On | The plan you press the button on. Off hides the button everywhere |
| **Result shape: columns, row count, timing** (when you press *Ask about this result*) | On | The result's column names and types, row count, timing and rows affected. Never a value. Off hides the button |

The switches are enforced by the Rust core: a plan or result shape is
refused when its switch is off, and the extra schema details are never added
with theirs off, whatever the window asks for. *What will be sent* is local
and has no switch.

With a very small Ollama model selected (under 3B parameters, from the size
Ollama lists or a tag such as `:0.5b` or `:1.5b`), *Ask about this plan* or
*Explain* on a long query shows a note that a larger model, or Claude, reads
plans much better. It is advice only and blocks nothing.

What is sent and never sent is listed in
[PRIVACY.md](../../PRIVACY.md#the-assistant). Requests are made by the Rust
core, so the window never holds your key or talks to Claude Code itself. A suggestion reaches the editor only
when you press *Insert into editor* or *Apply the fix*. It runs only when you
press Run, through the same checks as anything you type.

![The assistant](../site/shots/screen-assist-2.jpg)

## Sharing a workspace

**Settings › Sharing** lets a team start from the same connections, saved
queries and notebooks. Nothing is synced over the network: you get files, and
you share them however you like (a shared drive, a Git repository, email).

### Connection profiles

*Export profiles…* writes the profiles you tick to a JSON file you choose in
the save panel. For each profile it holds the name, engine, environment tag,
colour, read-only flag, host, port, database, username, TLS mode and CA file
path, SSH settings (host, user, port, key file path and pinned host key
fingerprint), statement timeout and options. **It never holds a password, a
keychain reference, an SSH key passphrase, the assistant key or an app id.**
The file is built from that list of fields only, so nothing else can end up
in it.

```json
{
  "tuplenest": "profiles",
  "version": 1,
  "profiles": [
    { "name": "Sales prod", "engine": "postgres", "environment": "prod",
      "host": "db.internal", "port": 5432, "database": "sales",
      "username": "analyst", "tlsMode": "verify-full", "readOnly": true,
      "ssh": null, "statementTimeoutMs": 30000, "…": "…" }
  ]
}
```

*Import profiles…* opens the file and shows a preview first:

| Row | What happens |
|---|---|
| **New** | Imported as it is |
| **Same name as a saved one** | *Keep both* (the new one gets ` (imported)` after its name) or *Skip*. Nothing you have is replaced |
| **Cannot be imported** | Shown with the reason. A field the connection form would refuse (an unknown engine or environment, a bad TLS mode, port 0, `verify-ca` without a CA file, …) is never imported |

Imported profiles get new ids and **no password**. A `prod` or `staging` tag,
and the read-only flag, come across as they were. The first time you connect
to an imported profile, the connection editor opens and asks for its
password; *Save & Connect* stores it in your keychain, and from then on it
connects like any other profile. A file of another version, a file over 1 MB,
or a field TupleNest does not know (a `secretRef`, say) is refused as a
whole. Importing never runs anything.

### Saved queries and notebooks in a folder

Turn on *Keep saved queries and notebooks in a folder* and choose the folder.
It is off until you do. From then on, each time you save:

- a saved query is written to `<folder>/queries/<name>.sql`, with a small
  header (`-- tuplenest:query v1`, then `-- title:` and `-- tags:` lines)
  before its SQL;
- a notebook is written to `<folder>/notebooks/<name>.md`: a title, its text
  cells as written, its SQL cells in ` ```sql ` fences, and a one-line marker
  for each chart, with the connection's name in a comment at the top.
  **A SQL cell's stored result rows are never written** to these files, nor
  its errors: only text and SQL.

Turning it on writes everything you have once. The rules for the files:

- **One way**, app to folder. Editing a file does not change the app; use
  *Import from folder* for that.
- **Only the app's own files are rewritten.** A file is replaced only if this
  app wrote it for that item (it keeps a list in its own settings, not in the
  folder) and it still starts with the app's header. Anything else at that
  name is left alone, and the item is written to `<name>-2.sql` instead.
- **Nothing is ever deleted.** Deleting a saved query or a notebook leaves
  its file. Renaming one moves the app's own file to the new name.
- File names are made from the title: letters, digits and `-`. Links are not
  followed: a `queries` or `notebooks` that is a link to somewhere else is
  refused, and so is a file that is a link. Files over 512 KB are not written.

*Import from folder…* reads the `.sql` files in `queries/` and the `.md` files
in `notebooks/` of any folder (a teammate's, say), shows a preview, and adds
the ones you choose as **new** saved queries and notebooks. A name you already
have keeps both, with ` (imported)` after the new one, or is skipped. A file
without the app's header is read too: its name becomes the title. A
notebook's connection is matched by name to one of your profiles, if you have
one with that name. Links, files over 512 KB and files that are not UTF-8 are
listed and not read.

## Settings

Open Settings with the gear in the title bar or the activity rail.
**General** holds the theme, results and privacy notes, and
**Notifications**:

- **Notify when a long query finishes** (on by default): when a query or
  script takes at least the threshold and ends while TupleNest is in the
  background, the system shows a notification such as "Query finished in
  42 s: 1,204 rows", "Query failed after 15 s" or "Query cancelled after
  15 s". It never shows the SQL, a value or the error text. Clicking it brings
  the TupleNest window back.
- **Long means at least** *N* seconds: 10 by default, from 1 to 3,600.
- The first time a notification is due, the system may ask whether TupleNest
  may show notifications. If it says no, TupleNest does not ask again: the
  setting reads *Blocked*, with how to allow it and a *Check again* button.

The other sections are **Assistant**, **MCP server**, **Sharing**,
**Shortcuts** and **About**, described in their own parts of this guide.

## Themes

![The light theme](../site/shots/screen-light.jpg)

Light and dark themes switch with <kbd>⇧⌘L</kbd>. A test checks the theme
colour pairs against WCAG AA contrast.

## Keyboard shortcuts

<kbd>⌘</kbd> is <kbd>Ctrl</kbd> on Windows and Linux. Press <kbd>?</kbd> in the
app for the full list.

| Keys | Action | Keys | Action |
|---|---|---|---|
| <kbd>⌘</kbd> <kbd>↵</kbd> | Run the statement at the cursor, or the selection | <kbd>⌘</kbd> <kbd>K</kbd> | Command palette |
| <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>↵</kbd> | Run every statement as a script | | |
| <kbd>⌘</kbd> <kbd>T</kbd> | New query tab | <kbd>⌘</kbd> <kbd>P</kbd> | Search database objects |
| <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>F</kbd> | Format SQL | <kbd>⌘</kbd> <kbd>O</kbd> | Open connection |
| <kbd>⌘</kbd> <kbd>F</kbd> | Find and replace (editor) | <kbd>⌘</kbd> <kbd>B</kbd> | Show or hide the sidebar |
| <kbd>⌘</kbd> <kbd>/</kbd> | Comment lines (editor) | <kbd>⌘</kbd> <kbd>J</kbd> | Show or hide the assistant |
| <kbd>⌘</kbd> <kbd>C</kbd> | Copy the selected cell | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>L</kbd> | Switch light / dark |
| <kbd>⌘</kbd> <kbd>S</kbd> | Save the tab to a .sql file | <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>S</kbd> | Save As a new .sql file |
| <kbd>⇧</kbd> <kbd>⌘</kbd> <kbd>O</kbd> | Open a .sql file | <kbd>F2</kbd> | Rename the tab (tab bar or editor) |
| <kbd>Esc</kbd> | Close overlay or page, else cancel the query | <kbd>?</kbd> | Shortcut cheatsheet |
