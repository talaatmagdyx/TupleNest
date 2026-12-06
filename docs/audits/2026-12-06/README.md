# Remediation and release qualification of 2026-12-06

Validation of findings TN-NEW-001 to TN-NEW-011 against baseline
`545e9384be011bd9670bc7db76b1ca914082562f`, their fixes on branch
`remediation/v0.2.4`, and qualification of a 0.2.4 release candidate.

**Not for publication before 0.2.4 ships.** These files describe defects that
are present in 0.2.3, the current public release. Keep them out of the public
repository until 0.2.4 is published, then commit them.

| File | What it is |
|---|---|
| [FINDINGS.md](FINDINGS.md) | Each finding, its validated status and severity, with code evidence |
| [REMEDIATION.md](REMEDIATION.md) | What changed for each finding, by commit, and the regression tests |
| [VERIFICATION.md](VERIFICATION.md) | What was run and what passed |
| [PERFORMANCE.md](PERFORMANCE.md) | Performance effect of the changes |
| [RELEASE_READINESS.md](RELEASE_READINESS.md) | Engineering readiness and distribution readiness, separately |
| [KNOWN_LIMITATIONS.md](KNOWN_LIMITATIONS.md) | What remains, and why |
| [evidence/](evidence/) | Raw logs of the qualification run |

## Method

Four read-only reviewers checked the findings independently against the
baseline; each result was then re-checked by reading the code or by a test that
reproduces it. Fixes are minimal, keep the IPC and file formats compatible, and
each carries a regression test.

Statuses: CONFIRMED, ALREADY FIXED, PARTIALLY FIXED, REJECTED WITH EVIDENCE,
REQUIRES RUNTIME VERIFICATION, BLOCKED.

## Environment

| | |
|---|---|
| Machine | Apple M4 Pro, macOS 26.6 (arm64) |
| Rust | 1.100.1 |
| Node | 21.7.3 |
| PostgreSQL (live tests) | 17 in Docker locally; 13, 15 and 17 in CI |
| OS keychain | Not touched: `live_os_keychain_contract` skipped throughout |
