# Security and the safety model

TupleNest has two layers of protection, with different strengths.

- **Enforced by the database:** read-only sessions, and the privileges of the
  role you connect as. A read-only profile pairs a database-enforced read-only
  session with the app's statement checks. That is much stronger than a
  disabled button, but only role privileges hold against everything. For
  example, an extension that opens its own connection, such as `dblink`, is not
  bound by the session's read-only mode.
- **Checks in the app:** the statement guard, type-the-name confirmations, the
  audit log, and transaction ownership. They are careful, tested, and
  best-effort. They make mistakes much less likely, but they aren't a security
  boundary.

**For production data that must not change, connect as a database role
without write privileges.** That is the only protection that holds whatever
the client does.

## Protections

| Protection | Layer | How it works | Limits |
|---|---|---|---|
| **Read-only profile (PostgreSQL)** | Database | The session is set read-only on the server (`SET SESSION CHARACTERISTICS … READ ONLY`) and its mode is re-checked before every statement. The app also sends only statements that read | PostgreSQL's read-only mode alone still allows `VACUUM`, `CHECKPOINT` or `COPY … TO PROGRAM`, and the read-only allowlist covers those. Neither stops a write made over a separate connection, such as through `dblink`; a role without write privileges does |
| **Read-only profile (SQLite)** | Database | The file is opened read-only, `PRAGMA query_only` is set before every statement, and a statement SQLite reports as writing is refused before it runs | |
| **Destructive-statement guard** | App | On `prod` and `staging`, the guard asks first for any of these. On every other connection it asks about the worst cases (the unbounded `UPDATE`/`DELETE`, `DROP` and `TRUNCATE`, also inside `EXPLAIN ANALYZE`), with one click to answer. Comments and strings are masked before matching. On PostgreSQL `prod` and `staging`, a schema change's dialog also names the lock it takes and a safer form; this is advice read from the text, and its buttons only edit the editor or open tabs, one statement each, running nothing. <ul><li>`UPDATE`/`DELETE` without a real `WHERE` (`WHERE 1=1` counts as none)</li><li>`DROP`, `TRUNCATE`, `ALTER`, `CREATE`</li><li>`GRANT`, `REVOKE`, `MERGE`, `DO`, `CALL`</li><li>`COPY … FROM`</li><li>`EXPLAIN ANALYZE` of any of the above</li></ul> | A function with side effects called from a `SELECT` is invisible to any client-side check |
| **Every write asks on prod and staging** | App | On `prod` and `staging`, any other `INSERT`, `UPDATE` or `DELETE` (with a `WHERE`, inside a CTE, Run for real after a dry run, a script statement, a notebook cell) asks first, with one click. A dry run doesn't ask; it is rolled back | |
| **Statement time limit** | Database | Every query has a time limit: the connection's own, else its environment's default, else 60 s on `prod` and `staging` and 5 minutes elsewhere. Set on the session at connect, so the server cancels; on SQLite the app's timer. MCP sessions get the same limit | *Run without timeout* lifts it for one statement you start yourself |
| **Type the name** | App | On `prod` and `staging`, an unbounded `UPDATE`/`DELETE`, a `DROP` or a `TRUNCATE` keeps *Run anyway* disabled until you type the target's name | |
| **Audit before run** | App | On `prod` and `staging`, each statement from the window, and on every connection except `dev` and `test` each statement from MCP, is written to the local audit log before it is sent. If that write fails, the statement isn't sent | The log records what was submitted, not the outcome; the outcome is in history |
| **History without prod SQL** | App | On `prod`, no SQL text is stored in history. Elsewhere, common secret values are removed. `-- tuplenest:no-history` skips a statement | Doesn't apply to the audit log, which keeps prod and staging SQL by design |
| **Confirmations checked in the core** | App | A write the guard would ask about on `prod` and `staging` is refused by the app's core unless the window asked first: the answer is a single-use approval bound to the exact statement, its parameters, dry run or run, the session and its environment, valid for two minutes. Reconnecting, or saving the connected profile with another environment, drops every approval | It guards the app's own paths, not a compromised window, which could ask for an approval itself. An approval is not tied to the tab, or to *Run without timeout* |
| **Transaction ownership** | App | A transaction belongs to the tab that began it (an import with no tab in front owns its own). The core refuses Commit, Rollback, Begin and dry runs from another tab, and every statement from a notebook or a dashboard, while it is open. The owner is re-read from the server after transaction control and after errors, so it doesn't outlive the transaction. Closing a tab mid-transaction asks | Catalog reads (explorer, monitor list) still run on the shared session |
| **Session monitor actions** | App + database | Cancel and Terminate name the session by PID and start time, checked in the same statement that signals it, so a reused PID is not hit. They are refused while a transaction is open on the connection (its snapshot would be stale). On `prod` and `staging` Terminate needs the PID typed, and both are audited before they run | A session can still end between the check and the signal; the signal then does nothing |
| **Cut values** | App | A value too large to show whole is shown cut, and a result holding one can't be edited, exported or copied as a whole. Notebook exports and MCP results say how many values were cut | Copying a single cut cell copies its preview, marker included |
| **Partial results** | App | If the temporary file for a large result can't be written, the rows so far are kept, nothing more is taken, and the grid says the result is partial | |
| **Reviewed row edits** | App | Grid edits become `UPDATE` statements you read before they are sent, keyed on the full primary key or `rowid` | |
| **Row limit** | App | A result keeps at most 20,000 rows, and a plain read stops there | |
| **TLS** | Connection | `verify-full` is the default for new PostgreSQL connections and fails closed | You can choose a weaker mode per connection |
| **SSH tunnels** | Connection | Host keys are verified. Key files with a passphrase work, with the passphrase kept in the keychain | |
| **Credentials** | Storage | Passwords, passphrases and API keys live in the OS keychain (Keychain, Credential Manager, Secret Service). The window gets opaque references only | On Linux this needs a running keyring daemon |
| **Claude via your Claude Code** | App | Off by default. Runs your own signed-in `claude` with no tools, no MCP servers, no hooks, no settings files and no saved session, in an empty private folder; the prompt goes on stdin. See [below](#claude-via-your-claude-code) | Claude Code's built-in plugins, its telemetry and managed settings still apply |
| **MCP access** | App + database | Off per connection by default. *Read only* uses a database-enforced read-only session; *Read and write* is only for `dev` and `test` connections. Statements the guard would ask about are refused, and so are `COPY`, `SET`, `PREPARE`, `LISTEN`/`NOTIFY` and server functions that act outside the statement (`pg_terminate_backend`, `dblink`, `pg_read_file`, …). Every statement has the time limit above, and a client's cancel stops it on the server | A client you enable receives the rows its queries return |

## Claude via your Claude Code

An assistant provider that runs the user's own Claude Code CLI as a local
subprocess, for people without an Anthropic API key. It is off until the user
turns it on in Settings › Assistant. The code is
`apps/desktop/src-tauri/src/assistant/claude_code.rs`.

### Anthropic's conditions, and how they are met

Anthropic's [legal and compliance page](https://code.claude.com/docs/en/legal-and-compliance)
("Can customers offer Claude Code in their products?") sets the conditions for
running Claude Code in another product:

| Condition | What TupleNest does |
|---|---|
| The binary is not modified, and no built-in sign-in method is removed, disabled or restricted | TupleNest does not ship, patch, wrap or download Claude Code. It runs the `claude` the user installed, as published. It passes no flag that changes how Claude Code signs in. It does **not** use `--bare`, because bare mode skips the keychain and OAuth sign-in |
| No paying for, reselling or intermediating usage; each user signs in with their own credentials, billed to them | TupleNest has no account, server or key of its own. Each request runs under the user's own Claude Code sign-in (subscription, API key, or Bedrock, Google Cloud or Foundry) and counts against their own plan. Nothing is proxied |
| Claude.ai sign-in is not offered in the product, and Claude credentials are not collected, stored or intermediated; sign-in completes through Anthropic's own flow | TupleNest implements no authentication, OAuth, token refresh or billing. It never reads, copies, stores or passes `~/.claude/.credentials.json`, a keychain item or a token. If Claude Code is not signed in, it tells the user to run `claude` in a terminal and use `/login` |
| The Claude Code name is used only in plain text ("runs Claude Code"), not as a product, feature or company name or logo, and not to suggest endorsement | The provider is labelled "Claude via your Claude Code", described as "Runs Claude Code…". There is no logo, and no feature named after it |

### How it is run

**Discovery.** The path set in Settings, if any, and only that. Otherwise each
absolute `PATH` entry, then the documented install locations:
`~/.local/bin/claude` (native installer), `/opt/homebrew/bin/claude` and
`/usr/local/bin/claude` (Homebrew), `/usr/bin/claude` (apt, dnf, apk), the old
`~/.claude/local/claude`, and on Windows `%USERPROFILE%\.local\bin\claude.exe`
and `%APPDATA%\npm\claude.cmd`. A GUI app on macOS has a minimal `PATH`,
which is why the fixed locations are searched. On Windows a native
`claude.exe` anywhere is preferred over any `.cmd` shim. Each candidate is
resolved to an absolute path with symlinks followed and must be a regular
executable file. On Unix the file, its folder and the folder of the link that
led to it are refused if group- or world-writable or owned by a user other
than you or root, and the message says which and why.

**No shell.** The program is started directly with an argument list of
constants. The question, SQL, error and schema go on **stdin**, never in argv,
where other local users could read them in the process list. The system
prompt in argv is one of the four fixed texts every provider uses; anything
else is refused. A Windows `.cmd` shim can only be started by `cmd.exe`: Rust's
standard library does that and quotes each argument for it, and TupleNest
first checks that no argument contains a `cmd.exe` metacharacter
(`" % ! ^ & | < >` or a line break), joining the system prompt onto one line.
Install the native `claude.exe` to avoid `cmd.exe` altogether.

**The command line**, verified against Claude Code 2.1.328:

```text
claude -p --output-format stream-json --verbose --include-partial-messages
  --no-session-persistence --tools "" --disallowedTools "*" "mcp__*"
  --strict-mcp-config --disable-slash-commands --setting-sources ""
  --settings <cache>/claude-code/settings.json --permission-mode default
  [--permission-prompts none] [--safe-mode] [--restricted]
  --system-prompt <TupleNest's system prompt> [--model sonnet|opus|haiku]
```

The flags in brackets are added when `claude --help` lists them; a Claude Code
whose help lacks any of the others is refused as too old. `settings.json`
holds `{"disableAllHooks":true}`. Every request is a new session; `--continue`
and `--resume` are never used.

**Environment.** The child gets TupleNest's environment with three kinds of
change, and nothing else:

- removed: markers a parent Claude Code session sets in programs it starts
  (`CLAUDECODE`, `CLAUDE_CODE_ENTRYPOINT`, `CLAUDE_CODE_SESSION_ID`,
  `CLAUDE_CODE_SIMPLE` and the others in `NESTING_MARKERS`), which matter only
  when TupleNest was itself launched from inside a Claude Code session;
- removed: TupleNest's own (`TUPLENEST_*`, and the `PGPASSWORD`, `PGPASSFILE`,
  `PGSERVICE`, `PGSERVICEFILE` it uses for `pg_dump`);
