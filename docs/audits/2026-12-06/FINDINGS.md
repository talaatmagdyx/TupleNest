# Findings

| ID | Title | Validated status | Severity |
|---|---|---|---|
| TN-NEW-001 | Production confirmations enforced only in the window | CONFIRMED | P1 |
| TN-NEW-002 | Commit/Rollback not bound to the transaction's owner | CONFIRMED | P1 |
| TN-NEW-003 | Display-cut cell values used as data (edit, copy, export) | CONFIRMED | P2 |
| TN-NEW-004 | Spill-file failure keeps every later block in RAM | CONFIRMED | P3 |
| TN-NEW-005 | Statement timeout restore not verified | CONFIRMED | P2 |
| TN-NEW-006 | Cancel/Terminate by bare PID, unconfirmed, unaudited | CONFIRMED | P2 |
| TN-NEW-007 | Test probe connects to the first resolved address only | CONFIRMED | P3 |
| TN-NEW-008 | MCP `list_connections` returns host, port and file path | CONFIRMED | P3 |
| TN-NEW-009 | No end-to-end update qualification (old build → new) | PARTIALLY FIXED | P3 |
| TN-NEW-010 | Failed dry-run outcome unclear to the user | CONFIRMED (messages); invariant holds | P3 |
| TN-NEW-011 | Signing and notarization not verified in the release job | PARTIALLY FIXED; trusted distribution BLOCKED | P2 |

## Detail

**TN-NEW-001.** `pg_query` and `pg_dry_run` ran whatever the window sent; the
guard dialog lived only in React. Any script in the WebView could skip it.
Evidence: baseline `apps/desktop/src-tauri/src/pg.rs`, no guard call on the
execute path.

**TN-NEW-002.** `pg_commit` and `pg_rollback` took no owner, so a notebook,
dashboard or another tab could end a tab's transaction. Evidence: baseline
command signatures.

**TN-NEW-003.** Cells over the display cap were cut to a preview string in the
driver; the stored row held that string, and Copy, Export and the INSERT
generator took it as the value. Data integrity: an export could silently hold
cut values.

**TN-NEW-004.** `crates/result-stream/src/lib.rs`, `seal()`: `self.spill().ok()`
fell back to `Place::Ram` on every failure with no bound and no mark on the
result.

**TN-NEW-005.** After *Run without timeout*, the restore `SET statement_timeout`
could fail (connection busy, aborted transaction) and later statements ran with
no limit, with nothing told.

**TN-NEW-006.** `pg_cancel_backend(pid)` / `pg_terminate_backend(pid)` with a PID
from a list that could be stale; PID reuse could hit another session. No
confirmation on prod, no audit entry.

**TN-NEW-007.** `crates/connection-core/src/lib.rs` probed `addrs.first()` only;
the real driver and SSH paths try every address, so Test could fail where
Connect works.

**TN-NEW-008.** `apps/desktop/src-tauri/src/mcp/server.rs`, `list_connections`
returned host, port, and the absolute SQLite path to the MCP client.

**TN-NEW-009.** The smoke job checks the updater's pieces (signature, manifest)
but no job installs an old release and updates it to the candidate.

**TN-NEW-010.** Every path keeps the invariant that a dry run is rolled back or
the connection is held until it is; only the messages after a failed rollback
were unclear.

**TN-NEW-011.** `release.yml` consumes the Apple secrets but never checked the
built signature, and half-set secret groups passed silently. No Apple Developer
ID or Windows code-signing certificate exists for the project, so trusted
distribution cannot be qualified.
