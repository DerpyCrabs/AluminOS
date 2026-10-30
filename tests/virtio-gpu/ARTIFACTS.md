# Raw artifact location

Goal 3 raw run artifacts are stored outside the checkout at
`/home/crab/.local/state/aluminos/goal3-2026-10-30/evidence/` on this desktop.
An ignored local `tests/virtio-gpu/evidence` symlink preserves the relative
paths in the existing result and review records. The archive includes failed
and superseded runs as well as the final measurements; moving it does not
change the reported results or acceptance limits.

This archive and symlink are not source inputs or required to build/run the OS.
A fresh checkout does not contain them. Remote run paths remain recorded in
the result documents. To replay archived measurements, pass their archive
paths to the scripts in `tests/input-latency`; do not copy output into Git.

Future run output belongs under ignored `target/` or `artifacts/`, or in an
external archive. Commit test code, required small deterministic fixtures,
reproduction instructions and concise summaries only.
