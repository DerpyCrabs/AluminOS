# Physical frame allocation runtime evidence

The focused display guests on both architectures complete real allocation,
zero checking, 64 KiB alignment, disjoint writes/readback, drop/reuse and zeroing
on reuse. A separate live page retains its pattern across desktop presentation.
The existing component, filesystem, actual-root and screenshot verifiers pass.

Command: `scripts/remote.sh test --target all --case display`.
Parent transcript: `/tmp/aluminos-frame-display.log`.

| Target | Runner checkout | Invocation | Guest |
| --- | --- | --- | --- |
| aarch64/KVM | spark-3 `run.8JlVPh7G` | `run-1793022934545912987-3011726` | `aarch64-display-1793022944963127666-3011726` |
| x86-64/TCG | spark-2 `run.DkoBBHsM` | `run-1793022963985596224-2450010` | `x86_64-display-1793022974314989568-2450010` |

Remote roots are `/home/crab/Projects/AluminOS-runs/<checkout>/target/xtask/logs/`.
Local retained evidence is under `target/remote-evidence/<runner>/<checkout>/logs/`.
Each invocation retains source hashes, image hashes, firmware provenance, serial,
QMP transcript and screenshot. Both PPM hashes are
`e4cdaa6210a8d89404408da29485c0187f1d08a2d93c9de0cb6f20f4dfea5559`, identical
to the previously visually inspected and accepted desktop captures.

The aggregate command returned failure because two new zero-unsafe files lacked
budget registrations, despite both guest outcomes passing. Those registrations
were added without modifying runtime source. The first policy-only followup
found an independently progressing C++ ABI probe outside its proper host path.
It was moved into `toolchains/cxx/probe`, registered as compile-only host tooling.
The corrected policy passes on spark-3 `run.LHmj2QDm` (exit 0), with transcript
`/tmp/aluminos-frame-policy-corrected.log`. No runtime personality exemption was
added. No guest rerun was needed for these policy metadata corrections.

Red evidence: the new `scripts/test-frames.py` rejected the previously accepted
ARM display serial log for a missing frame interaction. The new logs pass it.
Manifest coverage tests failed first for the missing API, then six tests passed
in spark-3 `frame-coverage.yxEwxRgd`. Integrated platform tests pass 52 tests;
the new owner helper tests are included. Numeric pool tests and both real owner
target compile results are recorded in ADR-0014 and its implementation evidence.

This is not DMA allocation, a growable heap, low-VA browser memory, concurrent
allocation or runtime page-table mutation. Independent source acceptance is
separate from this parent-written runtime record.
