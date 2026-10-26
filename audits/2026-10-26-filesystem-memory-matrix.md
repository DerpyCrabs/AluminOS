# Filesystem and memory guest matrix — 2026-10-26

`./scripts/remote.sh test --target all` completed with exit0. All sixteen images
passed their expected verdicts, source/ELF checks, serial records and board exits.
Host tests include the new filesystem, heap and negative-probe behavior. No local
tests or builds ran. Aggregate log: `/tmp/aluminos-filesystem-memory-matrix.log`.

Both source manifests have SHA256:
`f98c1f46e16e73e40f8ed950333c6f670c68600d486dad3cd990f29c32927061`.

Retained evidence roots (each has case directories, source manifest, exact images,
compiler/firmware/QEMU provenance, serial, QMP and result files):

- spark-3: `/home/crab/Projects/AluminOS-runs/run.UXACvIy2/target/xtask/logs/run-1793017454410351337-2024993/`
- spark-2: `/home/crab/Projects/AluminOS-runs/run.KKq0m42e/target/xtask/logs/run-1793017516135411460-1406369/`

Each target ran pass, deliberate fail, capacity, malformed-table, write-text,
write-rodata, execute-data and retired-alias. Only deliberate fail expects TEST
FAIL; every negative memory case expects its exact diagnostic evidence and TEST
PASS. ARM uses guest-shutdown, x86 successful debug-exit33 or deliberate fail35.

Both normal images on each target initialize the actual 8MiB heap after takeover
and ACPI reread. The Rust filesystem creates a directory/file, writes and reads
AluminOS, truncates and reads back Alu, lists the directory, removes both entries
and verifies the empty root. Only then does it emit RAM-FS success. The verifier
failed against retained pre-filesystem serial before implementation. This proves
booted heap-backed operations, not persistence or an application-facing service.

The first negative matrix (`run.HTaGeaDd` / `run.Ii0bpHv4`) passed all x86 cases
and ARM pre cases, but ARM write-text failed. Two retained diagnostic derivatives
identified SPSel0 rather than assumedSPSel1. Final ARM assembly supports both
current-EL synchronous vectors with exact matching saved PSTATE; real guests here
use vector0. Data aborts report 0x9600004f for writes and 0x96000006 for retired
alias, with mask0xfffffffffe0007ff. Execute reports 0x8600000f with full64 mask.
All record exact matching PC/address, onefault and restored1. x86 reports vector14
and status3/3/17/0 with full64 mask. Wrong/missing faults cannot satisfy the parser.
The first corrected diagnostic derivative stopped before any guest because the
parent copied old host fixtures; the complete current-source matrix above fixes
that copy omission and supplies the actual guest result. No flaky outcome was
observed; no record/replay diagnosis was needed.

Scope: bootstrap memory and filesystem operations only. No desktop, networking,
Ladybird, IME, clipboard, component restart, persistent filesystem or Linux
performance comparison is implemented by this change. Remaining ledger decisions
and scoped acceptance are independent of this run's successful outcomes.