- added: `CLAUDE_CODE_DISABLE_CLAUDE_MDS=1` and
  `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1`. Neither is a secret.

Everything else passes through, including the user's own `ANTHROPIC_*`,
`CLAUDE_*`, Bedrock, Vertex and Foundry variables and proxies, so Claude Code
finds its own sign-in and provider. TupleNest reads none of them.

**Working directory.** `<cache>/claude-code/cwd`, inside a 0700 folder
TupleNest owns, emptied before each run. So no project `CLAUDE.md`,
`.claude/settings.json` or `.mcp.json` is found there.

**Streaming, limits, cancel.** `stream-json` lines are read as NDJSON; only
main-conversation `text_delta`s become answer text, and the `result` line ends
the run (`is_error` or a non-`success` subtype is an error). Limits: 180 s in
all, 60 s with no output, 1 MB of answer text, 2 MB per line, 8 MB of output.
Cancel, a limit or a timeout kills the process and its children (a process
group on Unix, `taskkill /T /F` on Windows), and the process is always reaped.
No console window opens on Windows (`CREATE_NO_WINDOW`). Only the outcome is
logged, never the prompt, the answer or what Claude Code printed.

### Isolation, as verified

Checked with real runs of Claude Code 2.1.328 on macOS, signed in with a
subscription, a minimal environment and an empty working directory:

