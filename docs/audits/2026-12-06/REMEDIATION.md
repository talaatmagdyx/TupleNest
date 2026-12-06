# Remediation

Branch `remediation/v0.2.4`, on top of the baseline.

| ID | Commit | Change | Regression tests |
|---|---|---|---|
| TN-NEW-010 | `4f88d28` | `dry_run_outcome` says whether the transaction is rolled back, lost with the connection, or unresolved | driver-api `dry_run` tests; pg.rs outcome tests |
| TN-NEW-006 | `44a6b1e` | `pg_admin_backend(pid, backend_start, terminate, confirm)`: PID and session start time checked in one statement; Terminate on prod/staging needs the typed PID; audited before running | `MonitorModal.test.tsx`; live PG test with a reused-PID start time |
| TN-NEW-005 | `4c686b2` | `restore_timeout` verifies through `pg_settings`; `timeout_unsure` lets only ROLLBACK through until it is confirmed; transaction control can't be run without timeout | pg.rs unit tests; live PG tests |
| TN-NEW-001, 002 | `22ba98d` | `guard::needs_confirmation` in the core; `pg_approve` issues single-use approvals (exact SQL, params, env, generation; 120 s; at most 256); `check_tx_owner` on begin/commit/rollback/query; approvals and owner cleared on connect, disconnect and loss | `guard::confirmation_tests`; pg.rs approval and owner tests; frontend `exec`, `useQuery`, `useTransaction`, row edit, import tests |
| TN-NEW-003 | `f26ab53` | Driver counts cut cells; result carries `cellsTruncated`; copy, export and editing refuse such results; grid explains | driver-postgres `cap_cell` test; pg.rs `refuse_cut_cells` tests; `App.result.test.tsx` |
| TN-NEW-004 | `67beb0d` | On spill failure the store keeps the accepted block, takes no more rows, reports `spill_failed`; result carries `spillFailed`; grid note; warning logged | `a_failed_spill_stops_the_store_instead_of_growing_ram`; `App.result.test.tsx` |
| TN-NEW-007 | `8fdd1a6` | `connect_any` tries each resolved address within one deadline and names the one that answered | `an_address_that_refuses_falls_through_to_the_next` |
| TN-NEW-008 | `e7ed2e1` | Listing gives database name or SQLite file name; no host, port or path | `the_listing_shows_no_secrets`; `sqlite_tools_list_describe_query_and_explain` |
| TN-NEW-011 | `f130020` | Release job fails on half-set Apple secret groups; verifies the bundle with `codesign --verify --deep --strict`, and `stapler`/`spctl` when notarized | Takes effect on the next release run |
| Supply chain | `f130020` | `tauri-driver` pinned to 2.2.0; dev-only minimatch advisory fixed in the lockfile | `npm audit`: 0 |
| Independent review | `9581123` | Timeout restored inside a transaction stays unconfirmed until outside one (a ROLLBACK would undo it); a failed typed COMMIT/ROLLBACK re-reads the transaction owner; notebook results keep the cut-value count and the Markdown export says so | Live: `run_without_timeout_…` (new rollback case), `a_failed_commit_clears_the_transaction_owner`; `guard::confirmation_tests` (DO, CALL, COPY FROM); `notebook.test.ts` |
| Release prep | `b46bc03` | Version 0.2.4, CHANGELOG, what's new, security doc table | — |

TN-NEW-009 is not fixed; see KNOWN_LIMITATIONS.md for the plan.

## Independent review

A reviewer read the full diff without the fixer's notes. Of its findings:

- **Fixed:** timeout restore undone by ROLLBACK (P2); stale owner after a
  failed COMMIT (P2); cut values kept in notebooks (P3).
- **Rejected with evidence:** "DO, CALL and COPY FROM run on prod unconfirmed".
  `guard::reason_of` flags all three, so `needs_confirmation` asks; now pinned
  by tests.
- **Accepted as limits:** `SELECT writing_fn()` is invisible to a text check;
  single-cell copy of a cut value copies the visible preview with its marker;
  a silently dropped first address can use the whole probe deadline.
