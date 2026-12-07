# Changelog

Notable changes to TupleNest. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.2.4] — release candidate, not yet published

Moves safety checks into the app's core, binds transactions and admin
actions to where they were started, and makes partial results say so.

### Security

- **serde_json 1.0.157** ([RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650), [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649)). A small, specially built JSON value could crash TupleNest: a json/jsonb value in a database when you filtered, copied or exported its rows, a message from an MCP client, or a shared profiles file. TupleNest never builds the other advisory's affected `RawValue` from a parsed map; it is updated anyway.

### Changed

- **Confirmations are enforced by the app's core.** A write on prod or staging that needs your OK is refused unless the window asked you first and you said yes; the approval is single-use and expires after two minutes.
- **A transaction belongs to the tab that opened it.** Commit and Rollback from another tab, a notebook or a dashboard are refused, and the prompts on disconnect name the tab that holds it.
- **Cancel and Terminate in the session monitor** act only on the session you picked (checked by its PID and start time), ask you to type the PID to terminate on prod and staging, and are written to the audit log before they run.
- **MCP `list_connections` no longer gives the host, port or full file path**, only the database or file name. `run_query` adds `cellsTruncated`, the number of values returned as a cut preview.
- **Changing a connected profile's environment takes effect at once**, without reconnecting.
- **Cancel and Terminate wait for an open transaction to end** on that connection.

- **A dry run on production asks first**, with one click, because it really executes: it takes locks, fires triggers, advances sequences, and calls out of the database aren't undone. The result now also says that trigger and cascade changes aren't in the count, and that Run for real may change a different number of rows.

### Fixed

- **A dry run whose rollback fails can't be committed.** If both rollbacks fail on a connection that is still open, nothing else runs on it, Commit included, until a Rollback succeeds or you disconnect. Before, Commit was one click away.
- **Dry runs no longer send every returned row over the network.** The preview is limited on the server while the count stays exact: dry-running an `UPDATE` of 200,000 rows of 2 KB went from 6.9 s to 1.7 s, and 1,000,000 narrow rows from 3.9 s to 3.0 s.
- **SQLite dry runs catch deferred foreign keys** that would fail at COMMIT, as PostgreSQL dry runs already do.
- **A dry run that can't be rolled back says so**, with what is known about the transaction, instead of a generic error.
- **The query time limit is always back in place after Run without timeout.** If the app can't confirm the limit was restored, nothing but Rollback runs until it can.
- **Values cut for display are never used as data.** A result with cut values can't be edited, exported or copied, and the grid says why.
- **A result too large for the disk stops cleanly.** If the temporary file can't be written, the rows so far are kept and the grid says the result is partial, instead of memory growing without limit.
- **Test connection tries every address** a host resolves to, as connecting does, so a host with an unreachable IPv6 address no longer fails the test.

## [0.2.3] — 2026-12-03

Gives every query a time limit, asks before every write on production and
staging, makes dry runs and AI tools safer, and makes connecting and
browsing faster on large, remote and pooled databases.

### Changed

- **Every query has a time limit.** A connection's own Query timeout still wins, then the default for its environment in Settings › General. An environment left empty now uses a built-in default, 60 s on prod and staging and 5 minutes elsewhere, instead of no limit. SQLite connections and AI tools over MCP get the same limit. Run ▾ › Run without timeout still lifts it for one PostgreSQL statement. **This changes behaviour:** a query that ran longer than these limits before needs a longer Query timeout on its connection.
- **Every write asks first on prod and staging.** An `UPDATE` or `DELETE` with a `WHERE`, an `INSERT`, and a write inside a CTE now ask with one click, including Run for real after a dry run, script statements and notebook cells. Before, only writes that reached every row asked, so a `WHERE` matching thousands of rows ran without a word. Dry runs don't ask.
- **AI tools (MCP) are held to tighter rules.** Read and write is now only for dev and test connections, so an untagged connection drops to read only, and statements on untagged connections are audited. `COPY`, `SET`, `PREPARE`, `LISTEN`/`NOTIFY` and server functions that act outside the statement (`pg_terminate_backend`, `dblink`, `pg_read_file` and others) are refused at any access.
- **Faster start-up.** The app is ready in about half the time: 724 ms instead of 1.49 s from launch until start-up work settles, and the window is on screen at 314 ms instead of 650 ms (median of 10 launches on an M4 Pro). Opening the window maximized ran the macOS zoom animation before the page could load; the window is now sized to the screen directly. The startup bundle is 22% smaller (441 KB instead of 564 KB): history, saved queries, the assistant panel, the pages (dashboards, notebooks, backup, roles), the connection form and four settings sections load the first time they are opened. The open tabs are no longer written back unchanged a second after every launch, and the update check waits 8 seconds instead of competing with start-up.
- **On macOS, closing the window keeps TupleNest running**, as Mac apps do. Clicking the Dock icon brings the window back in about 0.1 s with your tabs as you left them; ⌘Q quits. While hidden the page is not drawn, so WebKit holds about 40–60 MB less than it would otherwise. An open transaction is still settled before the window closes, and the prompt says "close" rather than "quit".

### Added

- **AI tools can cancel a query.** A client's `notifications/cancelled` now stops its running statement on the server.
- **A warning for unverified TLS on prod and staging.** The connection form warns when a prod or staging connection uses `prefer` or `disabled` without an SSH tunnel.

### Fixed

- **Fewer round trips to the server, so remote and pooled connections are faster.** Each schema-browser request now goes to the server in one round trip instead of two, the connect-time setup in one instead of four, and describing a table for autocomplete in one instead of six. Through a connection pooler with 50 ms of network delay, connecting and loading the explorer went from 1.2 s to 0.5 s. The catalog requests also no longer create named prepared statements, which transaction-mode poolers such as PgBouncer and PgCat handle poorly.
- **Opening a schema is fast on databases with many schemas.** Listing one schema's tables, types or functions used to read the whole system catalog, so its cost grew with the size of the database, not the schema. On a test database with 2,000 schemas (250,000 catalog entries) expanding a schema took 75–79 ms of server time; it now takes about 4 ms. `public` and other built-in schemas are read as before.
- **Dry run catches what COMMIT would.** A statement that would fail at COMMIT on a deferred constraint now fails the dry run, instead of reporting the rows it would change.
- **A dry run no longer queues behind locks.** It waits at most 5 seconds for a lock held by another session, then gives up, so a dry run on a busy production server can't block writers.

### Docs

