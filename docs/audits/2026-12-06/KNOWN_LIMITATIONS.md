# Known limitations

- **Update path not qualified end to end (TN-NEW-009).** Plan: a
  `workflow_dispatch` job on Linux that installs the v0.2.3 AppImage, serves a
  `latest.json` for the candidate signed with a throwaway key through a
  `--config` overlay, and checks the update installs and that a bad signature is
  refused. Until then, update a copy of 0.2.3 by hand from the draft release
  before publishing.
- **Trusted distribution blocked (TN-NEW-011).** No Apple Developer ID or
  Windows code-signing certificate. macOS builds are not notarized, Windows
  builds are unsigned; SmartScreen and Gatekeeper warn. The updater's minisign
  signature and build-provenance attestations are unaffected.
- **The confirmation dialog is the check.** The core refuses an unapproved
  write, but a compromised window can still request an approval. A database
  role without write privileges remains the only hard boundary.
- **Large values.** The driver reads a whole field (up to about 1 GB) before
  the app sees its size; domain, enum, xml and array values are copied once
  more before the cap; `page_view` has no byte cap; SQLite has no per-cell cap.
  The first row is always stored whatever its size.
- **Probe deadline.** If the first address drops packets silently, its
  connect uses the whole deadline and later addresses are not tried.
- **Single-cell copy** of a cut value copies the preview with its visible
  marker; whole-result copy and export are refused.
- **MCP errors** may still name the host in a connection error message.
- **Live MCP test** `live_read_only_reads_and_refuses_writes` fails on a
  database with more than 500 schemas (the listing cap); the backup live test
  in the app crate connects to port 5432 regardless of the test port setting.