| Check | Result |
|---|---|
| Sign-in reused with `--setting-sources ""`, `--safe-mode` and `--restricted` | Yes. `apiKeySource: "none"`, the answer streamed; auth is not a setting |
| User `SessionStart` hooks | Ran without `disableAllHooks` (four did, two adding text to the conversation). None ran with it |
| `~/.claude/CLAUDE.md` | Loaded without isolation (the model quoted it). Not loaded with `--setting-sources ""`, nor with `--safe-mode --restricted` |
| User plugins, agents, skills | 18 user plugins and their agents loaded without isolation. With `--setting-sources ""`, or with `--safe-mode --restricted`, only Claude Code's four built-in plugins and built-in agents remain; `skills`, `slash_commands`, `tools` and `mcp_servers` are empty |
| `--system-prompt` | Replaces the default prompt, but Claude Code still tells the model the working directory and OS |
| The working directory | Still empty after the run |
| Not signed in (a throwaway `HOME`, no credentials copied) | `result` with `is_error: true` and `Not logged in · Please run /login`, exit code 1 |

### What cannot be isolated

- **Sign-in configured in Claude Code's settings files.** Your
  `~/.claude/settings.json` is not loaded (`--setting-sources ""`), because it
  is also where hooks, plugins and MCP servers come from. A sign-in that lives
  there, such as an `apiKeyHelper` or an `env` block for Bedrock, Vertex or a
  proxy, is therefore not available. The standard `/login` sign-in works, and
  so do the same settings given as environment variables, which pass through.