- The download page shows install steps for each system, with every command in its own box and a Copy button.
- A dry run does undo `NOTIFY`: PostgreSQL sends it only at commit. The docs said otherwise.
- Install on macOS with Homebrew: `brew install --cask talaatmagdyx/tuplenest/tuplenest` (tap: [talaatmagdyx/homebrew-tuplenest](https://github.com/talaatmagdyx/homebrew-tuplenest)).

## [0.2.2] — 2026-12-01

Runs the statement at the cursor or a whole script, makes the results grid
quicker to work with, keeps tabs and `.sql` files across restarts, and adds
guard rails for heavy and long-running queries on production.

### Added
- **A notification when a long query finishes.** A query or script that
  runs at least 10 seconds (Settings › General › Notifications, 1 to 3,600)
  and ends while the window is in the background shows a system
  notification: "Query finished in 42 s: 1,204 rows", or failed, or
  cancelled. Only timing, outcome and a row count: never the SQL, a value or
  the error text. Clicking it focuses the window. On by default. Permission
  is asked for at most once; a refusal is remembered, never re-asked, and
  Settings says it is blocked. Uses the official notification plugin
  (`tauri-plugin-notification` 2.8.1, `@tauri-apps/plugin-notification`
  2.8.1), since WKWebView has no web Notification API, with only the
  permission-check, permission-request and show permissions granted.
- **Quick filter for results.** A box above the grid keeps the rows with a
  cell containing the text, in any column, ignoring case, and says "N of M
  rows match". It runs in the backend over every loaded row
  (`pg_rows_filter`), not just the rows the page holds, and pages the matches
  in the current sort order; typing is debounced and <kbd>Esc</kbd> clears it.
- **Sorting says what it sorted.** Header sorting (ascending, descending,
  off) is unchanged, and on a result cut at 20,000 rows the grid now says the
  sort is of the loaded rows, not the server's full result.
- **Pin columns:** right-click a header › *Pin* keeps it at the left while
  scrolling sideways; *Unpin* the same way.
- **Copy rows as CSV, Markdown or INSERT statements.** <kbd>⇧</kbd>-click or
  <kbd>⇧</kbd><kbd>↑</kbd>/<kbd>↓</kbd> selects a range of rows; right-click it
  to copy. The backend formats the rows in the grid's order and filter and puts
  them on the clipboard, up to the same 10,000-row cap as copying a result.
  INSERT statements name the result's table when row editing would (else a
  `"table_name"` placeholder you can change in the menu) and quote per engine:
  identifiers, text, NULL, booleans, unquoted numbers, and bytea or BLOB as hex
  literals.
- **Run the statement at the cursor.** <kbd>⌘↵</kbd> runs the statement
  under the cursor, or the selection, instead of the whole editor, and
  highlights it for a moment. An editor of one statement is sent exactly as
  before. Statements are found by one splitter that respects strings, `E''`
  strings, dollar-quoting, quoted names (SQLite's `[…]` and `` `…` ``
  included), `--` and nested `/* */` comments, and keeps SQLite trigger
  bodies, `BEGIN ATOMIC` function bodies and `CREATE RULE` action lists whole.
- **Run script** (<kbd>⇧⌘↵</kbd>, a toolbar button, the palette) runs every
  statement in order, one prepared statement per call (TN-032 unchanged:
  several statements are never sent as one). It stops at the first error;
  each statement meets the guard, the parameter prompt, the audit log and
  the transaction-owner rule (TN-035) as a single Run does, and a guarded
  statement pauses the script to ask. Cancel stops the running statement and
  the rest. The status line shows progress, and the Messages tab every
  statement's outcome.
- **Heavy-query warning on production.** On a `prod` PostgreSQL connection a
  `SELECT` or DML statement is first planned with a plain
  `EXPLAIN (FORMAT JSON)` (never `ANALYZE`), detached so the grid is left
  alone. When the plan's largest sequential scan is estimated to read more
  than 10,000,000 rows, a confirm names the estimate and the table. The
  threshold and an off switch are in Settings › General › Running queries.
  An `EXPLAIN` that fails is skipped silently and the statement runs as
  normal. Never inside an open transaction (asked of the server, so a typed
  `BEGIN` counts), where a failed `EXPLAIN` would abort it. Applies to each
  statement of a script.
- **A default statement timeout per environment** (Settings › General ›
  Running queries) for PostgreSQL connections without one of their own:
  the connection's own timeout wins, then the environment's default, then
  none. It is applied at connect the way a connection's own timeout always
  was (`SET statement_timeout`), so the server cancels. Every default is off,
  so upgrading changes nothing. **Run ▾ › Run without timeout** lifts it for
  one statement, guard still first: the core sets the timeout to 0 under the
  session lock and puts it back after (a failed transaction's ROLLBACK puts
  it back too). A timeout error now says which limit it hit and points at
  Run without timeout.

### Changed
- **A clear status line for statements without rows.** DDL and utility
  statements now say "✓ CREATE INDEX completed in 168 ms" (the verb as
  PostgreSQL's command tag names it, with the object for `CREATE`, `ALTER`
  and `DROP`) in the status line, the empty-result panel, the screen-reader
  announcement and a script's Messages, instead of "0 row(s) affected".
  `INSERT`, `UPDATE`, `DELETE`, `MERGE` and `COPY` keep "N rows affected".
- **Rename a tab** in place: double-click it, right-click › *Rename*, or
  <kbd>F2</kbd> in the tab bar or the editor. <kbd>Enter</kbd> and blur
  save, <kbd>Esc</kbd> cancels, `.sql` is added if missing, and empty names,
  `/`, `\`, control characters and names over 120 characters are refused.
  The new name is announced to screen readers.
- **Save and open `.sql` files.** <kbd>⌘S</kbd> saves the tab (asking where
  the first time, then saving to the same file) and names the tab after the
  file; <kbd>⇧⌘S</kbd> is *Save As…*; <kbd>⇧⌘O</kbd> or *Open SQL file…* in
  the palette opens a `.sql` or `.txt` file into a linked tab, or switches to
  it if it is already open. Dropping a `.sql` file on the window opens it
  too. A dot marks a tab whose text differs from its file; closing it, or an
  unsaved tab with text, asks first, and quitting with unsaved files asks.
  As with exports (TAURI-01), the window never names a path: the core shows
  the panels and keeps each chosen path behind a random in-memory handle, so
  a handle can only ever write to the file it was given for, and none survive
  a restart. Writes are atomic (a temporary file, then a rename), keep the
  file's permissions and refuse a symbolic link. Files are capped at 10 MB
  and must be UTF-8.
- **Tabs reopen after a restart**: the open tabs in order, their names and
  editor text (unsaved text too), which had unsaved changes, and the active
  tab. A tab that was saved to a file says so in its tooltip; the file link
  itself is not kept, so its first <kbd>⌘S</kbd> asks where, suggesting its
  name. Results, connections, transactions and Explain state are not kept,
  and the connection is not reopened. Written to the local store a second
  after the last change and when the window closes; up to 50 tabs and 5 MB,
  keeping the newest and saying so. A damaged snapshot is ignored and the
  app opens with a fresh tab. Settings › General › *Reopen tabs after a
  restart* (on by default) turns it off and deletes what was kept. The text
  is stored as typed, not redacted; see PRIVACY.md.
- **Export data dictionary…**, in the command palette and on a schema's (or
  the database's) context menu in the explorer. It writes the connected
  database's structure as Markdown or as one self-contained HTML file (inline
  styles, no scripts, no external resources): a table of contents, then per
  schema each table and view with its kind, comment, columns (type,
  nullable, default, comment), primary key, unique constraints, foreign keys
  linked to the tables they reference, check constraints, indexes, and the
  estimated row count and size. Choose the whole database or one schema, and
  whether to include views. Structure only: no rows are read. It is built
  page by page with progress and Cancel, holds at most 5,000 objects and
  64 MB, and says what was cut. Every name, comment and definition is
  escaped for the format.

### Fixed
- **<kbd>⌘↵</kbd> runs even when the completion popup is open.** It used to
  accept the highlighted suggestion instead, changing the SQL rather than
  running it. <kbd>⌘↵</kbd> and <kbd>⇧⌘↵</kbd> now close
  the popup and run; plain <kbd>Enter</kbd> and <kbd>Tab</kbd> still accept.
- **Run highlights the right copy of a repeated statement**, not the first
  one in the editor.
- **Users and roles no longer fails when a table is dropped** while its
  privileges load (PostgreSQL returns NULL for it); the table is left out.

### Security
- `curve25519-dalek` 5.0.0 → 5.1.0 (RUSTSEC-2026-0620, used by SSH tunnels).
  The flaw needs an AVX-512 build, which TupleNest does not ship.

### Docs
- Install and run steps for macOS, Windows and Linux, including the
  Gatekeeper and SmartScreen prompts, and how to uninstall.
- Removed an unpublished launch-post draft (`docs/launch/`) that was
  committed by mistake.

## [0.2.1] — 2026-11-29

The first release offered as an in-app update. It makes writes and schema
changes safer to try, lets the assistant read a plan or a result's shape
without ever seeing a row, and adds Claude through your own Claude Code.

### Added
- **Claude via your Claude Code**, an assistant provider, off by
  default. People without an Anthropic API key can use the assistant through
  their own installed and signed-in Claude Code CLI: TupleNest runs it as a
  local program and reads its streamed answer. TupleNest does no sign-in and
  never reads or passes Claude Code's credentials; if Claude Code is not
  signed in, it says to run `claude` in a terminal and use `/login`. Each
  question is a fresh, unsaved session with no tools, MCP servers, slash
  commands, hooks or settings files, in an empty private folder, with the
  prompt on stdin. Settings › Assistant shows the `claude` it found and its
  version, takes an explicit path, and has a Test. It is sent what the other
  providers are sent, never rows. Discovery refuses a binary or folder that
  others can write. Cancel and the 180 s / 60 s-idle limits kill the process
  tree. What is and is not isolated is in docs/security.
- **Compare two plans.** *Compare with…* in the Explain view sets the plan on
  screen beside an earlier one (the last 10 plans run or analysed this
  session, kept in memory only) or a pasted one, text or JSON. It shows
  execution and planning time, shared buffers hit and read and the top
  node's rows as a difference and a ratio ("3.4× faster"), or estimated cost
  and rows, marked as estimates, when a plan has no ANALYZE. The two trees
  sit side by side with matching nodes on the same row, paired by place and
  by node type plus relation or index; nodes that were replaced, moved or
  are on one side only are marked. Each pair opens its time (inclusive and
  self), rows, loops and buffers, and the biggest improvement and regression
  are named. Plans for different SQL are compared with a note. Nothing is
  run or sent. SQLite's `EXPLAIN QUERY PLAN` is not compared.
- **Rules by environment for the assistant**, at the top of Settings ›
  Assistant. For each of prod, staging, test, dev and untagged connections:
  Any provider, Local models only (Ollama on this computer: no Ollama cloud
  model, no Ollama on another computer, no Anthropic key, no Claude Code), or
  Off. Every environment defaults to Any provider, so nothing changes until
  you choose, and settings saved by 0.2.0 load unchanged. The Rust core
  reads the environment of the live session itself (the value the audit log
  uses, never one from the window) and refuses a request, or a *What will be
  sent* preview, that the rule does not allow, naming the rule. The panel
  says when the current environment is restricted, and the Model menu marks
  the models it rules out as unavailable.
- **Highest MCP access by environment**, in Settings › MCP server. prod and
  staging stay at most Read only by default and can now be set to Off, so no
  AI tool can see them; test and dev can be capped at Read only. A
  connection capped at Off behaves exactly like one set to Off: not listed,
  and indistinguishable from a name that does not exist. Enforced by the MCP
  server where it resolves each connection's access; an unreadable setting
  means the lowest ceiling, not the default.
- **A note for very small models.** With an Ollama model under 3B parameters
  selected (from the size Ollama lists, or a tag such as `:0.5b`), *Ask about
  this plan* or a long *Explain* shows a one-line note that a larger model,
  or Claude, reads plans much better. Advice only; nothing is blocked.
- **Dry run for writes.** A *Dry run* button next to Run, for one `INSERT`,
  `UPDATE`, `DELETE` or `MERGE`, runs the statement and always rolls it back:
  a transaction it began, or a savepoint in the one already open (owned by
  this tab), on success, error and cancel alike, inside one backend command.
  The result reads "Dry run, rolled back: N rows would change" and shows the
  rows `RETURNING *` gives (the statement's own `RETURNING` is left alone),
  the first 100. `MERGE` shows rows from PostgreSQL 17, the count only
  before. *Run for real* runs it through the normal Run path. It is a real
  execution: locks, triggers and sequences behave as usual, and `NOTIFY`,
  `dblink` and other effects outside the transaction are not undone. The
  guard asks first on production and staging, the audit log records it
  before it runs marked `-- tuplenest:dry-run`, and history marks it.
  Read-only connections are not offered it; several statements, `TRUNCATE`
  and DDL are refused. A rollback that fails is reported as such, with the
  transaction shown open.
- **Lock warnings for schema changes** on PostgreSQL `prod` and `staging`
  connections. When the guard asks about a schema change, a Locks section
  says which lock it takes (SHARE for `CREATE INDEX`, ACCESS EXCLUSIVE for
  `DROP INDEX`, `TRUNCATE`, `DROP TABLE`, `VACUUM FULL`, `CLUSTER` and most
  `ALTER TABLE`, SHARE ROW EXCLUSIVE for a new foreign key), what it blocks,
  and whether it rewrites or scans the table. **Use the safer form** puts
  `CONCURRENTLY` into `CREATE INDEX`, `DROP INDEX` and `REINDEX` in the
  editor. A form of several statements (`NOT VALID` then `VALIDATE
  CONSTRAINT` for a foreign key or check; the validated-check route for
  `SET NOT NULL`) opens one new query tab per step instead, since each Run
  sends one statement. **Add lock_timeout** opens three steps for any
  ACCESS EXCLUSIVE statement: `SET lock_timeout = '5s';`, the statement,
  `RESET lock_timeout;`. Neither runs anything. It is read from the SQL text alone, and
  says "may take" when that can't settle it. The guard's questions are
  unchanged.
- **Ask the assistant about this plan.** A button in the Explain view, under
  a pasted plan, and above a result that is a typed `EXPLAIN` or SQLite
  `EXPLAIN QUERY PLAN`, sends that plan and the query for a review: the
  slowest node, row-estimate errors, buffers and bloat signals, missing
  indexes, and what to change. The plan is sent only when you press it,
  capped at 32,000 characters; it can contain constants from its conditions,
  and the line beside the button says so. Result rows are still never sent,
  and the Rust core refuses a plan on any other action.
- **What will be sent.** A collapsible section under the assistant's message
  box shows the exact system text and messages the next Send would transmit,
  as the chosen provider gets them. The Rust core builds it with the same
  code as the real request; it is computed locally, only while open, and
  sends nothing.
- **Ask the assistant about this result.** On any finished run (rows, none,
  a write, a failure, a result cut at the row limit) a button sends the SQL
  and the result's shape: column names and types, the row count, whether
  reading stopped at the limit, the duration and rows affected. Never a
  cell value: the shape is sent as fields the Rust core words itself, and a
  shape with any other field is refused.
- **What the assistant may receive**, a group in Settings › Assistant. It
  lists what is always sent and has a switch for each optional part: Keys,
  indexes and table sizes (off by default), Query plans (on) and Result
  shape (on). The Rust core enforces them: a switched-off plan or result
  request is refused, and its button is hidden. Settings saved by 0.2.0
  load with these defaults.
- **Keys, indexes and table sizes**, a setting under Settings › Assistant ›
  What the assistant may receive, off by default. When on, the table listing
  the assistant gets also has primary keys, foreign keys, unique
  constraints, `CREATE INDEX` definitions, row estimates and sizes, from the
  explorer's cache (on SQLite, keys and indexes only). They are cut first
  when the listing is over its cap. A partial index's definition can contain
  a constant; the setting says so.
- **Export and import connection profiles** (Settings › Sharing). Export
  writes the profiles you tick to a JSON file (`"tuplenest": "profiles"`,
  version 1) with their name, engine, tag, colour, read-only flag, address,
  TLS and SSH settings, statement timeout and options. Never a password, a
  keychain reference, an SSH key passphrase, the assistant key or an app id:
  the file is built from an explicit list of fields. Import previews the
  file (new, same name: keep both or skip, or why a row is refused), checks
  every field with the connection form's own checks, refuses other versions,
  unknown fields and files over 1 MB, and creates new profiles with no
  password. Their first connect opens the editor to ask for it. A `prod` or
  `staging` tag is kept.
- **Keep saved queries and notebooks in a folder**, off by default. When on,
  each save writes `queries/<name>.sql` (with a title and tags header) or
  `notebooks/<name>.md` (text and SQL cells in `sql` fences) into the folder
  you chose. A notebook's result rows are never written. One way, on save;
  only files the app wrote are rewritten, nothing is deleted, and links are
  not followed. *Import from folder* reads a folder's `.sql` and `.md` files
  back as new saved queries and notebooks, after a preview; a name you have
  already keeps both, with ` (imported)`, or is skipped.

### Changed
- Saving a connection now runs the same field checks an import does: an
  unknown environment tag, a host with a space in it, port 0, a
  `verify-ca` profile without a CA file or a statement timeout past
  PostgreSQL's maximum is refused with the reason, before anything is
  written to the keychain.

## [0.2.0] — 2026-11-28

The first stable release, and the first one the in-app updater will offer:
every earlier one was a pre-release, which it never sees. Install this one by
downloading it; later releases arrive as signed updates.

### Safety (found by the phase 2 safety verification)
- **A read-only profile could write** through the `COMMIT` of a failed
  transaction. `COMMIT; BEGIN READ WRITE; DELETE FROM t; COMMIT` was sent
  before the read-only checks, and every statement in it ran. That `COMMIT`
  now goes out as exactly one statement (TN-032).
- **A `COMMIT` typed in another tab** ended the transaction the first tab
  owned. Typed `COMMIT`, `END`, `ROLLBACK` and `ABORT` are now held to the
  same owner rule as the buttons (TN-035).
- **CSV import changed values** after the first 500 rows (`007` stored as
  `7`, a time dropped from a date). Every row is now checked, and the import
  stops at the first value it would change. A typed column takes only the
  form PostgreSQL gives back, so `yes`, `1e3` or ` 7 ` stay text instead of
  becoming `true`, `1000` or `7` (TN-036).
- **A password set inside a `DO` block**, a function body, an `EXECUTE`
  string or a `format()` argument is now removed before history and the
  audit log (TN-037).
- **Staging is audited from the window**, as it already was through MCP: each
  statement is written to the audit log before it runs (TN-033).
- **The guard asks on every connection** before the worst statements (an
  `UPDATE` or `DELETE` with no real `WHERE`, `DROP`, `TRUNCATE`), with one
  click to answer, and staging wants the table name typed, as prod does
  (TN-034).

### Added
- CSV import has a `timestamp` (without time zone) type for timestamps with no
  offset, stored exactly as written.

### Performance
- A statement on a read-only PostgreSQL session costs 2 round trips instead of
  4, the same as any other session (`SELECT 1` at +80 ms: 348 → 170 ms).
- SQLite schema discovery no longer slows down with the number of tables: a
  full walk of 10,000 tables went from 27–71 s to about 7 s.

### Fixed (found testing 0.2.0)
- Menus (Export, plan Export, the connection switcher) close on a click
  outside them. The Export menu also closes when a failed run takes away the
  result it would export, instead of staying open over a disabled button.
- The first-run tour lays out Skip, Back and Next on one row.
- *Check for updates* says plainly when GitHub has no update information,
  instead of the updater's internal message cut off mid-sentence.

### Release checks
- The Smoke workflow verifies each published file's checksum, updater
  signature and build attestation before installing it on Linux, Windows and
  macOS, and checks every entry of the update manifest.

### Also in this release

In short: a redesign (island layout, a new palette, Inter, Space Grotesk and
JetBrains Mono); SQLite beside PostgreSQL; the assistant; an MCP server for AI
tools; History, Saved queries, Dashboards, Notebooks, Backup and restore, and
Users and roles as pages; Settings with a section list; What's new and a
first-run tour; and a plain read that stops at the 20,000-row limit. The
engines today are PostgreSQL and SQLite.

### Changed
- The engine picker in the connection form offers PostgreSQL and SQLite and
  nothing else. It listed MySQL/MariaDB, SQL Server, MongoDB and Redis as
  coming; none of them is planned, so they are gone, as is the copy that
  promised them.
- Every page uses one header: a back control ("Back to the editor"), the
  title, one line saying what the page is, and the page's actions at the
  right. History and Saved queries had it inside their island; Dashboards,
  Notebooks, Backup and Users and roles had a separate back bar above a
  header island. Escape goes back to the editor from every page.
- The website, README, PRIVACY.md and SECURITY.md describe what is in the
  app now: SQLite, the assistant and exactly what it sends, the MCP server
  and its rules (including that rows a tool queries go to that tool),
  dashboards, notebooks (whose SQL cells keep their last 200 rows on disk),
  backup and restore, users and roles. The roadmap lives on the website;
  `docs/ROADMAP.md` points to it.
- New logo, rewritten README, and a rebuilt website in the new brand (dark
  first, with a light theme that follows the system setting), using current
  screenshots. The old-design screenshots are gone.

### Fixed
- Settings › MCP server: each connection's access menu showed as a blank white
  box in the dark theme, with no visible value. It now uses the theme's colours.
- Settings › MCP server: the configuration snippet pushed the settings pane
  wider than the window. It now scrolls inside its own box.

### Added
- **Pages.** History and Saved queries take the editor's place, reached from
  the left rail; the editor stays mounted behind them. History has search,
  filters (all, this connection, writes, failed, today), the sender of each
  statement and a detail pane with Open in editor and Save as query.
  Settings gains a section list (General, Assistant, MCP server, Shortcuts,
  About).
- **Dashboards**: saved queries pinned as bar, line or single-number charts.
  Each re-runs when the page opens and, optionally, every 1, 5 or 15
  minutes while its connection is live. Only a query that reads can be
  pinned, and each run keeps at most 1,000 rows.
- **SQL notebooks**: text, SQL and chart cells in one document. Nothing runs
  when a notebook opens; a SQL cell runs on its own Run, through the
  guard, history and audit log, and keeps its last 200 rows. Text cells
  render a small Markdown subset with no raw HTML. Export to Markdown.
- **Backup and restore** for PostgreSQL profiles with your own `pg_dump`
  (custom format) and `pg_restore`, run from an argument list with no shell.
  The password goes in a private temporary pgpass file, never in argv.
  Restoring into prod or staging needs the database name typed; a
  read-only profile is never restored into; SSH-tunnelled profiles are not
  supported yet. Cancel kills the run and removes a partial file.
- **Users and roles** for PostgreSQL: each role's table privileges, with a
  warning when a role that looks read-only can write or is a superuser.
  Nothing changes a grant; the matching `REVOKE` or `GRANT` is text to copy.
- **What's new**, shown once after an update, and a **three-step tour** on a
  first launch. About opens either again.
- **The assistant.** A panel beside the editor (title-bar **Assistant**
  button, <kbd>⌘J</kbd>) that answers questions about the query and schema,
  explains a query, writes SQL from a plain-English request, and fixes a
  failed statement from the error view, showing the fix as a diff. Providers:
  Claude through your own Anthropic API key (Sonnet 5.5 by default, Opus 5.5
  and Haiku 5.5 on offer), and a local model through Ollama, picked per
  request. Settings › Assistant adds and tests the key (stored in the OS
  keychain like a database password, deleted when the provider is removed),
  the Ollama URL (local only unless you allow another computer), and the
  default model. Requests are made by the Rust core and stream back; Stop
  cancels. Sent: your message, the editor's SQL, a failed statement's error
  with its `DETAIL`/`CONTEXT` lines removed, and the connected database's
  schema, table and column names and types, capped. Never sent: row data,
  history, connection details, other connections. Suggestions go into the
  editor only on Insert or Apply and run only on Run, through the existing
  guard and audit paths. See README "The assistant" and PRIVACY.md.

From a second audit, which re-tested every fix in 0.1.1-beta.12 rather than
trusting it.

### Added
- SQLite as a second engine. The connection form now starts with an engine
  picker (PostgreSQL and SQLite). A SQLite profile is a file path, typed
  or chosen with the system file panel, optionally created on connect; it
  has no password, TLS or SSH. The same safety model applies: environment
  tags, the destructive-statement guard (which now also reads SQLite's
  `[name]` and `` `name` `` quoting), the production audit log, and
  read-only enforced by SQLite itself (read-only open, `query_only` set
  before every statement, writing statements refused, so `ATTACH`, pragmas
  and `VACUUM INTO` cannot get around it). Rows stream under the same
  20,000-row cap; cancel interrupts the statement; errors show SQLite's
  extended result code. The explorer, search, ER diagram and row editing
  (by `INTEGER PRIMARY KEY`, declared key, or rowid) work; EXPLAIN shows
  `EXPLAIN QUERY PLAN` rows. PostgreSQL-only panels (server monitor, health,
  partitions, schema and plan compare, the plan view, CSV import) are hidden
  or disabled with the reason. MCP serves SQLite profiles under the same
  access levels, off by default. Store schema v9 adds `connections.engine`,
  `postgres` for every existing profile. New crate:
  `tuplenest-driver-sqlite`.
- TupleNest as an MCP server, so AI tools (Claude Desktop, Claude Code,
  Cursor) can query saved connections through TupleNest's safety rules.
  `tuplenest-desktop mcp` serves MCP on stdio, with no window. Every
  connection starts off; Settings → MCP server turns each one on as read only
  (a server-enforced read-only session plus the read allowlist) or read and
  write (statements the destructive-statement guard would ask about are
  refused, since no one can confirm them; not available on prod or staging).
  Statements on prod and staging are audited before they run, and a failed
  audit write refuses them; audit and history rows record the sender as
  `MCP · <client>`. Store schema v8 adds the per-connection access table and
  the actor columns. See "Use TupleNest from AI tools (MCP)" in the README.

### Safety
- The window follows the environment the backend settled on for a session.
  After TN-031 the backend could treat a session as production while the
  window, going by the profile that was clicked, showed DEV and left the
  statement guard unarmed. `pg_connect` now reports the tag it chose, and
  the banner, the pill and the guard use it.
- Two saved profiles for the same database no longer let a production
  session run as a development one. The backend decides for itself whether a
  session is production (it does not trust the window), by finding the saved
  profile the connection matches; with two that match it took the first in
  the list. A session opened from the profile tagged prod could then be
  treated as dev: no audit row, and its SQL kept in history, under a window
  showing PRODUCTION. It now takes the most protective tag among the
  matching profiles and what was asked for. Found while verifying TN-027 in
  a built app (TN-031).
- The statement guard on prod and staging asks in two more cases. An
  `UPDATE` or `DELETE` whose WHERE is plainly always true (`WHERE true`,
  `WHERE 1=1`, `WHERE 'a'='a'`, or one of those as a side of an `OR`) counted
  as bounded. `EXPLAIN ANALYZE` of a guarded statement, typed into the
  editor, ran it without asking because its first word is `EXPLAIN`. The
  README now lists what the guard asks about and what it does not: it is
  armed only on connections tagged prod or staging, and `INSERT` and a
  bounded `UPDATE`/`DELETE` never ask (audit TN-008).
- A read-only profile sends only statements that read. PostgreSQL's read-only
  mode refuses writes to tables and the catalog but lets maintenance through:
  `VACUUM`, `ANALYZE`, `REINDEX`, `CLUSTER` and `CHECKPOINT` ran, and as a
  superuser so did `COPY … TO PROGRAM`, which runs a shell command on the
  server. Those, and anything else that does not start as a read, are now
  refused before they are sent. The monitor's cancel and terminate are
  refused on a read-only profile too. A function with a side effect called
  from a `SELECT` is still the role's privileges to allow; the documentation
  now says so (audit TN-009).
- The production audit row is written before the statement is sent, and a
  statement whose row cannot be written is not sent. The row used to be
  written after the statement finished, in the background, with any failure
  discarded: a statement still running when the app was killed left no
  record, and a store that could not be written meant production statements
  ran unrecorded with nothing said (audit TN-027).
- The title bar and the status bar name the connection that is live. They were
  built from the connection form, and the form is rewritten whenever a profile
  is opened for editing or a new one is started: with a session on one
  database, the bars showed another's name, host and TLS mode, or nothing. The
  environment pill and the production banner were already taken from the
  session (audit TN-006).
- Escape no longer dismisses a running import. The dialog refused the key
  itself, but only when focus was inside it; with focus on the page — after a
  click on the backdrop — the app-wide handler closed the dialog and the
  inserts carried on with no progress and no Cancel (audit TN-026).
- Disconnect, the connection switcher and the updater ask the server whether
  a transaction is open. They went by the app's own flag, which follows only
  the Begin button, so a transaction opened by typing `BEGIN` was dropped with
  its uncommitted work and no prompt. Closing the window already asked (audit
  TN-024).
- Switching connection clears what the previous one put on screen. Only
  Disconnect did; after the titlebar switcher or Save & Connect over a live
  session, the previous database's rows stayed in the grid — dev rows under
  the PRODUCTION banner — and an edit staged against them could be reviewed
  and applied to the new database (audit TN-007).
- Explain no longer executes a statement that writes. ANALYZE was switched on
  for anything starting with `SELECT` or `WITH`, and EXPLAIN ANALYZE runs what
  it explains: `WITH gone AS (DELETE … RETURNING id) SELECT …` deleted the
  rows, and `SELECT … INTO t` created the table. The whole statement is read
  now, not its first word. With ANALYZE ticked by hand on a prod or staging
  connection, a statement Run would stop for is refused (audit TN-003).
- A row edit can no longer land in a table the grid never showed.
  `select … from users` reads whichever `users` the session's `search_path`
  finds first, while the edit's target schema was a guess from the catalog
  (always `public` when it exists). With two same-named tables the UPDATE
  changed a row of the wrong one and still reported one row updated. Every
  such UPDATE now asks the server, in the same statement, whether the name the
  query used still means the table being written, and matches nothing if not
  (audit TN-002).
- A column the query renamed or computed is no longer taken for a table
  column: `select parent_id as id …` is not editable, because that `id` is not
  the key, and `upper(email) as email` is read-only (audit TN-022).
- A read-only profile no longer runs a `DO` block or `CALL` hidden behind a
  nested comment. The check that refuses them skipped a leading `/* … */` by
  stopping at the first `*/`, but PostgreSQL nests block comments, so
  `/* a /* b */ c */ DO $$ … $$` was read as starting with `c` and ran — and a
  DO block can commit, switch the session to read-write and write. Found while
  fixing TN-001 (audit follow-up TN-030).
- **Read-only profiles refuse `DO` and `CALL`.** Either can commit partway
  through and switch the session back to read-write, so one pasted block could
  delete rows on a profile marked read-only. `SET TRANSACTION` works again on
  read-only profiles, and the statement after a mode change is no longer
  refused by mistake.
- **Nothing runs inside the app's own write.** Cmd+Enter during Apply or an
  import used to run inside that transaction — committed with it, or silently
  rolled back with it.

### Correctness
- History records a statement as cancelled only when it was cancelled. A
  statement the server stopped at its `statement_timeout`, and a COMMIT
  refused because its transaction had failed, were both recorded as
  "cancelled": the status was decided by looking for those letters in the
  error text. A timeout is now reported as "Statement timed out" where it
  said "Query cancelled".
- The confirmation dialog on prod and staging says why it opened. It said
  "Statement has no WHERE clause … this UPDATE will affect every row" for
  every statement it was shown for, including `DROP TABLE`, a `DO` block and
  a `DELETE`. It now names the statement and gives the guard's own reason,
  and says "staging" on a staging connection. The parameter prompt no longer
  describes the type guessing that was removed.
- A query parameter is sent as the text that was typed, and the server
  reads it for the placeholder's own type, as it would a quoted literal. The
  app used to guess a type from the characters and could bind only to
  integer, float, boolean and string placeholders: `007` for a text column
  was sent as the number 7, a long decimal lost digits, `true` could not be
  searched for as a word, and a value for a `numeric`, `date`, `uuid`,
  `timestamp` or `jsonb` placeholder failed to bind at all (audit TN-018).
- More types read as the server writes them, where they showed as `\x…`
  hex: `interval`, `timetz`, ranges and multiranges, multi-dimensional
  arrays, arrays of any of these, and `infinity` / `-infinity` dates and
  timestamps. `time '24:00:00'` is no longer shown as `00:00:00`, a BC date
  no longer as a negative year, an array with non-default bounds keeps them
  (`[0:1]={7,8}`), a boolean array reads `{t,f}`, and fractional seconds are
  not padded (`.25`, not `.250`). Each is checked against the server's own
  `::text` on PostgreSQL 13, 15 and 17. `money` still shows raw: its text
  depends on the server's `lc_monetary`, which the value does not carry
  (audit TN-020).
- A `json` or `jsonb` value is shown, copied and exported as the text the
  server sent. It used to be parsed and written back out, three times over
  (in the driver, by the page, and in the export), and each pass made it a
  different document: keys re-sorted, one of a duplicated key dropped,
  `12345678901234567890123` turned into `1.2345678901234568e22`, `1.10` into
  `1.1`. A JSON `null` now reads `null` and no longer looks like a SQL NULL.
  `jsonb` cells read as psql shows them (`{"a": 1}`, with the space). A JSON
  export still nests the document; the cell inspector re-indents it without
  rewriting it (audit TN-019).
- CSV import no longer changes or invents data in four cases (audit TN-023).
  A column of zero-padded codes (`007`, `02134`) stays text: it was typed as
  a number and stored as 7 and 2134. A file that is not UTF-8 is refused with
  a message saying how to re-save it: its non-ASCII letters were imported as
  the replacement character. Blank lines are skipped and counted in the
  result message: each became a row of NULLs. A quoted value that never
  closes is an error naming the line it starts on: everything after it was
  imported as one field.
- A row edit too long for its column is refused instead of being cut to
  fit. Edited values were cast to the column's full type, and an explicit cast
  to `varchar(5)`, `char(3)` or `bit(4)` truncates without an error: the edit
  stored a shortened value and reported one row updated. The cast now drops
  the length, so PostgreSQL's own assignment check applies (audit TN-021).
- Commit no longer reports success when PostgreSQL rolled the transaction
  back. After a statement in a transaction fails, is cancelled or times out,
  `COMMIT` is answered with `ROLLBACK` and no error; the app showed "COMMIT"
  with the work gone. The Commit button, "Commit & disconnect" and a `COMMIT`
  or `END` typed in the editor now say that nothing was committed (audit
  TN-001).
- Format SQL no longer rewrites what is inside a string, a comment or a
  quoted name. `'made from scratch and love, order by mail'` came back with
  uppercase keywords and line breaks in it, trailing spaces inside a
  multi-line string were trimmed, and `"from"` became `"FROM"`, a different
  column; Format then Run wrote different data than was typed (audit TN-004).
- **Row editing works on uuid keys, timestamps, decimals and NULLs**, and stays
  exact: values are sent as text and cast to the column's type. Editing a
  bigint above 2^53 no longer writes a different number.
- Commit and Rollback end a transaction you began by typing `BEGIN`, and
  closing the window asks about it. An import inside your transaction says it
  still needs a commit.
- A lost connection is noticed by Begin, Commit, Apply and Import, not only Run.
- The grid, its rows and exports stay in step after edits, imports and failed
  EXPLAINs. Numeric columns sort exactly. JSON export keeps same-named columns;
  NaN and Infinity show as values; spreadsheet-safe CSV leaves negative numbers
  numeric.

### Security
- SSH tunnels accept passphrase-protected private keys (OpenSSH, PEM and
  PuTTY formats). The connection form has a masked "Key passphrase" field;
  the passphrase goes to the OS keychain exactly as the password does, and
  only its opaque reference is saved with the profile. It may only be used
  for the tunnel it was saved for, an unsaved one is swept at the next start,
  and deleting the profile deletes it. A key that needs a passphrase and has
  none, or has the wrong one, now fails at once with a message that says so,
  before the SSH server is contacted. Until now an encrypted key could not be
  used at all, so it had to be stored unencrypted.
- A password that was typed and tested but whose profile was never saved no
  longer stays in the keychain for good. The entry is noted when it is made,
  and after the next start any entry no saved profile refers to is deleted,
  in the background. (As first merged, this ran before the window opened and
  inside the settings lock: a keychain prompt from macOS left the app with
  no window. Found by testing it in a built app.)
- The release build no longer exposes the update-signing key to the whole
  build. The key was in the environment while the frontend toolchain ran and
  while every dependency's build script ran. The build is now two passes:
  compile with no secrets, then bundle and sign with them (audit TN-011).
  Checked by hand on macOS; the workflow itself has not run since the change.
- The release SBOM set includes the application crate. The collection step
  searched three directories deep and the app lives four deep, so the SBOM
  listing Tauri, the WebView bindings and the updater was never attached. The
  step now fails unless there is one SBOM per workspace crate plus the
  frontend's (audit TN-028).
- The privacy policy, the security page and the website no longer claim what
  the code does not do: result rows are not "memory only" (a large result
  spills to an unnamed temporary file), the update-signing key is not "held
  offline" (it is a GitHub Actions secret), new profiles are not read-only by
  default, and running a selection, filtering the grid and configurable
  retention do not exist yet (audit TN-014, TN-015).
- Live-only answers are no longer written to the on-disk schema cache. The
  Health panel's results — including `pg_stat_statements`, which holds the
  text of statements run by every application on the server — search terms,
  index usage, object sizes and server activity were all stored in
  `metadata-cache.db`, on production connections too, and served back when the
  live request failed. Only the shape of the database is cached now, and
  entries of the other kinds left by earlier versions are removed at startup
  (audit TN-012).
- Passwords in SQL are redacted in every spelling before the statement is
  stored in history or the production audit log. The redactor looked for the
  next quote character, so `PASSWORD 'it''s-secret'` left `s-secret` on disk,
  and `$$…$$`, `E'…'`, `U&'…'` and a comment before the literal were not
  recognised at all. Literals passed to `crypt`, `pgp_sym_encrypt` /
  `pgp_sym_decrypt`, `encrypt` / `decrypt` and `hmac` are redacted too (audit
  TN-013).
- A stored password is bound to how its profile connects (TLS mode, CA file,
  SSH hop), not only where; a profile's environment and read-only flag come
  from the profile.
- Secrets in JSON shapes are redacted; logs keep 14 days.

### Performance and reliability
- A query matching more rows than the grid keeps no longer reads them all.
  A plain read (SELECT, VALUES, TABLE or WITH … SELECT, one statement, no
  INTO, no write, no row locks) runs through a server-side cursor and stops
  after 20,001 rows, inside the user's own transaction when one is open
  and in a short one of its own otherwise. A million-row SELECT took 8–25 s
  to stream only so its exact total could be shown; it now takes about
  0.1 s, and the total reads "20,000+ rows (stopped at the limit)". Writes
  with RETURNING and every other statement still run to the end. The
  unused per-request `timeout_ms` was removed; the per-connection statement
  timeout is unchanged.
- The "rows could not be loaded" bar sits under the grid's column headers; it
  covered them. A dialog that cannot be loaded says so in words before the
  technical detail. Both found by forcing the failures in a built app.
- Three failures that were swallowed are now shown, each with a way to try
  again. The explorer says why the schemas did not load: it sat on "Loading
  schemas…" for ever. The grid says when a page of rows could not be
  fetched: its rows stayed placeholders. A dialog that cannot be loaded, or
  throws while drawing, is a small message in its place: it used to empty
  the whole window, because nothing caught the error. The app as a whole now
  has a last-resort screen with a reload button for the same reason (audit
  TN-025).
- Connecting through an SSH tunnel gives up after 20 seconds. There was no
  limit on the SSH handshake, so a bastion that accepted the connection and
  then said nothing left Connect and Test waiting forever, with no way to
  cancel (audit TN-016).
- A result keeps at most 20,000 rows (was 50,000). With result cells now 24
  bytes instead of 48, peak memory for a 200-column result is 19 MB (was 30),
  and a first sort or chart is about 2.5 times faster.
- Rarely used screens (EXPLAIN, plans, import, health, monitor, search and
  others) load when first opened: the main script is 379 KB (was 470), and the
  separate italic font is gone.
- The production-connection glow pulses three times and then holds, instead
  of repainting the whole window every frame.
- Numeric and array cells are read with fewer temporary strings.
- Stored rows are compressed in 8 KB blocks and, past 16 MB, kept in an
  anonymous temporary file that the system deletes when the app closes or
  crashes. 200 columns × 50,000 rows: peak 98 → 30 MB.
- A result keeps at most 50,000 rows or 128 MB of row text (was 100,000 and
  256 MB); rows past that are still counted.
- After a result is dropped, the allocator is asked to hand its memory back
  to the system (macOS and Linux). Measured since: on macOS it mostly
  declines, so this is a request and not a bound; the result caps are what
  bound memory (audit TN-017).
- Read batches are cut at 4 MB instead of 8 MB.
- The explorer tree draws only the rows on screen (2,000 tables: about 14,000
  page nodes down to under 300). Rows are a uniform 24px.
- The SQL editor re-renders only the lines an edit changed.
- Copy puts the text on the clipboard from the backend; it no longer passes
  through the window.
- A new row-returning query frees the previous result at its first batch, not
  when it finishes, so two full results are not held at once.
- Rows are written to their stored text directly, and a JSON cell's parsed
  tree is dropped as soon as it is read (wide-result ingest 379 → 291 ms).
- Moving the selection re-renders only the rows that changed, and a cell being
  edited survives scrolling away and back.
- History and audit lists read through indexes; the history and metadata
  databases use a smaller page cache and a bounded WAL file. Schema version 7.
- Very wide results draw only the columns on screen (200 columns: about 12,000
  cell nodes down to about 1,500), and the grid keeps 1,000 rows near the
  viewport instead of 4,200.
- An open transaction no longer re-renders the whole window once a second; the
  status bar keeps its own clock.
- Less copying per cell while reading, sorting and exporting rows; numeric
  sorts skip collation. The async runtime uses 2 to 4 threads, not one per core.
- Release builds use thin LTO and one codegen unit.
- One query can no longer exceed the result budget many times over: batches are
  cut by size, and bytea/json cells over 1 MB are not decoded (600 × 1 MB bytea:
  882 → 296 MB). Rows past the cap are counted, not decoded.
- Disconnect cancels and gives up after three tries instead of waiting forever;
  connections use TCP keepalives and a connect timeout.
- Results are kept as compact JSON text, one allocation per row, and the
  memory budget counts what they really use. 200 columns × 100,000 rows: all
  rows kept at 183 MB peak, where 37,334 rows took 447 MB before.
- The grid keeps only the rows near what is on screen; scrolling a large
  result no longer copies all of it into the window.
- Sorting runs in the backend over the stored result, off the main thread,
  and the grid pages the sorted rows. It used to copy up to 50,000 rows into
  the window to sort them there, and refused past that; now every stored row
  sorts (100,000 wide rows: about 0.2 s the first time, then instant).
  Text sorts by the Unicode Collation Algorithm, as the window's own sort
  did: `émile` beside `emile` rather than after `z`, `straße` beside
  `strasse`, and every script in its proper order.
- The chart is summed in the backend over every stored row; only the bars
  reach the window. It used to copy up to 50,000 rows in, and chart only those.
- Export and Copy are formatted in the backend, which writes each page straight
  into the file; rows no longer pass through the window at all. The output is
  byte-for-byte what it was, formula neutralization included — and those rules
  now exist in one place.
- Query history is written off the async runtime, so a slow disk no longer
  delays the query's result.

### Accessibility
- The schema tree is one tab stop with arrow-key navigation; toasts are
  announced reliably.

### Fixed (found by live testing)
- **Ollama cloud models** (`…:cloud`, or listed with a `remote_host`) run on
  ollama.com. They are now marked "cloud via ollama.com", never the default,
  and refused by the Rust core until you turn on *Allow Ollama cloud models*;
  Settings only says nothing leaves the computer for local models.
- The backup save panel always suggests a `.dump` name, so Save is enabled.
- A SQLite session's status bar reads "SQLite 3.x" and "local file", not
  "PostgreSQL 3.x" and "plaintext".
- A read-only session shows a "Read-only" chip in the title bar.
- "Fix with the assistant" is offered only for real SQL errors, not for
  read-only or guard refusals, cancels or lost connections.
- Read-only refusal messages no longer contain runs of spaces.
- Grid headers clip name and type to their own cell.
- The Roles page offers `ALTER ROLE … NOSUPERUSER;` for a superuser instead
  of a REVOKE that would do nothing.
- The MCP server opens the data folder of the bundle it runs from.
- Assistant answers render their Markdown; Settings lists Ollama's models as
  soon as Ollama is on.

## [0.1.1-beta.12] — 2026-11-23

A safety and correctness release, from an end-to-end audit. Several places
where the promise — *asks before it writes* — was stronger than the mechanism
now hold. **The version number now rises with every release** (betas 1–11 all
reported 0.1.0). Betas are still published as GitHub pre-releases, which the
updater never sees (it reads `releases/latest`), so **install this beta by
downloading it** — the app will not offer it.

### Safety

- **Applying row edits no longer runs the editor's current SQL.** The re-read
  after Apply re-ran whatever the editor held, with the production guard
  skipped — type `DELETE FROM users`, apply an unrelated edit, and it ran. It
  now re-runs the query behind the grid, guard intact.
- **Read-only profiles can no longer be switched back to read-write** from the
  editor (`SET SESSION CHARACTERISTICS … READ WRITE`,
  `default_transaction_read_only`, `RESET ALL`, `BEGIN READ WRITE`). The driver
  re-checks the server's transaction mode before every statement.
- **Import and row edits respect a transaction you began by typing `BEGIN`.**
  They used to issue their own BEGIN and then commit or roll back your work.
  They now ask the server and work inside a savepoint. A cancelled import no
  longer writes its last pending batch.
- **The destructive-statement guard checks each UPDATE/DELETE's own WHERE**, so
  a data-modifying CTE or a WHERE inside a subquery no longer disarms it; `DO`,
  `CALL`, `MERGE` and `COPY … FROM` now ask on production.

### Security

- **`verify-ca` trusts only the CA file you give it** (now required), never the
  OS trust store. With the hostname unchecked, any publicly trusted certificate
  for any domain used to pass.
- **A saved password only goes to the server its profile names.** Moving a
  profile to another host or user asks for the password again.
- Release workflow: no persisted git credentials, secrets passed through
  `env:`, and a `release` environment that can require approval before the
  signing key is reachable.

### Correctness

- Integer parameters are range-checked instead of wrapped (65537 bound to a
  `smallint` used to become 1); bigints beyond 2^53 are shown, exported and
  edited exactly instead of rounded.
- After a failed COMMIT, the transaction state follows the server instead of
  leaving Commit and Rollback both failing.
- CSV import: wide files (over 131 columns) and long duplicate headers no
  longer fail; a quoted `""` imports as an empty string and a bare empty field
  as NULL, as `COPY … CSV` reads them.
- Query history no longer crashes on some non-ASCII SQL, and redacts secrets in
  it reliably.
- Disconnect and reconnect cancel a running query instead of waiting for it;
  Cancel during a reconnect reaches the running query.
- One query at a time; a late result after a disconnect is discarded; Run and
  EXPLAIN wait for a running export.

### Performance

- The 256 MB result budget now holds for wide and NULL-heavy results (a
  200-column, 100k-row result peaked at 1.1 GB; now truncated at ~430 MB peak).
  `bytea` columns load ~20× faster. Rows past the cap are counted, not
  converted.

### Accessibility

- The schema explorer and grid sorting work from the keyboard; Import, Review
  changes and Schema intelligence are proper dialogs with focus trapping; toasts
  are announced to screen readers.

[0.1.1-beta.12]: https://github.com/talaatmagdyx/TupleNest/commit/4ae0b1efaaf8189529a274bb7c95abb4f88338d2

## [0.1.0-beta.11] — 2026-08-29

Exporting a large result no longer freezes the app, and the editor stops
fighting long queries.

Both came from using it rather than testing it: a wide `ANY(ARRAY[...])`
query that ran off the right edge of the editor, and an export that hung
the window long enough to look crashed.

### Fixed

- **Exporting a large result froze the app.** Every part of it happened
  on the main thread in one unbroken stretch — fetch every row the store
  holds (up to 100,000), walk every cell building one string, then hand
  that string to the backend. The format pass never yielded, so from the
  first row to the last the window could not paint or take a click, and
  the document existed roughly three times over at the peak: the row
  arrays, the finished string, and the copy the IPC bridge escaped to
  carry it.

  Exports now stream. The save panel opens *first*, then rows are
  written a page at a time, so the window stays alive, the progress is
  visible, and cancelling costs nothing. A failure or a cancel deletes
  the partial file — a truncated CSV opens, parses, and is missing rows
  with nothing on its face to say so, which is worse than no file.

- **A running export could not be stopped.** It now has a progress bar
  and a Cancel button of its own. Cancellation is checked between pages,
  never mid-write, so the file never ends with half a row in it.

- **Copying a large result froze it too.** The clipboard takes one
  string or nothing, so that path cannot stream; it is capped at 10,000
  rows instead, and the count says when it capped.

- **A row count could hide what an export left out.** It reported
  missing rows only when the *result store* had overflowed, so rows
  dropped by a format cap — Markdown stops at 1,000 — were not
  mentioned. It now compares what was written against the true total.

- **`HOT` on a node that cost 0.3 ms.** The plan panel's hot-spot badge
  was a cost ranking with no wall-clock floor, so a query that finished
  in a fraction of a millisecond still got a full-width red bar telling
  you to go and look at it. It now honours the same 1 ms floor the
  bottleneck flag has always had. With `ANALYZE` off there are no
  timings to floor against and cost stands alone, as before.

### Added

- **The editor wraps long lines.** A 300-character `ANY(ARRAY[...])` no
  longer runs off the right edge, and the line numbers stay with their
  lines when a line wraps to several rows.

- **Tab indents, Shift-Tab outdents.** Tab previously did nothing but
  move focus out of the editor, so there was no way to indent a block.
  Escape still arms the next Tab to move focus, so the editor is not a
  keyboard trap.

- **Enter keeps the indentation**, adds a level after an opening
  bracket, and pushes a waiting closer onto its own line.

- **Brackets and quotes auto-close**, wrap a selection, and step over a
  closer rather than doubling it — without splitting a word, so `don't`
  does not become `don''t`.

- **Planning time is a headline insight when it dominates.** On a
  partitioned table the planner can spend far longer choosing a plan
  than the executor spends running it. That ratio was sitting quietly in
  the stats list while every insight above it described the smaller
  half of the query.

### Changed

- `DriverError` is now boxed at the trait boundary. It is deliberately
  rich — category, title, explanation, SQLSTATE, the server's own
  message, a query range, suggested actions — which is what puts a real
  diagnosis on screen instead of "Database error", and also what made
  every `Result` in the driver carry ~150 bytes of error.

## [0.1.0-beta.10] — 2026-07-29

The plan reader stops asserting things that are not true.

All four of these were found by looking at one real plan — a `select *
… limit 1` over a partitioned table — not by any test. The tests passed
throughout, because they asserted the *shape* of the output rather than
whether it was correct. That is the lesson worth carrying: an analysis
tool can be fully covered and still be confidently wrong.

### Fixed

- **An index was recommended for queries with nothing to index.** Any
  `Seq Scan` earned "an index matching its filter could avoid the full
  scan", whether or not the node had a filter. On a bare `select * …
  limit 1` there is no `WHERE` clause, so that sends you looking for a
  predicate that does not exist. Three separate code paths emitted it;
  all three now check for a `Filter`, `Index Cond` or `Recheck Cond`, and
  where there is none they say the true thing instead — the scan reads
  the whole table and narrowing the query is the only lever.

- **Pruned partitions were scored for row-estimate accuracy.** A branch
  the executor never reached reports 0 actual rows because it was
  skipped, not because it looked and found nothing. Comparing an estimate
  against that gave every pruned partition an alarming `EST 100k× OFF`
  badge. There is no actual count to compare against, so no verdict is
  offered.

- **The stale-statistics advice was wrong under a `LIMIT`.** The planner
  estimates the whole set and is never asked for it, so the shortfall is
  arithmetic rather than staleness — yet the panel said "its statistics
  may be stale (try ANALYZE on its table)" and would have sent you to
  ANALYZE a perfectly healthy table. It now names the `LIMIT` as the
  cause and states that the discrepancy is expected.

- **Ratios are written at a readable magnitude** — `1.5M×` rather than
  `×1499292`. Whether the planner was 1,499,292× or 1.5M× out changes
  nothing about what you do next, and the extra digits are false
  precision you have to count before they mean anything.

### Notes

One of the tests covering the index advice had been passing for the wrong
reason: its fixture had no filter, so it was asserting the buggy
behaviour. It now carries one, which is what it always meant to test.

## [0.1.0-beta.9] — 2026-07-27

Three things that used to have a ceiling: the size of a file you could import,
the resolution of a plan comparison, and how far a schema diff got you.

### Added

- **CSV import streams the file instead of loading it.** Import read the whole
  file into one JavaScript string and then held every parsed row in component
  state, so it was bounded by RAM rather than by patience. The parser is now
  an incremental state machine: the obvious fix — split on newlines, parse each
  line — is wrong, because a quoted field may legally contain the delimiter, a
  newline, or both, so a read boundary can land inside a value. State is kept
  across chunks, and `parseCsv` is now that same machine fed a single chunk so
  the two cannot drift apart.

  Measured rather than asserted, on a 358 MB file of 6,000,001 rows: peak
  memory growth **15 MB** streaming, against heap exhaustion and a dead process
  on the old path.

  Because the row total is genuinely unknown until the file has been read, the
  UI stops claiming one — progress is percent-of-bytes, the preview says "first
  500 rows sampled", and the final count comes from what was actually inserted.
  Cancel now aborts a running import and rolls back, rather than only closing
  the dialog.

- **Plan comparison goes node by node.** It could tell you the query got 30%
  costlier and that a `Seq Scan` appeared, but not which node absorbed the
  time. Trees are now aligned and each node reports its own delta. Children
  pair by node type plus relation and index name; anything left over is
  reported as added or removed rather than force-matched to something it is
  not. Timings are excluded from the matching key — they are what is being
  compared, so they cannot also decide identity.

  Where two siblings look identical — an `Append` over matching partition scans
  — position is the only signal, and position is not evidence. Those pairs are
  labelled **ambiguous** rather than shown with the same confidence as the
  rest. Guessing silently there is exactly how the bottleneck badge landed on
  the wrong node in beta.5.

- **A schema diff can now write the migration.** Reviewable `ALTER` DDL, with
  three risk levels that mean something: *safe* (a new nullable column,
  dropping `NOT NULL`), *review* (a type change that rewrites the table under
  an `ACCESS EXCLUSIVE` lock, adding `NOT NULL`, a new table whose keys a
  column diff cannot know), and *destructive* — `DROP TABLE`, `DROP COLUMN` —
  which come back **already commented out**, so pasting the script whole cannot
  run them.

  TupleNest generates it and never executes it; there is no run button and
  there will not be one. Two places it declines to guess: a primary-key change
  needs the constraint's name, which a column diff does not carry, and a new
  table is only written out in full when the target's columns were loaded.

  Verified by round trip against a live PostgreSQL, taking the statements from
  the UI rather than writing them by hand: two schemas differing by an added
  column, a dropped column, a retyped column, an added table and a dropped
  table; the generated script applied to a copy of the left schema; the result
  re-diffed against the right. **Schemas are identical.**

  That round trip is the reason this entry is trustworthy and the earlier
  version of it was not. An earlier pass had claimed the same thing on the
  strength of statements assembled by hand, and it was wrong twice over — see
  *Fixed*.

### Fixed

- **The generated migration named the wrong schema.** A diff of `left → right`
  describes what *left* is missing, so its statements have to be addressed to
  left. They were addressed to right — the schema that already had the new
  column and never had the dropped one. Pasted and run, the script would have
  errored on the first `ADD COLUMN`. Every test covering the generator asserted
  the statement *kind* and none asserted the schema name, so all of them passed
  throughout. Found by applying the output to a real database.

- **An added `NOT NULL` column came back nullable**, because the column diff
  carried the type and not the nullability. The constraint is now a second,
  *review*-level statement rather than being folded into the `ADD COLUMN`:
  `ADD COLUMN ... NOT NULL` fails outright on a table that already has rows, so
  the honest form is add nullable, backfill, then `SET NOT NULL`. Found by the
  same round trip — it was the one difference left after applying the script.

- **An import left the explorer stuck on "Loading schemas…".** Finishing an
  import dropped the cached catalog without re-reading it, so the tree never
  came back and every schema picker in the app — Schema diff included — was
  empty until you reconnected.

- **"Compare schemas…" and "Compare EXPLAIN plans…" both opened on find-usages.**
  Three palette commands share one modal, and all three landed on its first
  pane regardless of which you picked.

- The suggested index statement no longer breaks mid-word (`CREATE INDEX ON o`
  / `rders`), and a duplicated character in an internal pattern that CodeQL
  flagged is gone. Neither changed behaviour; both were the shape a real
  mistake takes.

## [0.1.0-beta.8] — 2026-07-25

The plan analyzer stops describing the problem and writes the statement that
fixes it.

### Added

- **The plan analyzer now writes the index, not just the advice.** When a plan
  scans a table sequentially to apply a filter, or an already-indexed scan
  discards a lot of rows to a residual filter, the analyzer reads that filter's
  columns and produces a runnable `CREATE INDEX` statement with a copy button —
  equality columns first, then a single range column, the one ordering a btree
  can actually seek on. It stays silent where a plain composite index is the
  wrong answer rather than guessing: an `OR` between predicates, a cast on the
  column, a join condition, or an inequality. The heading is hedged on purpose —
  these are candidates to verify by re-running EXPLAIN after building them, not
  a promise the planner will use them, because the advisor reads the filter, not
  the table's data distribution.

- **Expression indexes for filters a plain column index can't serve.** When the
  filter tests a function of a column (`lower(email) = …`), the advisor emits
  the matching `CREATE INDEX ON t ((expression))`, preserving the expression
  exactly — down to a literal argument like the `'@'` in
  `split_part(email, '@', 2)` — because the planner uses an expression index
  only when it matches the query verbatim.

  `CREATE INDEX` rejects any expression that is not `IMMUTABLE`, and volatility
  belongs to the resolved overload rather than the name: `date_trunc('day', ts)`
  is immutable on a `timestamp` and stable on a `timestamptz`, because only the
  second has to ask what the session's time zone is. So the advisor reads the
  column's actual type — from the catalog the editor already loads for
  autocomplete — and decides. `booked_at::date` and `date_trunc('day', booked_at)`
  on a plain `timestamp` are offered; the identical filters on a `timestamptz`
  are not. With no catalog to hand (the paste-a-plan window has a plan but no
  connection) it falls back to offering only what is immutable whatever the
  types are.

  Both the cast table and the function list were generated by querying
  `pg_cast` and `pg_proc` rather than written from memory — which removed four
  names that look obviously pure: `date_trunc`, `to_char`, `concat`, and
  `length`, whose two-argument encoding form is stable.

  Every suggestion is verified end to end against a live PostgreSQL 18 on a
  600k-row table: build what the advisor proposes, re-run `EXPLAIN`, and confirm
  the planner actually abandons the sequential scan. 17 of 17 cases behave as
  designed — 1.9× to 1461× faster where an index is offered, silence where one
  cannot be built.

## [0.1.0-beta.7] — 2026-07-21

The editor works before you connect, and two controls a screen reader could
not name now have names.

### Fixed

- **Two controls a screen reader read as unlabelled now have names.** The
  command palette's search box announced only as "text box", and each query
  parameter field (`$1`, `$2`, …) had a visible label that was not tied to it,
  so a screen reader missed it and clicking the label did not focus the field.
  Both are fixed; an audit confirmed these were the only two controls in the
  app lacking an accessible name, and a stale note claiming the connection form
  was unlabelled — it is fully labelled — was corrected.

- **The SQL editor is usable before you connect.** It was disabled until a
  connection was up, which meant drafting a query, searching it with ⌘F,
  commenting it with ⌘/ or formatting it were all impossible in exactly the
  state where you would do them — including two features shipped one release
  earlier. Only running a query needs a server now; the Run button and the
  "Not connected" note already say so.

## [0.1.0-beta.6] — 2026-07-21

The editor grows the two things it was missing, and a safety feature that
existed but could not be switched on.

### Added

- **A query timeout you can actually set.** PostgreSQL's `statement_timeout`
  has been implemented in the driver since Phase 0, with a live test proving
  the server cancels a five-second sleep after 250 ms — but the value was
  hard-coded to 0 on the way through the app, so the feature existed and was
  unreachable. It is now a per-connection setting, in seconds, next to the
  read-only toggle.

  Empty or 0 still means no limit, which is PostgreSQL's own meaning and the
  right default for an IDE: a query that is *supposed* to take an hour is a
  normal thing to run here. It is worth setting on a production profile, where
  the alternative is noticing.

  This is the server's own timer, so it fires even if the app is busy, the
  webview is wedged, or you have walked away — which a client-side timeout
  cannot do.

- **Find and replace in the editor (⌘F).** Match count as you type, step with
  Enter or the arrows, Shift+Enter to go back, a case toggle, replace, and
  replace all. The needle is literal text rather than a regular expression:
  half the characters people search for in SQL — `(`, `)`, `.`, `*`, `$`, `[`
  — are regex syntax, so a pattern box would need escaping for the common case
  and serve the rare one.

- **Comment and uncomment lines with ⌘/.** Line comments rather than block
  comments, because PostgreSQL nests block comments and toggling those
  correctly means tracking depth. The marker goes in at the shallowest
  indentation in the selection so a block keeps its shape, a half-commented
  block comments fully rather than half-uncommenting, and a selection that
  started at a line start still covers whole lines afterwards.

### Changed

- **The keyboard shortcuts are described in one place now.** The key handler,
  the in-app cheatsheet and the website each kept their own list, and all three
  disagreed: the app bound ⌘⇧L, ⌘O, ⌘B and ⌘P while the cheatsheet — the screen
  whose whole job is saying which keys exist — mentioned none of them, and the
  website listed two that were never bound to anything. Press `?` and you now
  see all eleven, with the conditions attached to the two that have them.

  A test reads the handler's source and fails if it finds a key comparison of
  its own, because the failure that matters is not a wrong row in the table —
  it is a binding added somewhere else that the cheatsheet never hears about.

## [0.1.0-beta.5] — 2026-07-21

The plan reader tells the truth about what it was given.

### Fixed

- **A pasted plan and the same plan in `FORMAT JSON` now produce identical
  results.** Cross-validating against a second PostgreSQL major found five
  disagreements between the two, two of them structural. A `SubPlan`'s body was
  attaching to whichever node happened to precede it rather than to the node
  enclosing it — which moved its time to the wrong node and badged the wrong one
  as the bottleneck. A `CTE Scan` at the top of a plan was swallowed as if it
  were a `CTE` label. A `HashAggregate` that spilled to disk was never flagged
  at all on the JSON path — the one used for every query run inside the app —
  because the server files an aggregate's batch count under a different key than
  a hash node's. The text format also packs parallel-awareness, partial mode,
  join type and the write operation into the printed node name where JSON keeps
  each in its own field, so the same plan drew different node names depending on
  which format it arrived in.

### Added

- **A pasted plan that is only *part* of a plan now says so.** A fragment parses
  perfectly well, and that is the danger: the analysis looks exactly as
  confident as one from a whole plan while its percentages are measured against
  the wrong total. Two cases are detected — a paste whose top was cut off, and
  one that stops mid-line — and each is explained in terms of what it does to
  the numbers on screen. Orphaned nodes are no longer adopted into the first one
  either; inventing a parent hands it their time.
- The File menu reaches the plan analyser. It is the one feature that works with
  no connection at all, so it is also the one nobody thinks to look for in a
  sidebar built around a database. (macOS and Windows; the platform default has
  no File menu on Linux, and the rail and palette reach it everywhere.)

## [0.1.0-beta.4] — 2026-07-20

Query plans: understanding them, and analysing one you were sent.

### Added

- **Analyse a plan you paste — no connection, nothing leaves the machine.**
  TupleNest now reads PostgreSQL's *text* EXPLAIN output, the indented tree
  people actually copy out of psql, a ticket, or a colleague's message, as well
  as `FORMAT JSON`. It detects which as you type and runs the same analysis it
  runs on its own queries: self-time bottleneck, disk sorts, hash spills, rows
  read and discarded, disk-vs-cache reads, row misestimates, loop counts, and
  the JIT and trigger time that no plan node accounts for.

  The reason to build it is privacy, not convenience. The usual way to get a
  plan analysed is to paste it into a website — which hands a third party your
  table names, index names, filter conditions and sometimes literal values out
  of production. This does the same job locally, and works against a server this
  app is not allowed to connect to at all.

  Open it from the activity rail (the clipboard icon) or the command palette.
  It is deliberately available while disconnected, unlike the monitor and
  diagram beside it.

  The text parser was validated against the server itself: the same ten queries
  were captured as both `FORMAT TEXT` and `FORMAT JSON` from a live PostgreSQL
  18 — a parallel scan, an external-merge disk sort, a hash spill, a nested loop
  repeating 20,000 times, a never-executed branch, a CTE, a SubPlan/InitPlan, a
  trigger, a filter discarding rows, and a plain scan — then both parsed and
  compared. All ten agree on node count, tree depth, loops, rows, estimates,
  rows removed, blocks touched, temp blocks, flags, statistics and insights.

### Fixed

- **Hostnames, role names and key paths are no longer rewritten by macOS.**
  With "capitalize words automatically" on, a typed `postgres` became `Postgres`
  the moment the field lost focus. PostgreSQL role names are case-sensitive, so
  the connection then failed at the authentication stage and looked exactly like
  a wrong password — with nothing on screen to say the text had been edited
  after it was typed. Found by using the app, not by a test.
- **The statistics panel says why it is empty.** Choosing a non-JSON EXPLAIN
  format left a bare "—" where an explanation belonged.

### Changed

- **The status bar identifies the build it is running** — commit and build time,
  with a trailing `+` when built from a tree with uncommitted changes. An
  installed release and a local build are otherwise identical on screen, and
  telling them apart had already cost an afternoon of debugging a fix inside a
  window that could not have contained it.
- `CONTRIBUTING.md` gains a "Building a real .app locally" section: `tauri dev`
  serves the UI from a dev server and goes blank when that server stops, and
  `tauri build` refuses without a signing key because releases always ship
  updater artifacts. Both surprise a first-time clone.

- **Richer EXPLAIN ANALYZE plan view.** The plan now highlights the real
  bottleneck by *self-time* — a node's wall time minus its children's — rather
  than only the costliest sequential scan. That points at the busy node whatever
  its type: a sort, an index scan, or a table read.

  Self-time is computed carefully, which is where most plan viewers go wrong.
  A nested loop's inner side really does run once per outer row, so its loops
  are multiplied; but a node under a `Gather` reports one "loop" per parallel
  worker, and those run *at the same time*, so multiplying there would charge a
  leaf more milliseconds than the whole query took. Workers are divided back
  out, so the numbers add up to the execution time.

  Each node is checked for the things you would otherwise hunt for by eye, and
  badged when found:

  - rows read and then thrown away by a filter — the clearest "this wants an
    index" signal a plan can give
  - sorts that spilled to disk and hashes that spilled to multiple batches
  - blocks served from disk rather than cache, attributed to the node that
    actually read them (PostgreSQL reports buffers cumulatively, so a naive
    reading blames every parent of the scan)
  - row estimates that missed by 10× or more
  - nodes executed a very large number of times
  - nodes the executor never reached, labelled instead of left blank

  Time that no node accounts for is surfaced too: **JIT compilation** and
  **trigger** time both sit outside the plan tree, and a statement can spend
  most of its wall clock there. An ordered list of insights turns all of it into
  next steps — add an index, raise `work_mem`, run `ANALYZE`, reconsider the
  join.

  Verified against live PostgreSQL 18 across eight plans: parallel aggregate,
  a filter discarding 299,999 of 300,000 rows, a nested loop repeating 300,000
  times, an external-merge disk sort, a hash spill, a never-executed branch, and
  a trigger that took 8.2 ms of a 10.1 ms statement. JIT is covered by unit
  tests only — the server used for verification reports `jit=on` but is built
  without LLVM, so it never emits JIT timings.

### Changed

- Development dependencies modernised: React 19, Vite 8, ESLint 10, and the
  GitHub Actions group (including `tauri-action` v1, validated on a real
  four-platform release build). No user-facing behaviour change.

## [0.1.0-beta.3] — 2026-07-19

The security-review response: the release blockers (TLS, numeric DoS, CSV
injection) from PR 1, plus the data/local/desktop hardening from PR 2 & PR 3.

### Security — data, local and desktop hardening (PR 2 & PR 3)

- **On-disk stores, logs and crash reports are now owner-only.** The app-data
  directory is locked to `0700` and the SQLite DBs (and WAL/SHM) to `0600` on
  Unix, so another local user can no longer read connection profiles, history,
  the schema cache, or logs. (Windows relies on the user-profile ACL.)
- **Stored SQL is scrubbed of secret literals** (`PASSWORD '…'`,
  `IDENTIFIED BY '…'`, `key=…`, connection-string URLs), and a
  `-- tuplenest:no-history` comment skips a statement's history row entirely.
  Best-effort, documented as such in PRIVACY.md.
- **A single huge cell can no longer spike memory** — rendered values are
  capped at 1 MiB with a truncation marker, and `bytea`/unknown values are
  bounded before hex-encoding.
- **Keychain entries are no longer orphaned** on every Test/connect — a held
  reference is reused, and a tested credential is adopted on Save.
- **Exports go through a Rust command that owns the save dialog and the write**,
  so the WebView has no filesystem-write permission at all (the `fs` plugin was
  removed). CSP tightened with `object-src 'none'`, `base-uri 'none'`,
  `frame-ancestors 'none'`.
- **Auto-update anti-rollback floor** — the app refuses an update advertised
  below a compiled-in minimum; `docs/releasing.md` documents the residual
  (an unsigned version manifest; account/release integrity is the real anchor).
- **Release-build logging** caps chatty transport/crypto crates to `warn` so
  they cannot write connection detail to the on-disk log.
- **Deterministic fuzz** over the numeric and raw-value decoders (300k+ inputs)
  guards the malicious-server DoS surface.

### Security — release blockers from the security review (PR 1)

- **TLS is now actually required in the verify modes (CRITICAL).** The client
  never set `ssl_mode`, so it defaulted to `prefer` — a server or on-path
  attacker could strip TLS to plaintext even under `verify-full`, silently.
  `verify-ca`/`verify-full` now map to `require` and refuse plaintext; proven
  against a real `ssl=off` server with a negative control. The connection form
  also warns when `prefer` is chosen for a remote host.
- **A malicious server can no longer OOM the app via a `numeric` value (HIGH).**
  The wire `dscale` was read as a signed int and cast to a huge loop bound;
  it's now read unsigned and clamped, with digit/render-size ceilings, so a
  crafted value is a bounded error instead of a hang.
- **CSV export neutralizes spreadsheet formula injection (HIGH).** Cells that
  start with `= + - @` (or TAB/CR) are prefixed so Excel/Sheets/LibreOffice
  treat them as text, not formulas. On by default; a "Spreadsheet-safe CSV"
  toggle in the Export menu allows raw output.
- **All third-party GitHub Actions pinned to commit SHAs**, and CI runs with a
  least-privilege `contents: read` token — closing a supply-chain path to the
  release signing key.
- **Failed-query history no longer persists row values.** The server's DETAIL
  (which can quote a row, e.g. an email) is still shown on screen but only a
  reduced error — title, SQLSTATE, category — is written to disk, matching
  PRIVACY.md.

### Fixed

- **A failed query now shows the server's full report, not two words.** The
  driver collected the SQLSTATE, message, `DETAIL`, `HINT`, `CONTEXT` and the
  constraint/table names — and the IPC boundary flattened all of it to the
  short title, so an unmapped failure reached the screen as exactly
  "Database error". Reported by a beta user. The error box now shows the whole
  psql-style report (selectable, so it can be pasted into an issue); the
  status bar keeps the one-line title with the SQLSTATE. Proven against a
  live server: a `GENERATED ALWAYS` identity violation (SQLSTATE 428C9 —
  unmapped) now renders its message, Detail *and* Hint instead of nothing.

## [0.1.0-beta.2] — 2026-07-18

One real bug, found by the first macOS tester within an hour of beta.1 — which
is exactly what betas are for.

### Fixed

- **The window close button did nothing.** Not "didn't quit the app" — nothing:
  no close, no error, no log line. The close guard ends in
  `getCurrentWindow().destroy()`, and the Tauri capability file granted only
  `core:default`, which covers the read-only window commands and not
  `allow-destroy`. The ACL rejected the call and the rejection was swallowed
  inside `@tauri-apps/api`, so 1,600+ passing tests had nothing to say about
  it. One granted permission is the whole fix.
- The same missing permission silently broke the open-transaction close prompt:
  **"Commit & quit" and "Rollback & quit" could never actually quit.** Both
  paths are now verified against a live database, including that no
  transaction is left dangling server-side afterwards.

### Added

- A test that scans the frontend for every `getCurrentWindow()` call and
  asserts the capability file grants it — the class of gap (TypeScript call,
  JSON permission, nothing watching the seam) this bug lived in. Verified by
  removing the permission and watching it fail.

### Docs

- README rewritten: sixty-second quick start, the real keyboard map, an honest
  "what TupleNest is not (yet)" section, and the receipts behind the safety
  claims.
- Corrected what a Windows code-signing certificate actually buys: a standard
  (OV) cert does not stop the SmartScreen warning — reputation is per-file and
  resets each release; only EV skips the wait. The old text called it "the same
  funding problem as Apple notarization", which would have wasted money.
  `docs/releasing.md` now also carries Azure Artifact Signing's eligibility
  gate (orgs US/CA/EU/UK; individuals US/CA only).

Installers keep the `0.1.0` filenames — the app version is unchanged; the tag
is the release identity. If you have beta.1: download beta.2 and reinstall.
Auto-update cannot deliver this (pre-releases are never `latest`, so the
updater's check 404s by design).

## [0.1.0-beta.1] — 2026-07-18

First public release. The goal is not to prove the product is finished — it is
to put it in front of real users, because "is the UX intuitive" and "does it
work on your machine" are questions no test suite can answer. Please file
what you find: bugs and *feelings* alike (there is an issue template for each).

### Added since the review rounds

- Real `verify-ca` TLS mode: chain verified, hostname knowingly skipped — the
  mode SSH tunnels actually need. Previously it silently behaved as
  `verify-full`.
- Unknown column types are decoded from what the type *is*, never guessed from
  the bytes: enums render as labels, `money` as money or visibly-raw hex —
  never as a plausible wrong number.
- Explorer node ids are reversible: tables and schemas with dots, pipes or
  colons in their names no longer confuse the tree.
- Markdown export escapes cells completely (backslash before pipe), including
  headers, and survives multi-line values.
- The toast dismiss timer is cleared on unmount (was a setState-after-unmount).

### Known limitations, stated up front

- macOS builds are not notarized; Windows installers are unsigned. First launch
  needs one extra click. Funding problem, not a trust problem — see the README
  for the stronger check (`gh attestation verify`).
- CSV import reads the whole file into memory.
- The row cap counts rows and bytes, but 100k wide rows is still a lot of RAM.
- Nobody has lived with this yet. That is what you are for.

### Fixed — from the pre-launch review

Findings from a pre-release audit of the safety claims. Several were things the
app promised and did not do.

- **The open transaction now has an owner.** One PostgreSQL session serves every
  query tab, so a transaction opened in tab A was joined by tab B's statements —
  and pressing Commit in tab B committed tab A's uncommitted work. The
  transaction records the tab that opened it; committing or rolling back from
  anywhere else is refused and names the owner.
- **Row edits check what the server actually did.** `rowsAffected` came back from
  every write and was thrown away, so an `UPDATE` that matched zero rows —
  because another session had deleted the row — committed and reported "Applied
  1 statement". Each statement must now touch exactly one row or the whole set
  rolls back.
- **Row edits inside your own transaction use a savepoint.** Previously a failure
  on the second statement left the first applied inside your transaction, which
  we could not undo without discarding your unrelated work.
- **The destructive-statement guard no longer trusts raw text.** It matched
  `\bwhere\b` against unmasked SQL, so `DELETE FROM users -- where` — a
  commented-out `WHERE`, exactly the near-miss the guard exists for — disarmed
  it. It now masks comments and strings first, finds the real leading keyword
  past any comment, understands CTE-led `DELETE`/`UPDATE`, covers
  `DROP`/`TRUNCATE`/`ALTER`/`GRANT`, and guards staging as well as prod.
- **`maskLiterals` understands PostgreSQL.** Dollar-quoted strings (`$$ … $$`,
  `$tag$ … $tag$`) were not handled at all, so a function body split statements
  at its own semicolons and a lone apostrophe inside one swallowed the rest of
  the query. Nested block comments and `E''` backslash escapes are handled too.
- **Read-only profiles do something.** The flag was collected, carried into
  `ConnectionConfig`, and then hard-coded to `false`. Sessions now issue
  `SET SESSION CHARACTERISTICS AS TRANSACTION READ ONLY`, so refusal is
  PostgreSQL's job rather than ours to guess at. There is a toggle for it.
- **Terminating a backend asks first.** It was one unguarded click on any pid.
  The dialog names the pid, user, application and running query; on prod you
  type the pid to confirm.
- **Closing the window with an open transaction prompts.** Disconnect and
  profile-switch prompted; ⌘Q silently dropped the session and rolled back. The
  listener existed only in the test mock.
- **Generated and identity columns are read-only.** The catalog never read
  `attgenerated`/`attidentity`, so a `GENERATED ALWAYS AS … STORED` column was
  offered for editing and the write failed at the server.
- **The grid footer counts the real total.** It read "of 100,000" for a
  five-million-row result, turning the truncation cap into the answer.

### Added

- `SECURITY.md`, `PRIVACY.md`, this changelog.
- CI runs the contract tests against real PostgreSQL 13, 15 and 17, with TLS
  enabled. 24 tests — cancellation, the 100k-row streaming checksum, TLS
  fails-closed, read-only enforcement — were `#[ignore]`d and had never run in
  CI.
- Read-only connection profiles.

### Changed

- README claims corrected against the implementation: "never blow up memory"
  (the cap counts rows, not bytes), "can prove" (the editability check is
  syntactic), "only the macOS Keychain" (three platforms), "full RFC-4180"
  (BOM handling is not RFC-4180), and "tested cancellation" (now true — the
  tests run).

## [0.1.0] — planned (shipped so far as betas 1–11)

First public release. PostgreSQL only.

- Saved profiles with OS-keychain credentials, TLS (disabled/prefer/verify-ca/
  verify-full), SSH tunnels with host-key pinning.
- Schema explorer, streaming virtualized grid, SQL editor with formatting,
  parameter binding and schema-aware autocomplete.
- Staged row editing with a reviewed diff, transactions, query history and a
  production audit log.
- Activity/lock/database monitoring, backend cancel and terminate.
- ER diagrams, find-usages and rename, schema diff, EXPLAIN plan comparison.
- CSV import, SQL snippets, signed auto-update.

[0.1.0-beta.8]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.8
[0.1.0-beta.7]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.7
[0.1.0-beta.6]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.6
[0.1.0-beta.5]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.5
[0.1.0-beta.4]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.4
[0.1.0-beta.3]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.3
[0.1.0-beta.2]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.2
[0.1.0-beta.1]: https://github.com/talaatmagdyx/TupleNest/releases/tag/v0.1.0-beta.1
