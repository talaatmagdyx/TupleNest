<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/brand/tuplenest-logo-dark.svg" />
  <img src="docs/brand/tuplenest-logo-light.svg" width="420" alt="TupleNest" />
</picture>

### The safety-first database workspace for PostgreSQL and SQLite.

Local-first. Open source. Built for confidence.

[![Release](https://img.shields.io/github/v/release/talaatmagdyx/TupleNest?include_prereleases&label=release&color=1A6DFF)](https://github.com/talaatmagdyx/TupleNest/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/talaatmagdyx/TupleNest/ci.yml?branch=main&label=CI)](https://github.com/talaatmagdyx/TupleNest/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/github/license/talaatmagdyx/TupleNest?color=1A6DFF)](LICENSE)
[![Platforms](https://img.shields.io/badge/platforms-macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-0B1F5C)](docs/getting-started/README.md)

**[Download](#download)** ·
[Website](https://talaatmagdyx.github.io/TupleNest/) ·
[Quick start](#quick-start) ·
[Documentation](docs/README.md)

<br/>

<img src="docs/site/shots/hero.gif" width="880" alt="TupleNest in use: the welcome screen, schema-aware autocomplete in the editor, running a query, the results grid with value bars, and a chart of the same result" />

</div>

<br/>

TupleNest is a desktop app for writing queries, exploring schemas and looking
after PostgreSQL servers and SQLite files. It is built with Tauri 2, Rust and
React, and runs entirely on your computer: there is no account and no hosted
service.

## Download

| | Download | |
|---|---|---|
| <img src="docs/brand/os/apple.svg" width="18" alt=""> **macOS** 10.15+ | [Apple Silicon (.dmg)](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest_0.2.3_aarch64.dmg) · [Intel (.dmg)](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest_0.2.3_x64.dmg) | or `brew install --cask talaatmagdyx/tuplenest/tuplenest` |
| <img src="docs/brand/os/windows.svg" width="18" alt=""> **Windows** 10/11 | [Installer (.exe)](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest_0.2.3_x64-setup.exe) · [MSI](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest_0.2.3_x64_en-US.msi) | |
| <img src="docs/brand/os/linux.svg" width="18" alt=""> **Linux** x86-64 | [.deb](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest_0.2.3_amd64.deb) · [.rpm](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest-0.2.3-1.x86_64.rpm) · [AppImage](https://github.com/talaatmagdyx/TupleNest/releases/download/v0.2.3/TupleNest_0.2.3_amd64.AppImage) | glibc 2.35+, `webkit2gtk-4.1` |

These links download TupleNest 0.2.3 directly. The [download page](https://talaatmagdyx.github.io/TupleNest/download.html) always has the newest release, and [GitHub Releases](https://github.com/talaatmagdyx/TupleNest/releases/latest) has checksums and signatures.

> **First launch.** The installers are not yet signed by Apple or Microsoft,
> so your OS warns the first time you open the app. The
> [install guide](docs/getting-started/README.md#install-and-run) shows the
> steps for macOS, Windows and Linux, the one extra click, and how to verify
> a download.

## Why TupleNest?

Most database clients assume you never make mistakes. TupleNest assumes
production is one wrong tab away, and builds the safeguards in, without
getting in the way when you're working on dev.

### Safety you can see

- **Risky statements stop and ask on `prod` and `staging`.** An `UPDATE` or
  `DELETE` without a real `WHERE`, `DROP`, `TRUNCATE`, `ALTER` and more open a
  confirmation first. Comments and strings are masked, so `WHERE 1=1` doesn't
  slip through.
- **The worst mistakes need the table name.** On prod, an unbounded delete or a
  `DROP` keeps *Run anyway* disabled until you type the target's name.
- **Read-only means read-only.** The database session itself is read-only and
  re-checked before every statement; it isn't just a disabled button.
- **Edits are reviewed, and transactions have one owner.** Grid edits become
  `UPDATE` statements you read before they are sent. A transaction belongs to
  the tab that opened it.
- **Every prod and staging statement is on record.** It is written to the
  audit log *before* it runs. If the write fails, the statement isn't sent.

### Privacy by default

- **No account, no telemetry, no hosted service.** It's MIT-licensed, and
  nothing of ours sits between you and your database.
- **Secrets stay in the OS keychain.** Passwords, SSH passphrases and API keys
  never reach the app window.
- **Prod SQL stays out of history.** History keeps only timing, row count and
  status for production connections.
- **Every network destination is listed**, with what it receives
  ([below](#privacy)).

### AI on your terms

- **The assistant isn't sent result rows.** It gets the question, the SQL,
  error text and schema names; a query plan, or a result's column names and
  row count, only when you press the button that sends it. It uses your own Anthropic key or a local
  Ollama model.
- **It never runs anything by itself.** Suggestions go into the editor, and
  you press Run.
- **The MCP server starts Off for every connection.** When you turn it on for
  Claude Desktop, Claude Code or Cursor, prod is read-only and risky
  statements are refused.

### Fast and small

- **The database work happens in a native Rust core.** The window only draws.
  Results stream into a virtualized grid, and reading stops at a 20,000-row
  limit.
- **Measured, not claimed.** On an M4 Pro:
  - the window appears in about 0.3 s
  - the app idles at about 120–130 MB
  - the PostgreSQL driver reads 20,000 rows in about 25 ms

  Details and the commands to rerun them are in
  [docs/benchmarks](docs/benchmarks/README.md).

### Focused

- **Two engines, PostgreSQL 13+ and SQLite 3, with one safety model.** Currently focused on these
  two; any engine added later gets the same safety model.
- **It runs on macOS, Windows and Linux,** built from one codebase in CI.

## Features

<table>
<tr>
<td width="50%" valign="top"><img src="docs/site/shots/screen-query-3.jpg" alt="A query on a production connection: the red production banner, the SQL editor, and a results grid with inline value bars" /></td>
<td width="50%" valign="top"><img src="docs/site/shots/screen-query-4-chart.jpg" alt="The same result drawn as a chart in the results panel" /></td>
</tr>
<tr>
<td width="50%" valign="top"><img src="docs/site/shots/screen-explain.jpg" alt="The Explain view highlighting the slowest plan node" /></td>
<td width="50%" valign="top"><img src="docs/site/shots/screen-sqlite.jpg" alt="A SQLite file open in TupleNest, with a result stopped at the row limit" /></td>
</tr>
</table>

- **Editor:** schema-aware autocomplete, formatting, find and replace, `$1…$n`
  parameters bound as real parameters, and multiple tabs.
- **Results:** streamed and virtualized, keyboard-navigable, with charts and
  export to CSV, JSON or Markdown.
- **Row editing with review:** you see the exact `UPDATE` statements before
  anything is sent.
- **Explain:** the plan view highlights the costly node and suggests indexes to
  copy. It never runs them.
- **Schema tools:** a schema explorer, object search, an ER diagram built from
  real foreign keys, and a schema diff whose `ALTER` script is never run.
- **More pages:** dashboards, SQL notebooks, history, saved queries, a server
  monitor, roles and privileges, and backup and restore through your own
  `pg_dump`/`pg_restore`.

The full tour, with screenshots and keyboard shortcuts, is in the
[user guide](docs/user-guide/README.md).

## Safety model

<div align="center">
<img src="docs/site/shots/guard.gif" width="760" alt="A DELETE without a WHERE clause on a production connection opens a confirmation dialog, and Run anyway stays disabled until the table name is typed" />
</div>

<br/>

TupleNest has two kinds of protection, and they are not equally strong.

**Enforced by the database.** A read-only profile combines a database-enforced
read-only session with the app's statement checks:

- **PostgreSQL:** the session is set read-only on the server and re-checked
  before every statement.
- **SQLite:** the file is opened read-only with `PRAGMA query_only` set.

These are much stronger than a disabled button, but a read-only session is not
the same as a role without write privileges. For example, an extension that
opens its own connection, such as `dblink`, is not bound by it.

**Checks in the app.** On `prod` and `staging` connections the app stops
before the statements below. On every other connection it stops before the
worst of them (an `UPDATE` or `DELETE` without a real `WHERE`, a `DROP` or a
`TRUNCATE`), and one click answers:

- `UPDATE` or `DELETE` without a real `WHERE`
- `DROP`, `TRUNCATE`, `ALTER` or `GRANT`
- other risky statements

Other checks in the app:

- **Every write asks on prod and staging.** Any `INSERT`, `UPDATE` or
  `DELETE` asks first, with one click. For the worst cases you must type the
  target's name.
- **A time limit on every query.** Set per connection, or per environment in
  Settings; otherwise 60 s on prod and staging and 5 minutes elsewhere.
- **Audit log on prod and staging.** Each statement is written to the audit log before it
  runs, and it isn't sent if that write fails.
- **One owner per transaction.** A transaction belongs to the tab that opened
  it, and another tab can't commit it.
- **Edits are reviewed.** You see row edits as SQL before they are applied.
- **Dry run.** An `INSERT`, `UPDATE`, `DELETE` or `MERGE` can be run and
  rolled back to see what it would change. It really executes: locks,
  triggers and sequences behave as usual, and effects outside the transaction
  (`dblink`, external calls) are not undone. Deferred constraints are checked
  too, and it waits at most 5 s for a lock.

These checks are careful but best-effort. A function with side effects called
from a `SELECT`, for example, can't be seen by any client.

**The real boundary is the database role.** For production data that must not
change, connect as a role without write privileges.

Connections are protected too:

- TLS `verify-full` is the default for new PostgreSQL connections and fails
  closed.
- SSH host keys are verified.
- Passwords and passphrases are kept in the OS keychain, and the window never
  receives them.

The full table of protections and their limits is in the
[security guide](docs/security/README.md). To report a vulnerability, see
[SECURITY.md](SECURITY.md).

## AI assistant and MCP

<div align="center">
<img src="docs/site/shots/assistant.gif" width="760" alt="The assistant panel explaining the query in the editor, answered by a local model through Ollama" />
</div>

<br/>

**The assistant** (<kbd>⌘J</kbd> or <kbd>Ctrl</kbd>+<kbd>J</kbd>) explains a query, writes SQL from a plain
request, or fixes a failed statement. It uses either your own Anthropic API
key or an [Ollama](https://ollama.com) model.

- It receives your message, the editor's SQL, error text, and schema names
  and types, plus a query plan when you press *Ask the assistant about this
  plan*. It is never sent result rows. Values you type into the SQL or the
  message, or that appear in an error's main line, do go with them.
- It never runs anything. A suggestion reaches the editor only when you insert
  it, and runs only when you press Run, through the same checks as anything
  you type.

**The MCP server** lets an AI tool such as Claude Desktop, Claude Code or
Cursor query your saved connections through TupleNest's rules.

- Every connection starts **Off**. You choose *Read only* or *Read and write*
  per connection.
- Prod and staging connections can be *Read only* at most.
- Anything the guard would ask about is refused, because there is no one to
  confirm it.
- Unlike the assistant, an MCP client **does receive result rows**, up to
  500 per call.

<img src="docs/site/shots/screen-mcp.jpg" width="880" alt="Settings, MCP server: each connection set to Off, Read only or Read and write" />

Setup for each client: [MCP guide](docs/user-guide/mcp.md).

## Privacy

| Data | Where it goes |
|---|---|
| Connection profiles, settings, dashboards, notebooks | A local SQLite file in your OS app-data folder |
| Passwords, passphrases, API keys | The OS keychain (Keychain, Credential Manager, Secret Service) |
| Query history | Local. On `prod` connections the SQL text is **not** stored, only timing, row count and status. Elsewhere, common secret values are removed (best-effort). `-- tuplenest:no-history` keeps a statement out of history |
| Audit log | Local. It **does** keep prod and staging SQL (with secret values removed, best-effort), as a record of what was run. `-- tuplenest:no-history` does **not** skip it, so a prod or staging tag doesn't keep SQL off the disk |
| Notebook results, large results | Local and unencrypted: a notebook keeps each SQL cell's last 200 rows, and a result over 16 MB compressed spills to an unnamed temporary file while it is open |
| Assistant with a cloud provider | `api.anthropic.com`, or an Ollama cloud model if you allow those: your message, SQL, error text and schema names and types. Not result rows, but any value written in the SQL or message goes too |
| Assistant with a local model | Your Ollama server. `localhost` by default, so nothing leaves the computer unless you point it at another machine |
| MCP clients | The AI tool that started the server gets what its queries return, rows included, and may send it wherever it sends data |
| Update check | `github.com`, once at each start-up, and it can't be turned off yet. GitHub sees your IP address and a standard request; no ID is sent |
| Telemetry | None. There is no telemetry code |

[PRIVACY.md](PRIVACY.md) has the full policy, including where each file lives
and how to delete it.

## Quick start

1. **[Download](#download)** the installer for your computer, or on macOS run
   `brew install --cask talaatmagdyx/tuplenest/tuplenest`.
2. **Install and launch** it. The
   [install guide](docs/getting-started/README.md#install-and-run) has the
   steps for each OS, including the one-time OS prompt (on macOS:
   **System Settings → Privacy & Security → Open Anyway**).
3. **Create a connection:** a PostgreSQL server, or a SQLite file path.
4. **Set its environment and access.** Tag it `prod`, `staging` or `dev`, and
   choose read-only if you only need to read.
5. **Explore.** Open a table from the sidebar, or write a query and press
   <kbd>⌘↵</kbd> (<kbd>Ctrl</kbd>+<kbd>Enter</kbd> on Windows and Linux) to run
   the statement under the cursor, or <kbd>⇧⌘↵</kbd> to run every statement as
   a script.

To build it yourself, see [docs/development](docs/development/README.md).

## Known limitations

- **Unsigned builds.** macOS builds are not notarized and Windows installers
  are not code-signed, so the first launch needs one extra step (see
  [First launch](#download)). Each download can still be
  [verified](docs/getting-started/README.md#verify-a-download).
- **Two databases.** PostgreSQL and SQLite only, for now.
- **x86-64 only on Windows and Linux.** macOS has Apple Silicon and Intel
  builds.
- **SQLite gaps.** CSV import and schema compare work on PostgreSQL only.
- **SSH tunnels.** Backup and restore are refused for tunnelled connections.
- **ER diagrams** are a static view; you can't pan or zoom yet.

The [roadmap](https://talaatmagdyx.github.io/TupleNest/roadmap.html) tracks
each of these.

## Documentation

| Guide | What's in it |
|---|---|
| [Getting started](docs/getting-started/README.md) | Install, first launch, verifying downloads, updates |
| [User guide](docs/user-guide/README.md) | Every feature and page, keyboard shortcuts |
| [MCP guide](docs/user-guide/mcp.md) | Connecting Claude Desktop, Claude Code or Cursor |
| [Security](docs/security/README.md) | The safety model in full, its limits, audits |
| [Architecture](docs/architecture/README.md) | How the app is put together |
| [Benchmarks](docs/benchmarks/README.md) | What was measured, on what, and how to rerun it |
| [Development](docs/development/README.md) | Building, testing and releasing |
| [Brand](docs/brand/README.md) | Logo, colours and usage |
| [Roadmap](https://talaatmagdyx.github.io/TupleNest/roadmap.html) | What's shipped, what's planned, what's out of scope |

## Contributing and security

Bug reports, doc fixes and "this felt wrong" notes are all welcome. Start with
[CONTRIBUTING.md](CONTRIBUTING.md) and the
[Code of Conduct](CODE_OF_CONDUCT.md), or open a
[bug report](https://github.com/talaatmagdyx/TupleNest/issues/new?template=bug_report.yml)
or a [discussion](https://github.com/talaatmagdyx/TupleNest/discussions).

Please report vulnerabilities privately, as described in
[SECURITY.md](SECURITY.md), not in a public issue.

## License

[MIT](LICENSE). One bundled component has its own licence; see
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md). Changes are listed in
[CHANGELOG.md](CHANGELOG.md).
