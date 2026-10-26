# Finite negative-memory harness verification — 2026-10-26

Source is stable in `xtask/src/{lib,main,memory_probe}.rs`. Only these files and
this report were edited by the harness implementer. No commits, policy edits,
kernel edits, child agents, local tests, spark-1 access, QEMU or aggregate matrix
runs. Added unsafe code: **0**. Existing `classify` and QMP implementation are
unchanged.

## API and integration

The library exports `ImageCase::{Pass, DeliberateFail, Memory(MemoryCase)}`,
`MemoryCase::{Capacity, MalformedTable, WriteText, WriteRodata, ExecuteData,
RetiredAlias}`, and:

```rust
pub fn classify_memory_probe(arch: Arch, case: MemoryCase, serial: &str)
    -> Result<(), String>;
```

The parser accepts serial evidence, not board completion. `boot` accepts
`ImageCase`; its `classify_image` composition first requires the unchanged
lifecycle classifier and expected verdict, then rejects negative-image
reset/crash/abnormal shutdown evidence and checks the probe transcript.
Every negative image expects **TEST PASS**. Ordinary TEST FAIL is never accepted
as expected memory rejection. ARM still needs the existing guest-shutdown;
x86 still needs debug-exit 33 (35 only for deliberate-fail).

Default `test` selects eight immutable images per architecture, in the frozen
order: pass, fail, capacity, malformed-table, write-text, write-rodata,
execute-data, retired-alias. `build` retains its existing pass-only behavior.
Each image has its own Cargo target/FAT directory and boot evidence path. Case
and feature are retained in build-command/result/provenance evidence; existing
source snapshots, manifests, image/firmware hashes, serial, QMP JSONL and QEMU
command retention remain. No feature stubs were added.

`test-boot-state.py` remains required for all accepted images;
`test-memory-takeover.py` applies to pass, fail and post cases. The parent's
`test-memory-feature-selection.py` is now part of `host_checks`.

## Architecture predicate contract

The user explicitly authorized defining these predicates when the design
appendix remained unavailable. ARM values match the concurrently written
`arch/aarch64/host_tests.rs` finite-predicate fixtures and `STATUS_MASK` in
`arch/aarch64/memory_probe.rs`. They are host constants, never guest-selected.

| Architecture | Vector (decimal) | Exact mask | Writes | Execute data | Retired alias |
| --- | ---: | --- | --- | --- | --- |
| aarch64 | 0 or 512 | execute: `0xffffffffffffffff`; data aborts: `0xfffffffffe0007ff` | `0x9600004f` | `0x8600000f` | `0x96000006` |
| x86_64 | 14 | `0xffffffffffffffff` | `3` | `17` | `0` |

Each status column specifies both the exact expected-status field and the
required masked actual status. ARM requires synchronous current-EL SPx vector
0x200, EC/IL, and the checked fault flags/FSC: level-3 permission faults, or the
architecture fixture's level-2 translation fault for retired-alias. Its mask
excludes only ISS[24:11], allowing optional instruction syndrome fields;
upper bits and low fault flags remain checked. The architectural encodings are
specified in [Arm ESR_EL1](https://support.arm.com/documentation/111107/2026-09/AArch64-Registers/ESR-EL1--Exception-Syndrome-Register--EL1-).

x86 requires supervisor #PF: present+write for the two writes, present+instruction
fetch for execution, non-present read for the alias. The full-width mask rejects
all other error bits, including reserved-bit, user, protection-key, shadow-stack
and SGX indications. See [Intel SDM, page-fault error codes](https://cdrdv2-public.intel.com/868137/325462-089-sdm-vol-1-2abcd-3abcd-4.pdf).
The x86 guest must emit this exact mask; a weaker self-selected mask is rejected.

Both architectures require matching actual/expected PC and address, one fault,
and restored=1. Pre cases require exact error/stage, unchanged root pairs,
activation-calls=0 and injection-count=1; x86's unused root1 must be zero.

## Host evidence

All compilation/test execution was in the fresh isolated checkout:

`spark-2:/home/crab/Projects/AluminOS-runs/probe-harness.p3k574hP`

Command (with `$HOME/.cargo/bin` on PATH):

```sh
cargo +nightly-2026-10-26 test --locked -p xtask
```

Tests were written before production acceptance. `red-initial.log` records
exit 101: missing `classify_memory_probe`, `ImageCase`, `MemoryCase`.
`red-post.log` records the pending post predicate/fixture symbols.
After the architecture fixtures were fixed, `red-contract.log` records exit 101
for the still-unimplemented `verify_fault`. These are compilation-red evidence,
not claimed runtime assertion failures. No temporary success stub was used.

`green-final.log` records exit 0: **14 library + 2 binary tests passed**, one
real-QEMU test ignored, zero failures. Coverage includes valid six-case/both-arch
transcripts and CRLF, wrong identity/phase/version, masks and every checked
status bit, vector/code, PC/address, counts, field/event order, duplicate/missing
records, all transcript truncations, failure diagnostics, pre takeover claims,
activation, changed roots, optional ARM syndrome, and board/lifecycle composition.

```sh
python3 scripts/test-memory-feature-selection.py
```

`feature-selection.log`: **3 methods passed**, exit 0. This ran the parent's
actual build-script selection tests, not guest builds. The full `host-test`
aggregate was not invoked while other agents were editing architecture sources.
Formatting used remote pinned rustfmt; local `git diff --check` passed.

Exact final tested source SHA256 (also matches the local source):

```text
829ab92394cd53da49eb722d065c9514f1d15eaa043890c881ee4fdae8010c53  xtask/src/lib.rs
cac78e33d18d2a064498f6843499bdafb8fabdcdeb9bc90e6c81ac13c9882fc1  xtask/src/main.rs
c818e118922393869b9f5091a4785ee3e2863ea36677e4052d306eed26fe3b0c  xtask/src/memory_probe.rs
```

Guest behavior and the sixteen-boot matrix remain for the parent. This report
makes no negative guest runtime-success claim.

Parent integration correction: the focused review found that ARM execute-data
must use the full64 mask, unlike data aborts. Corrected the independent fixture,
added rejection of the stale mask and an unexpected instruction-abort bit, then
corrected the parser. On spark-2 `/home/crab/Projects/AluminOS-probe-final/`,
`mask-red.log` records the new test failing first; `mask-green.log` records all8
probe parser tests passing afterward. Earlier source hashes above identify the
pre-correction snapshot; the aggregate guest run will retain the corrected hashes.

First ARM guest exposed SPSel=0 (EL1t), not the assumed SPx. The probe now must
record and validate either current-EL synchronous slot0 or slot512 with matching
saved PSTATE, while retaining exact PC/FAR/status checks. Host parser updated to
accept exactly those two ARM slots, never lower-EL/asynchronous slots; x86 stays
vector14. Focused regression failed first in `sp0-red.log`, then all9 probe parser
tests passed in `sp0-green.log` on the same isolated Spark2 checkout. This corrects
the earlier SPx-only table/description; it does not loosen fault-type predicates.
