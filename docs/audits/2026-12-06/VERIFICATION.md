# Verification

Run locally on `remediation/v0.2.4` at `b46bc03`, 2026-12-06. After the
review fixes (`9581123`): clippy, the affected Rust tests, the two new live
tests, and the notebook and page frontend tests (91) were re-run and pass; the
full suite runs again in CI. Logs in
[evidence/](evidence/).

| Check | Command | Result |
|---|---|---|
| Format | `cargo fmt --all --check` | Pass |
| Lint (Rust) | `cargo clippy --workspace --all-targets -- -D warnings` | Pass |
| Rust tests | `cargo test --workspace -- --skip live_os_keychain_contract` | 640 passed, 0 failed, 111 ignored (live tests, run below) |
| Frontend lint | `npm run lint` | Pass |
| Typecheck | `tsc --noEmit` | Pass |
| Frontend tests | `vitest run` | 145 files; 3,461 passed, 1 skipped |
| Live PostgreSQL 17 | `cargo test -p tuplenest-driver-postgres -p tuplenest-desktop -- --ignored` | 101 passed, 0 failed |
| `npm audit` | | 0 vulnerabilities |
| `cargo audit` | | 0 vulnerabilities; 4 unmaintained-crate warnings |
| `cargo deny check` | | Pass |

## Not run here

- **`live_os_keychain_contract`:** skipped on purpose; the OS keychain is not
  touched in testing.
- **`live_dump_and_restore_round_trip`:** connects to port 5432 whatever the
  test port setting, so it can't reach the test container. Known limitation;
  CI runs it against its own service.
- **PostgreSQL 13 and 15, Windows and Linux builds:** CI on the pull request.
- **Release workflow changes:** take effect on the next release run; checked
  only for valid YAML here.
- **Update from 0.2.3 to 0.2.4:** not run (TN-NEW-009).
