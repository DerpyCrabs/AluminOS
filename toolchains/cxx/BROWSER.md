# Ladybird build entry points

The active upstream migration is documented in [current/README.md](current/README.md).
It has a separate source lock and isolated SDK. The existing browser image
recipes still use the January 2026 baseline until the complete new browser
passes runtime and display validation.

The old compile-only milestones and port plan have been removed: their claims
that native browser execution and parent services were pending no longer
represented the running browser. Historical build evidence remains under
`evidence/` and in Git history. Some historical pinned artifacts are still
consumed by the accepted build recipes and must not be deleted as documentation.

Existing native service contracts are in
[the libc/browser handoff](../../personality/libc/BROWSER-NATIVE.md) and
[the runtime ABI](../../personality/libc/RUNTIME-ABI.md). Use `scripts/remote.sh`
for builds and VM validation; builds and tests run only on Mind/Spark.
