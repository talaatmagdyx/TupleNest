# Performance

The changes add no work on the hot read path.

- **Approvals:** one extra IPC call (`pg_approve`) only when a confirmation was
  shown, i.e. after a human click. Lookup is a scan of at most 256 entries.
- **Owner check:** a string compare per begin/commit/rollback/query.
- **Cut-cell count:** a thread-local counter incremented only when a cell is
  cut.
- **Timeout verification:** one `pg_settings` read after a *Run without
  timeout* statement, not on ordinary statements.
- **Admin actions:** one statement instead of one, now with an `EXISTS` on
  `pg_stat_activity`.
- **Spill failure:** a flag check; memory is now bounded by the RAM threshold
  plus one block when the disk fails, where it was unbounded.
- **Probe:** unchanged when the first address answers.

No benchmark was re-run for this release; the 0.2.3 measurements stand.