- **Claude Code's built-in plugins and agents** (in 2.1.328:
  `cc-plugin-agents-md`, `cc-plugin-telemetry`, `cc-plugin-privacy`,
  `cc-plugin-plugin-authoring`) still load. With no tools and no slash
  commands they cannot be invoked, but they are part of the run.
- **Managed settings** (an organization's policy, including managed hooks)
  always apply; only an administrator can change them.
- **Claude Code's own telemetry, error reporting and auto-update checks**
  follow the user's Claude Code configuration. TupleNest does not change them.
- **Environment details.** Claude Code tells the model the working directory
  (whose path contains the OS user name on most systems) and the platform,
  even with `--system-prompt`.
- **What `--bare` would also skip** — keychain reads, plugin sync, background
  prefetches — cannot be turned off without breaking subscription sign-in.
  `--safe-mode` and `--restricted` cover most of the rest when available; on
  an older Claude Code without them, `--setting-sources ""` and the two
  environment variables above are what keep `CLAUDE.md`, user plugins and
  memory out.
- **Ancestor files.** Claude Code looks for `CLAUDE.md` in the folders above
  the working directory; the settings and variables above turn that off, but
  that is Claude Code's behaviour to keep, not something TupleNest enforces.

### Open question

The legal page addresses "preinstalling or running Claude Code in your
products or services". TupleNest neither ships nor hosts Claude Code: it runs
the copy each user installed and signed in to on their own computer, sends no
usage through anything of its own, and does not handle credentials. Whether
that counts as "intermediating" usage, and whether a product that does this
must itself accept Anthropic's Commercial Terms, is not settled by the
published text. **Before promoting this feature, the owner should get written
confirmation from Anthropic** that this use is allowed.

## Release integrity

| Item | Status |
|---|---|
| Signed update artifacts | Yes. Updates are signed, and the app checks the signature before installing |
| Checksums | Yes. `SHA256SUMS` with each release |
| Build provenance | Yes. A GitHub artifact attestation per file (`gh attestation verify`), for every release from v0.1.0-beta.1 |
| Checked after publishing | The Smoke workflow downloads each release on Linux, Windows and macOS and, before installing, checks each file against `SHA256SUMS`, its updater signature against the app's pubkey, and its attestation. It also checks that every entry in `latest.json` resolves and verifies. It does not test a real update from an older install |
| macOS signing | The release workflow signs with a project certificate. It isn't an Apple Developer ID, so Gatekeeper still warns |
| macOS notarization | No. Needs a paid Apple Developer account. The workflow notarizes as soon as one is configured |
| Windows code signing | No. Needs a code-signing certificate |

## Reporting and audits

- To report a vulnerability, see [SECURITY.md](../../SECURITY.md). Please don't
  open a public issue.
- [PRIVACY.md](../../PRIVACY.md) is the full data-handling policy.
- The audit of 24 November 2026, and what was fixed after it, is in
  [docs/audits/2026-11-24](../audits/2026-11-24/).
