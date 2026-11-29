# Privacy

**TupleNest sends data to four kinds of places, and nowhere else:**

- the databases you connect to
- one update check at start-up
- the assistant's model, only if you set one up and then ask it something
- an AI tool you connect over MCP, only for connections you turn on for it

The MCP tool receives the rows its queries return. The assistant never
receives rows.

There is no account, no sign-in, no
analytics endpoint, and no server run by this project. The app talks to the
databases you point it at, and — once, at startup — GitHub, to ask whether a
newer release exists. That check sends no data about you or your work, and it
currently cannot be turned off. The assistant is off until you add a provider
in Settings › Assistant; what it sends, and when, is spelled out under
[The assistant](#the-assistant). The MCP server, for AI tools you run
yourself, is off for every connection until you turn it on; see
[The MCP server](#the-mcp-server).

This document says where things are kept so you can go and look, or delete
them.

## What is stored, and where

`<data>` is the OS application-data directory: `~/Library/Application
Support/app.tuplenest.desktop` on macOS, `%APPDATA%\app.tuplenest.desktop` on
Windows, `~/.local/share/app.tuplenest.desktop` on Linux.

| What | Where | Notes |
|---|---|---|
| **Anthropic API key** (if you add one) | OS keychain | Stored the same way as database passwords: the value in the keychain, an opaque `tn-secret-*` reference in the SQLite settings. The window never receives the key or the reference back. Removing the provider in Settings › Assistant deletes the keychain entry. |
| **Assistant settings** | `<data>` SQLite | Whether Ollama is on, its URL, whether a non-local Ollama is allowed, whether Ollama cloud models are allowed, whether Claude via your Claude Code is on and the path to `claude` if you set one, the default model, the switches under What the assistant may receive, and the rules by environment. **Assistant conversations are not stored** — they live in the panel until you clear it or close the app. |
| **Claude Code run folder** (only if you turn it on) | `<cache>/claude-code/` | A private (0700) folder holding an always-empty working directory and a one-line settings file that turns hooks off. No prompt, answer or credential is ever written there; TupleNest empties it before each run. `<cache>` is the OS cache directory for the app. |
| **Passwords and SSH key passphrases** | OS keychain | Keychain / Credential Manager / Secret Service. Never in the files below — the SQLite table has no password or passphrase column, only opaque references. |
| **Connection profiles** | `<data>` SQLite | Host, port, database, username, TLS mode, SSH settings (including the key file's path, not the key). Not the password or the key's passphrase. |
| **Query history** | `<data>` SQLite | Newest 1,000. **On prod-tagged connections the SQL text is not recorded** — only timing, row counts, and status. On other environments the SQL is stored with a best-effort scrub of secret literals (`PASSWORD '…'`, `IDENTIFIED BY '…'`, `key=…`, connection-string URLs → `[REDACTED]`). Add a `-- tuplenest:no-history` comment to a statement to skip its history row entirely. When a query fails, only a reduced error is stored (title, SQLSTATE, category); the server's DETAIL/HINT — which can quote row values like `Key (email)=(…)` — is shown on screen but **not** written to disk. A dry run's row starts with `-- tuplenest:dry-run`; on prod that line is all it keeps, never the statement. A dry run's returned rows are never stored. |
| **Audit log** | `<data>` SQLite | Separate from history and deliberately the opposite trade: on prod- and staging-tagged connections the SQL is **retained in full** (secret literals still scrubbed) so there is a record of what was run against them. This is an accountability record: `-- tuplenest:no-history` does **not** suppress it. If you do not want it, do not tag the connection prod or staging. Each row is written before its statement is sent, so it records what was submitted, including statements that then failed or were cut off; if the row cannot be written, the statement is not sent. A dry run really executes, so it is audited the same way, its SQL prefixed with `-- tuplenest:dry-run`. |
| **Open tabs** (on unless you turn off Settings › General › *Reopen tabs after a restart*) | `<data>` SQLite | Open tabs, including unsaved text, are kept locally so they reopen after a restart: each tab's name and editor text, whether it had unsaved changes or had been saved to a file, and which tab was active. Up to 50 tabs and 5 MB; beyond that the newest are kept. **The text is stored exactly as typed, with no redaction** — redacting it would change your work — so a password you typed into a tab, for example in `ALTER ROLE … PASSWORD '…'`, is on disk until you close that tab or edit it out. Not stored: file paths or handles, results, connections, transactions or Explain state. Turning the switch off deletes what is kept and stops keeping it. |
| **Cached schema** | `<data>` SQLite | The shape of the database, so the explorer works offline: schema, table, column, constraint, type and routine names, with what describes them (column types and defaults, comments, enum labels, partition bounds). Not row data, and not query text: health figures, server activity, index usage, object sizes and search terms are live-only and are never stored. |
| **Snippets, layout, settings** | `<data>` SQLite | Includes each connection's MCP access (off, read only, read and write) and the highest MCP access by environment, and the long-query notification's switch and threshold (and whether the system refused it permission). |
| **Dashboards** | `<data>` SQLite | Names, the connection, the refresh interval, and each chart's title, kind and SQL. **Not their results**: a chart re-runs its query each time. |
| **Notebooks** | `<data>` SQLite | Text, SQL and chart cells, and **the last result of each SQL cell, up to 200 rows**, so a notebook reopens as you left it. This is row data on disk, unencrypted. Delete the notebook (or clear the cell) to remove it. Export to Markdown writes it where you choose. |
| **Backups** | wherever you choose; the list in `<data>` SQLite | `pg_dump` writes the file to the path you pick. The app records each run's connection, database, file path, status and size (the most recent runs), not the contents. |
| **Logs** | `<data>/logs/tuplenest.log.*` | One file a day, the last 14 kept. Session events — connected/disconnected, with host and database name — timings, row counts and redacted errors. **Never query text**, never passwords. |
| **Crash reports** | `<data>/crashes/*.txt` | Written locally on a panic. **Never uploaded.** Timestamp, thread, source location, panic message. Delete them freely. |
| **Exports** | wherever you choose | CSV/JSON/Markdown go only where the save dialog puts them. |
| **Exported connection profiles** | wherever you choose | A JSON file with each profile's name, engine, environment tag, colour, read-only flag, host, port, database, username, TLS mode and CA file path, SSH host, user, port, key file path and host key fingerprint, statement timeout and options. **No password, no keychain reference, no SSH key passphrase, no assistant key, no app id.** The file is built from that list of fields only. Imported profiles have no password until you type one. |
| **Workspace folder** (only if you turn it on in Settings › Sharing) | the folder you choose | Plain text files you control: `queries/*.sql` (title, tags, SQL) and `notebooks/*.md` (title, the connection's name, text and SQL cells). **Never a notebook's result rows**, never anything from history or the audit log, and no password. Nothing in them is sent anywhere by TupleNest; who else sees them depends on where you keep the folder. TupleNest never deletes a file there. |

Row data from your database is held in memory while a result is on screen,
and is dropped when you run the next query, switch connection or close the
app. The exceptions are the ones you make: a notebook's SQL cells keep their
last 200 rows, and exports and backups are files you saved. A result keeps at most 20,000 rows or 128 MB, compressed. **One case
touches disk:** when the compressed rows pass 16 MB, the rest are written to
a temporary file in the operating system's temp directory. That file has no
name — it is unlinked the moment it is created (macOS, Linux) or marked
delete-on-close (Windows) — so it disappears when the result is dropped or the
app exits, including after a crash. It is compressed but **not encrypted**, so
for as long as such a result is open its rows exist on that disk. Results
under the threshold never leave memory.

Another place a stray value could otherwise reach disk — a database error whose DETAIL
quotes the offending row — is reduced before it is written to history, so the
persisted copy keeps the error's title, SQLSTATE and category but not the
value. The full detail still appears on screen for as long as the error is
shown.

The SQL redaction is **best-effort, not a guarantee.** It catches the common
secret shapes (`PASSWORD '…'` and `IDENTIFIED BY '…'` however the literal is
quoted, literals passed to `crypt`, `pgp_sym_encrypt` and their relatives,
`key=value`, connection strings), but a novel phrasing could slip a secret
through. Do not rely on it for a statement you know is sensitive. Keep three things
apart:

- **Keeping a statement out of history:** start it with
  `-- tuplenest:no-history`, or run it on a prod-tagged connection, where
  history stores no SQL.
- **Keeping it out of the audit log:** not possible on a prod- or
  staging-tagged connection. The audit log records every statement there, and
  `-- tuplenest:no-history` does not skip it.
- **Keeping it off the disk entirely:** run it on a connection that is not
  tagged prod, with `-- tuplenest:no-history`. Don't put it in anything you
  save yourself: a saved query, a notebook, a dashboard or an export. With
  the workspace folder on, a saved query or notebook is also a plain text
  file in that folder. With *Reopen tabs after a restart* on, the text of
  every open tab is kept too, unredacted, until the tab is closed.

## Notifications

When a query or script runs at least as long as the threshold in Settings ›
General › Notifications (10 seconds by default) and ends while TupleNest is
not the focused window, the app shows one system notification. It is handed
to the operating system's notification service on this computer (Notification
Center, the Windows Action Center, a Linux notification daemon), which may
keep it in its history and show it on a lock screen. So it says only **how
long the run took, whether it finished, failed or was cancelled, and a row
count**: "Query finished in 42 s: 1,204 rows". **Never the SQL, never a
value, never an error message** (which can quote both), never the connection
or database name. It makes no network connection. Turn it off with *Notify
when a long query finishes*.

## Telemetry

TupleNest has **no telemetry**: no code collects or sends usage data, and
there is no setting for it, because there is nothing to switch on. If that
ever changes, it will be described here first and will be opt-in. It will
never include query text or row data.

## The network

TupleNest makes exactly these connections:

1. **Your databases** — directly, or through an SSH tunnel you configured.
2. **`github.com`**, once at startup, to fetch `latest.json` and check for an
   update. This is an unauthenticated GET; GitHub will see your IP address, as
   any web request would. It does not include an install id or any identifier
   from this app. If the check fails, nothing happens and you are not nagged.
3. **The assistant's model, only when you ask it something** (or press Test
   in Settings › Assistant). Either `api.anthropic.com`, over HTTPS with your
   own key; or the Ollama server whose URL you set — `http://localhost:11434`
   by default; or your own Claude Code, which TupleNest starts as a program on
   this computer and which then talks to Anthropic (or the provider you set
   it up with) itself. A local Ollama model never leaves this computer; an
   Ollama *cloud* model does (it runs on `ollama.com`), and is only used once
   you opt in. See below.
4. **Nothing else.** Following a link in the About box hands the URL to your
   browser and is the only other outbound traffic, and only if you click it.
   Backup and restore run your own `pg_dump` and `pg_restore` against the
   database you picked; the MCP server talks to the AI tool that started it
   over stdin/stdout and opens no connection but to your databases.

## The assistant

The assistant does nothing until you add a provider in Settings › Assistant,
and sends nothing until you send a message, press Explain, press Fix with the
assistant, press Ask the assistant about this plan or about this result, or
press Test. Every request is made by the app's Rust core; the
window never makes one itself and never holds your key.

**You choose what it may receive.** Settings › Assistant › *What the
assistant may receive* lists what every request can contain — your
question, the SQL, error messages, and table and column names and types —
and has a switch for each optional part:

| Switch | Default |
|---|---|
| Keys, indexes and table sizes | Off |
| Query plans (when you press Ask about this plan) | On |
| Result shape: columns, row count, timing (when you press Ask about this result) | On |

They are stored with the assistant settings and enforced by the Rust core,
not just by hiding buttons: a plan or a result shape is refused while its
switch is off, and the schema details are not added while theirs is off,
whatever the window sends. Settings saved by an earlier version get these
defaults.

**Rules by environment.** Settings › Assistant › *Rules by environment* has
one row for each environment tag (prod, staging, test, dev, and no tag) and,
for each, a choice:

| Rule | What may be used while connected to that environment |
|---|---|
| **Any provider** (the default for every environment) | Every provider you have set up, as before this setting existed |
| **Local models only** | Ollama on this computer only. Not an Ollama cloud model (by its name, or by a `remote_host` in `/api/tags`, checked before each request), not Ollama on another computer (even with *Allow a server on another computer* on), not your Anthropic key, not Claude Code |
| **Off** | Nothing. The assistant sends no request |

The environment is the live session's own: the tag TupleNest connected with,
taken from the saved connection by the Rust core — the same value the audit
log uses — never one the window sends. The Rust core checks the rule before
every request and every *What will be sent* preview, and refuses with a
message naming the rule. The panel says when the current environment is
restricted and marks the models the rule does not allow as unavailable. With
no connection open, no rule applies: nothing of a database is in the request.
A tag other than the four above counts as no tag. Every environment starts
at Any provider, so settings saved by an earlier version keep working as
they did.

**What a request contains — and nothing else:**

- the message you typed, and the earlier messages and answers of the same panel
  conversation (the last six, each capped);
- the SQL in the active editor tab, for Ask, Explain and Fix (not for Write
  SQL), capped at 20,000 characters;
- for Fix only: the error's title, SQLSTATE and the server's message, hint and
  the names of the objects involved. The server's `DETAIL` and `CONTEXT`
  lines are **removed first**, because they can quote row values
  (`Key (email)=(…) already exists`);
- the names of the schemas, tables and views of the database you are
  connected to, with their column names and types, from the explorer's
  cache. Capped at 12,000 characters; tables your query names go first.
  Comments, index definitions, sizes and row estimates are not included
  unless you turn on the next item.
  On a SQLite session the digest also says it is SQLite. Nothing is sent
  about a database you are not connected to;
- only with **Keys, indexes and table sizes** turned on (off by default, in
  Settings › Assistant › What the assistant may receive), and only for the
  tables the explorer has loaded: primary keys, foreign-key and unique
  constraint definitions, `CREATE INDEX` definitions, the planner's row
  estimate and the table's size. No row values — but **an index definition
  can contain a constant**: a partial index's `WHERE status = 'vip'` is sent
  as written. CHECK constraints and comments are never sent. These are cut
  first when the listing is over its 12,000-character cap. On SQLite there
  is no row estimate or size;
- for **Ask the assistant about this plan** only, and only when you press
  that button: the text of one query plan, capped at 32,000 characters. The
  button is shown only where a plan is on screen — the Explain view, a plan
  pasted into the analyser, or a result that is itself `EXPLAIN` output (one
  column named `QUERY PLAN` from a statement that starts with `EXPLAIN`, or
  SQLite's `EXPLAIN QUERY PLAN`). A plan holds node types, costs, timings,
  row counts and buffer counts, and **any constants in its conditions**:
  usually the ones in your SQL, but also constants from a view definition or
  a row-level-security policy the query touches. It is never result rows; no
  other action can carry a plan, and the Rust core refuses one that tries;
- for **Ask the assistant about this result** only, and only when you press
  that button on a finished run: the SQL, the result's column names and
  types, its row count and whether reading stopped at the row limit, the
  duration and rows affected — and for a failed statement, its error with
  `DETAIL` and `CONTEXT` removed, as for Fix. **Never a single cell value.**
  The shape travels as separate fields that the Rust core turns into text;
  it refuses a shape with any other field in it, and refuses a shape on any
  other action.

**See it before it goes.** *What will be sent*, under the panel's message
box, shows the exact system text and messages your next Send would
transmit, laid out as the chosen provider gets them. It is built by the
same Rust code that builds the real request, so it cannot differ from it.
Opening it sends nothing: it is computed on this computer, only while it is
open.

**Never sent:** row data or any result cell (other than a plan you press Ask
the assistant about this plan on), query history, the audit log,
the connection's host, port, user name or password, SSH settings, other
connections' schemas, or anything from another tab.

**"No rows" is not the same as "nothing sensitive".** Values can still reach
the provider in five ways:

- a value written into the SQL, such as a literal in `WHERE email = '…'`
- a value you type into your message
- a value quoted in an error's main message line, which is sent for Fix
- a constant in a plan's conditions, which is sent for Ask the assistant
  about this plan
- a constant in a partial index's definition, sent only with Keys, indexes
  and table sizes on

Use a local model for work where that matters.

**When it goes:**

| Provider | Destination | Sent when |
|---|---|---|
| Claude (Anthropic API) | `https://api.anthropic.com/v1/messages`, with your key in the `x-api-key` header | You send a message, press Explain or Fix; Test sends a one-word request with no data of yours |
| Ollama | The URL you set: `http://localhost:11434` unless you change it; for a cloud model, Ollama passes the request on to `ollama.com` (only with **Allow Ollama cloud models** on) | You send a message, press Explain or Fix; Test lists the models (`/api/tags`) |
| Claude via your Claude Code (off by default) | Your installed `claude` program, given the request on its standard input. It sends it to Anthropic — or Amazon Bedrock, Google Cloud or Microsoft Foundry, if that is how you set Claude Code up — under your own sign-in, account and plan | You send a message, press Explain or Fix; Test sends a one-word question with no data of yours. Opening Settings only runs `claude --version` |

The Ollama URL must be on this computer (`localhost`, `127.0.0.0/8` or `::1`)
unless you turn on **Allow a server on another computer**; with it on, your
questions, the query and the table names go to that server. Redirects are
never followed, so a local server cannot pass the request on elsewhere.

**Ollama cloud models.** An Ollama signed in to ollama.com lists *cloud*
models (a name ending in `:cloud` or `-cloud`, or a `remote_host` such as
`https://ollama.com:443` in `/api/tags`) next to local ones. Ollama forwards
those requests to that host, so your question, the query and the table names
leave this computer even though the app only talks to `localhost`. TupleNest
marks them "cloud via ollama.com" wherever models are listed, never makes one
the default, and refuses to send to one — checked in the Rust core against
`/api/tags` before each request — until you turn on **Allow Ollama cloud
models** in Settings › Assistant. That choice is remembered and can be turned
off at any time. What ollama.com does with a request is governed by Ollama's
terms, not by this project.
Anthropic's handling of what you send is governed by your agreement with
Anthropic, not by this project.

**Claude via your Claude Code.** Turned on in Settings › Assistant, the
assistant runs the official Claude Code command-line tool that you installed
and signed in to yourself, as a local program, once per question. It gets
exactly the content listed above, built by the same code as for the other
providers — never rows. TupleNest does not sign in, does not read, copy,
store or pass on Claude Code's credentials, and adds none: Claude Code uses
its own existing sign-in. So:

- the request goes to Anthropic (or your Bedrock, Google Cloud or Foundry
  setup) through **your** Claude Code, under **your** account and plan, and
  counts against that plan's usage;
- your Claude Code data, retention and telemetry settings apply to it, not
  this project's — Claude Code may also send its own telemetry and error
  reports as you have it configured;
- Claude Code tells the model its working directory and the operating
  system. The directory is TupleNest's empty `<cache>/claude-code/cwd`, whose
  path contains your OS user name on most systems;
- each question is a new session that Claude Code does not save
  (`--no-session-persistence`) and is never resumed. Claude Code saves no
  transcript and TupleNest writes none of it to disk; the panel holds the
  conversation in memory until you clear it.

What is turned off for these runs, and what cannot be, is listed in
[docs/security](docs/security/README.md#claude-via-your-claude-code).

Nothing the assistant suggests runs by itself. A suggestion goes into the
editor only when you press Insert into editor or Apply the fix, and runs only
when you press Run — through the same read-only check, production guard and
audit log as anything you type.

## The MCP server

`tuplenest-desktop mcp` lets an AI tool you run yourself (Claude Desktop,
Claude Code, Cursor) query your saved connections. It is the opposite of the
assistant in one respect, so it is spelled out here: **what a query returns
goes to that tool**, and from there to wherever the tool sends it, its own
model provider included. That is what MCP is for.

- **Every connection is off** until you choose *Read only* or *Read and
  write* for it in Settings › MCP server. An off connection is not listed,
  and naming it gets the same answer as a name that does not exist.
- **Read only** is the same server-enforced read-only session a read-only
  profile gets (SQLite's own read-only mode for a SQLite file). **Read and
  write** refuses everything the destructive-statement guard would ask
  about, and is not available on prod, staging or read-only connections.
- **Highest MCP access by environment**, in Settings › MCP server, is a
  ceiling over every connection's own choice. By default prod and staging
  are at most Read only, and test and dev may be Read and write. prod and
  staging can be lowered to **Off**, so that no AI tool can see them at all,
  and test and dev to Read only. A connection held to Off this way is not
  listed and answers exactly as a name that does not exist. The MCP server
  applies it on every call; if the setting cannot be read, it uses the
  lowest ceiling for every environment, never the default.
- A tool gets at most 500 rows (or 1 MB) per query, marked when cut off.
  Passwords are read from the keychain by TupleNest and never returned.
- Statements are recorded in query history, and on prod and staging in the
  audit log before they run, with the sender as `MCP · <client>`.

## Deleting your data

- **Profiles, history, audit log, cache, dashboards, notebooks** — delete the
  `<data>` directory.
- **Open tabs** — turn off Settings › General › *Reopen tabs after a
  restart*; the kept tabs are deleted at once.
- **Passwords and SSH key passphrases** — these are the keychain's, not ours;
  remove entries named `tn-secret-*` in Keychain Access, Credential Manager, or
  Seahorse. Deleting a profile in the app removes its keychain entries too,
  and removing the Anthropic provider in Settings › Assistant removes the
  key's.
- **Logs** — delete `<data>/logs` (older than 14 days are deleted automatically).
- **Crash reports** — delete `<data>/crashes`.

Uninstalling the app does **not** remove the `<data>` directory or keychain
entries. That is deliberate — an uninstall that silently deleted your saved
connections would be worse — but it means the cleanup above is manual.

## Contact

Questions: <talaatmagdy75@gmail.com>. Security issues: see `SECURITY.md`.
