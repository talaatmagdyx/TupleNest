# Release readiness: 0.2.4 release candidate

Two questions, answered separately.

## Engineering readiness: READY, pending CI

- Every confirmed defect TN-NEW-001 to 008 and 010 is fixed with a regression
  test (REMEDIATION.md).
- Local qualification passes (VERIFICATION.md). The live PostgreSQL 13 and 15
  runs, and the Windows and Linux builds, come from CI on the pull request and
  must be green before merge.
- Supply chain: actions pinned to commit SHAs; `cargo audit` 0 vulnerabilities
  (4 unmaintained-crate warnings); `cargo deny` passes; `npm audit` 0.
- Not yet: an independent review of the diff, and the end-to-end update test
  (TN-NEW-009).

## Distribution readiness: NOT READY for trusted distribution

- **Blocked:** no Apple Developer ID and no Windows code-signing certificate.
  Builds ship as 0.2.3 did: macOS not notarized, Windows unsigned.
- **Ready as before:** updater minisign signature, SHA256SUMS, SBOM and
  build-provenance attestations.
- **Before publishing:** update a copy of 0.2.3 from the draft release by hand
  and check it relaunches as 0.2.4.

## What the owner decides

Merging the remediation PR, tagging `v0.2.4`, approving the `release`
environment, and publishing the draft are the owner's steps. None was taken.
